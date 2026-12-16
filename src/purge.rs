//! 删除引擎：并行遍历（默认）与顺序遍历（`-i` / `-v` / 未加 `-f` 时的只读询问）。
//!
//! 并行这条路上的要点：
//! - 目录列表一次带回属性、大小与重解析 tag（`NtQueryDirectoryFile`），不对每个条目 stat；
//! - 条目只存名字，完整路径到要删它时才拼，大文件夹里少几万次分配；
//! - 大文件夹的文件按自适应分片交给线程，且同一目录的分片共用父目录句柄；子文件夹也并行；
//! - 每个文件夹只是“计数”，最后一个删完的人往上删父目录：不递归，多深都不爆栈；
//! - 线程数自适应，看的是**吞吐**和**每次删除的 CPU 成本**，而且“上得快、下得慢”：
//!   只要比见过的最好吞吐再快一点，就再加一档；连续两窗都没变快，才退回最好的档位。
//!   （只给一窗就下结论的话，单目录里一次噪声就会把线程数永久压回 1。）
//!   CPU 成本涨过 2 倍时不再加——那是纯排队，加了也白加。

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::win::{self, Child, Kind};

/// 少于这个数目的文件就在当前线程直接删：开线程比删还贵。
const PARALLEL_MIN: usize = 64;
/// 远程卷（SMB/WSL UNC/映射网络盘）单次操作延迟高：小目录也值得并行。
const PARALLEL_MIN_REMOTE: usize = 16;
/// 多少次删除之后重新看一次并发数。
const WINDOW: u32 = 128;
/// 每次删除的 CPU 成本最多涨这么多；再涨就是纯排队，加了也白加。
/// 这是个“安全阀”，不参与精细判断：实测 4 线程约 1.33×、8 线程约 1.87×，
/// 2.0 放得过 4、拦得住真正病态的并发（单窗口有噪声，所以留足余量）。
const MAX_CPU_GROWTH: f64 = 2.0;
/// 连续这么多个窗口都没有变快，才退回吞吐最好的并发数。
/// 只给一个窗口的话，一次噪声就会把线程数永久压回 1。
const MISSES_BEFORE_SETTLE: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ItemKind {
    File,
    Link,
    Dir,
}

impl ItemKind {
    /// 只有 name-surrogate 重解析点才算链接；OneDrive/WOF/ProjFS 照常当文件或目录。
    pub fn of(attrs: u32, tag: u32) -> Self {
        if win::is_link_tag(attrs, tag) {
            Self::Link
        } else if attrs & win::ATTR_DIRECTORY != 0 {
            Self::Dir
        } else {
            Self::File
        }
    }
}

/// 一次删除的参数。
#[derive(Clone, Copy)]
pub struct Plan {
    /// 线程上限；实际并发由 [`pace_of`] 在这个上限内自适应。
    pub threads: usize,
    /// `--one-file-system`：递归时跳过挂到其他卷的目录挂载点（同卷链接只删链接本身）。
    pub one_file_system: bool,
    /// 不打印进度行。
    pub quiet: bool,
    /// 让出 CPU/IO 优先级（THREAD_MODE_BACKGROUND_BEGIN），默认关闭。
    pub nice: bool,
    /// 并行模式下记录每个成功删除的条目，供 `-v` 在结束后输出。
    pub verbose: bool,
    /// 并行遇到第一个只读项时停止并返回 `Report.handoff`，
    /// 由调用方用顺序引擎重新遍历剩余部分（TTY 无 `-f` 的只读询问）。
    pub handoff_on_readonly: bool,
}

#[derive(Default)]
pub struct Report {
    pub removed: u64,
    pub bytes: u64,
    pub failed: Vec<(PathBuf, io::Error)>,
    pub cancelled: bool,
    /// `verbose` 模式下的已删除条目（已去 `\\?\` 前缀，目录标记为 true）。
    pub verbose: Vec<(PathBuf, bool)>,
    /// 并行引擎因遇到只读项而交回顺序引擎；调用方应忽略本次 failed 并重跑顺序引擎。
    pub handoff: bool,
}

/// 顺序遍历时的回调：询问、`-v` 输出、错误上报。路径都是绝对路径。
pub trait Sink {
    /// 要不要进入这个子目录（`-i` 时询问）。
    fn descend(&mut self, _path: &Path) -> bool {
        true
    }
    /// 要不要删掉这一项（`-i`，或未加 `-f` 时对只读项的询问）。
    fn allow(&mut self, kind: ItemKind, path: &Path, attrs: u32) -> bool;
    /// 已经删掉（`-v` 输出）。
    fn removed(&mut self, kind: ItemKind, path: &Path);
    /// 删不掉。
    fn failed(&mut self, path: &Path, error: &io::Error);
}

fn cancelled() -> bool {
    win::cancel_flag().load(Ordering::Relaxed)
}

/// 删一个文件（只读被拒时清掉只读属性再试一次）。
pub fn delete_file(path: &Path) -> io::Result<()> {
    remove_writable(path, unlink_file)
}

/// 删一个目录（只读被拒时同样处理）。
pub fn delete_dir(path: &Path) -> io::Result<()> {
    remove_writable(path, unlink_dir)
}

/// 显式接收 `&Path`，才能作为函数指针传下去。
fn unlink_file(path: &Path) -> io::Result<()> {
    fs::remove_file(path)
}

fn unlink_dir(path: &Path) -> io::Result<()> {
    fs::remove_dir(path)
}

fn remove_writable(path: &Path, remove: fn(&Path) -> io::Result<()>) -> io::Result<()> {
    match remove(path) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let metadata = fs::symlink_metadata(path)?;
            let mut permissions = metadata.permissions();
            if !permissions.readonly() {
                return Err(e);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            fs::set_permissions(path, permissions)?;
            remove(path)
        }
        other => other,
    }
}

// ---------------------------------------------------------------------------
// 进度
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Progress {
    removed: AtomicU64,
    bytes: AtomicU64,
}

impl Progress {
    fn add(&self, removed: u64, bytes: u64) {
        if removed != 0 {
            self.removed.fetch_add(removed, Ordering::Relaxed);
        }
        if bytes != 0 {
            self.bytes.fetch_add(bytes, Ordering::Relaxed);
        }
    }
}

// ---------------------------------------------------------------------------
// 并行删除
// ---------------------------------------------------------------------------

/// 一个正在被清空的文件夹。
struct Node {
    /// 只有根节点保存显示路径；子节点按 `parent + name` 在报错/显示时重建。
    path: Option<PathBuf>,
    /// 相对 `parent_dir` 的最后一段名字（遍历起点是 None）。
    name: Option<Arc<[u16]>>,
    /// 父目录句柄：子节点入队时共享父目录，`empty` 打开自己后立刻释放。
    parent_dir: Option<Arc<win::Dir>>,
    /// 本目录已打开的句柄（`empty` 时填充，`done` 取走去删）。
    dir: Option<Arc<win::Dir>>,
    /// 在 `Queue::nodes` 里的父文件夹下标；遍历起点是 None。
    parent: Option<usize>,
    /// 还没处理完的子文件夹与文件分片数。
    left: usize,
    /// 里面已经有报告过的失败：文件夹本身不必再报一次。
    failed: bool,
}

/// 一个已打开的父目录：同一目录的文件分片共用它（`Arc<Dir>`）。
struct Folder {
    dir: Arc<win::Dir>,
}

enum Task {
    Folder(usize),
    /// 所属文件夹下标、它的父目录、它的一份文件。
    Files(usize, Arc<Folder>, Vec<Child>),
}

#[derive(Default)]
struct Queue {
    nodes: Vec<Node>,
    /// 已完成的节点槽位，供后续目录复用，避免 `nodes` 随总目录数无限增长。
    free: Vec<usize>,
    folders: Vec<usize>,
    files: Vec<(usize, Arc<Folder>, Vec<Child>)>,
    active: usize,
    allowed: usize,
    failed: Vec<(PathBuf, io::Error)>,
    cancelled: bool,
}

impl Queue {
    fn alloc(&mut self, node: Node) -> usize {
        if let Some(at) = self.free.pop() {
            self.nodes[at] = node;
            at
        } else {
            let at = self.nodes.len();
            self.nodes.push(node);
            at
        }
    }

    fn release(&mut self, node: usize) {
        let n = &mut self.nodes[node];
        n.path = None;
        n.name = None;
        n.parent_dir = None;
        n.dir = None;
        n.parent = None;
        n.left = 0;
        n.failed = false;
        self.free.push(node);
    }

    /// 拼出节点显示用的完整 `\\?\` 路径（只沿父链重建，根节点保存基准）。
    fn path_of(&self, mut node: usize) -> PathBuf {
        let mut names: Vec<Arc<[u16]>> = Vec::new();
        loop {
            let n = &self.nodes[node];
            if let Some(base) = &n.path {
                let mut path = base.clone();
                for name in names.iter().rev() {
                    path.push(OsString::from_wide(name));
                }
                return path;
            }
            if let Some(name) = &n.name {
                names.push(Arc::clone(name));
            }
            match n.parent {
                Some(parent) => node = parent,
                None => return PathBuf::new(),
            }
        }
    }
}

/// 一次操作里跨文件夹保留的并发结论。
struct Pace {
    /// `RRM_PACE=fixed`：固定用线程上限，不做自适应调速（仅实验/基准对照用）。
    fixed: bool,
    /// 已完成的删除计数（原子，无锁快路径）；每 32 次才检查一次时间。
    ops: AtomicU32,
    /// 下一次允许评估的最小 ops 计数（评估后设为 n + WINDOW）。
    next_eval: AtomicU32,
    timing: Mutex<Timing>,
}

fn fixed_pace_requested() -> bool {
    std::env::var("RRM_PACE").is_ok_and(|v| v.trim().eq_ignore_ascii_case("fixed"))
}

fn initial_allowed(fixed: bool, most: usize) -> usize {
    if fixed { most } else { 1 }
}

impl Pace {
    fn new() -> Self {
        Self {
            fixed: fixed_pace_requested(),
            ops: AtomicU32::new(0),
            next_eval: AtomicU32::new(0),
            timing: Mutex::new(Timing {
                window_start: Some(Instant::now()),
                cpu_last: win::process_cpu_time(),
                ..Timing::default()
            }),
        }
    }
}

#[derive(Default)]
struct Timing {
    /// 单线程时每次删除的 CPU 时间，作为“贵不贵”的基准。
    base_cpu: Option<f64>,
    /// 见过的最好吞吐（条/秒）与得到它的并发数。
    best_rate: Option<f64>,
    best_allowed: usize,
    /// 连续没变快的窗口数。
    misses: u8,
    /// 已经 settled 之后又过了多少个窗口（每 8 个允许 +1 试探一次）。
    settled_windows: u8,
    /// 上一次评估时的 ops 计数（算窗口内实际删了多少）。
    last_ops: u32,
    window_start: Option<Instant>,
    cpu_last: Duration,
    /// 已经出现过“加了线程也没用”：之后只加减 1，不再翻倍。
    settled: bool,
}

struct Walk<'a> {
    queue: Mutex<Queue>,
    changed: Condvar,
    progress: &'a Progress,
    across: bool,
    parallel_min: usize,
    one_file_system: bool,
    /// `--one-file-system` 时起始卷的 GUID 名（同一分组内相同）。
    root_volume: Option<String>,
    pace: &'a Pace,
    most: usize,
    verbose: bool,
    handoff_on_readonly: bool,
    handoff: AtomicBool,
    log: &'a Mutex<Vec<(PathBuf, bool)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Who {
    /// 还没到值得并行的量之前，由调用线程自己干。
    Alone,
    Caller,
    Helper,
}

/// 并行删除一棵树。`path` 必须是真实目录（调用方已确认）。
pub fn remove_tree(path: &Path, plan: &Plan) -> Report {
    remove_trees(std::slice::from_ref(&path.to_path_buf()), plan)
}

/// 平铺目录超过这个条目数就边枚举边分批删除，避免整目录条目/名字同时驻留。
/// 可用 `RRM_STREAM_AFTER` 调低（测试/极端调优）。
const STREAM_AFTER: usize = 8192;

fn stream_after() -> usize {
    static THRESHOLD: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *THRESHOLD.get_or_init(|| {
        std::env::var("RRM_STREAM_AFTER")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n >= 1)
            .unwrap_or(STREAM_AFTER)
    })
}

/// 远程卷降低文件分片/并行动作阈值（网络往返延迟下，小批量也值得并行）。
fn parallel_min_for(path: &Path) -> usize {
    if win::is_remote_path(path) {
        PARALLEL_MIN_REMOTE
    } else {
        PARALLEL_MIN
    }
}

/// 并行删除多棵树。按“目录级并行策略 + 起始卷/阈值”分组：同组共享一次线程池与自适应，
/// 不同介质/不同卷各自用自己的 `across`、`root_volume` 与 `parallel_min`（多根修复）。
pub fn remove_trees(roots: &[PathBuf], plan: &Plan) -> Report {
    struct Group {
        across: bool,
        volume: Option<String>,
        parallel_min: usize,
        tops: Vec<PathBuf>,
    }
    let mut groups: Vec<Group> = Vec::new();
    for path in roots {
        // 整棵树都用 `\\?\` 路径：长路径、行尾点/空格这类名字才删得掉。
        let top = win::verbatim(path).unwrap_or_else(|_| path.clone());
        let across = win::dir_parallel_allowed(&top);
        let parallel_min = parallel_min_for(&top);
        let volume = plan
            .one_file_system
            .then(|| win::volume_name_of_root(&top))
            .flatten();
        let found = groups.iter_mut().find(|group| {
            group.across == across
                && group.parallel_min == parallel_min
                && match (&group.volume, &volume) {
                    (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                    (None, None) => true,
                    _ => false,
                }
        });
        match found {
            Some(group) => group.tops.push(top),
            None => groups.push(Group {
                across,
                volume,
                parallel_min,
                tops: vec![top],
            }),
        }
    }

    let mut report = Report::default();
    for group in groups {
        let mut part = remove_trees_group(
            &group.tops,
            plan,
            group.across,
            group.parallel_min,
            group.volume,
        );
        report.removed += part.removed;
        report.bytes += part.bytes;
        report.failed.append(&mut part.failed);
        report.verbose.append(&mut part.verbose);
        report.handoff |= part.handoff;
        if part.cancelled || part.handoff {
            report.cancelled |= part.cancelled;
            break;
        }
    }
    report.failed.sort_by(|a, b| a.0.cmp(&b.0));
    report
}

/// 删除同一调度分组内的多棵树（调用方已确认这些起始路径是绝对 `\\?\` 形式）。
fn remove_trees_group(
    tops: &[PathBuf],
    plan: &Plan,
    across: bool,
    parallel_min: usize,
    root_volume: Option<String>,
) -> Report {
    let mut report = Report::default();
    let mut nodes: Vec<Node> = Vec::new();
    let mut folders: Vec<usize> = Vec::new();
    for top in tops {
        // 顶层目录先打开：整棵树都按“父句柄 + 名字”操作，S-2 不再依赖全路径回退。
        match win::open_top_dir(top) {
            Ok(dir) => {
                folders.push(nodes.len());
                nodes.push(Node {
                    path: Some(top.clone()),
                    name: None,
                    parent_dir: None,
                    dir: Some(Arc::new(dir)),
                    parent: None,
                    left: 0,
                    failed: false,
                });
            }
            Err(e) => report.failed.push((win::plain(top), e)),
        }
    }
    if nodes.is_empty() {
        return report;
    }
    let progress = Arc::new(Progress::default());
    // 监控线程用 Condvar 等待：收尾时立即唤醒，不会为了一下短删除白等 200 ms。
    let stop = Arc::new((Mutex::new(false), Condvar::new()));
    let monitor =
        (!plan.quiet && std::io::IsTerminal::is_terminal(&std::io::stderr())).then(|| {
            let progress = Arc::clone(&progress);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                use std::io::Write as _;
                let (lock, cv) = &*stop;
                let mut done = lock.lock().unwrap();
                let mut last = 0u64;
                loop {
                    let (guard, _) = cv.wait_timeout(done, Duration::from_millis(200)).unwrap();
                    done = guard;
                    if *done {
                        break;
                    }
                    let now = progress.removed.load(Ordering::Relaxed);
                    let rate = now.saturating_sub(last) * 5;
                    last = now;
                    let _ = write!(std::io::stderr(), "\r删除中 {now} 项  {rate}/s      ");
                    let _ = std::io::stderr().flush();
                }
            })
        });

    let pace = Pace::new();
    let most = plan.threads.clamp(1, 32);
    let log = Mutex::new(Vec::new());
    let walk = Walk {
        queue: Mutex::new(Queue {
            nodes,
            folders,
            allowed: initial_allowed(pace.fixed, most),
            ..Queue::default()
        }),
        changed: Condvar::new(),
        progress: &progress,
        across,
        parallel_min,
        one_file_system: plan.one_file_system,
        root_volume,
        pace: &pace,
        most,
        verbose: plan.verbose,
        handoff_on_readonly: plan.handoff_on_readonly,
        handoff: AtomicBool::new(false),
        log: &log,
    };

    let caller = plan.nice.then(win::Background::begin);
    let sharing = walk.work(Who::Alone);
    if sharing {
        std::thread::scope(|scope| {
            for _ in 1..walk.most {
                scope.spawn(|| {
                    let _helper = plan.nice.then(win::Background::begin);
                    walk.work(Who::Helper)
                });
            }
            walk.work(Who::Caller);
        });
    }
    drop(caller);

    {
        let (lock, cv) = &*stop;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    if let Some(monitor) = monitor {
        let _ = monitor.join();
        use std::io::Write as _;
        let _ = write!(std::io::stderr(), "\r{}\r", " ".repeat(48));
        let _ = std::io::stderr().flush();
    }

    let handoff = walk.handoff.load(Ordering::Relaxed);
    let queue = walk.queue.into_inner().unwrap();
    report.failed.extend(queue.failed);
    report.cancelled = queue.cancelled;
    report.handoff = handoff;
    report.removed = progress.removed.load(Ordering::Relaxed);
    report.bytes = progress.bytes.load(Ordering::Relaxed);
    report.verbose = std::mem::take(&mut *log.lock().unwrap());
    report
}

impl Walk<'_> {
    /// 一直做事，直到没有任务或被取消。`who` 是 Alone 时，返回 true 表示现在值得开线程了。
    fn work(&self, who: Who) -> bool {
        let mut seen = 0;
        while let Some(task) = self.next(who) {
            seen += match task {
                Task::Folder(node) => self.empty(node),
                Task::Files(node, folder, files) => {
                    let failed = self.remove(&folder.dir, node, &files);
                    drop(folder);
                    self.done(node, failed);
                    files.len()
                }
            };
            let mut queue = self.queue.lock().unwrap();
            queue.active -= 1;
            let finished = queue.active == 0 || queue.cancelled;
            let spare = queue.allowed > queue.active;
            let has_files = !queue.files.is_empty();
            let has_folders = !queue.folders.is_empty();
            let share = has_files || (self.across && queue.folders.len() > 1);
            // 收尾/取消要叫醒所有等待者退出。
            // 只完成一个任务时：通常只需叫醒一个（空出的槽位）；
            // 唯一例外是 `across=false` 且只剩目录任务——只有 Caller 能领，必须全唤醒。
            let wake_all = finished || (spare && !has_files && has_folders && !self.across);
            let wake_one = spare && !wake_all && (has_files || (self.across && has_folders));
            drop(queue);
            if wake_all {
                self.changed.notify_all();
            } else if wake_one {
                self.changed.notify_one();
            }
            if who == Who::Alone && seen >= self.parallel_min && share {
                return true;
            }
        }
        false
    }

    fn next(&self, who: Who) -> Option<Task> {
        let mut queue = self.queue.lock().unwrap();
        loop {
            if queue.cancelled || self.handoff.load(Ordering::Relaxed) {
                return None;
            }
            let task = if queue.active >= queue.allowed {
                None
            } else if let Some((node, dir, files)) = queue.files.pop() {
                Some(Task::Files(node, dir, files))
            } else if self.across || who != Who::Helper {
                queue.folders.pop().map(Task::Folder)
            } else {
                None
            };
            if task.is_some() {
                queue.active += 1;
                return task;
            }
            if queue.active == 0 && queue.folders.is_empty() {
                return None;
            }
            queue = self.changed.wait(queue).unwrap();
        }
    }

    fn is_cancelled(&self) -> bool {
        let stop = cancelled();
        if stop {
            self.queue.lock().unwrap().cancelled = true;
        }
        stop
    }

    fn report(&self, path: PathBuf, error: io::Error) {
        self.queue.lock().unwrap().failed.push((path, error));
    }

    /// 沿父链重建节点显示路径（只在报错/`-v` 时调用）。
    fn node_path(&self, node: usize) -> PathBuf {
        self.queue.lock().unwrap().path_of(node)
    }

    /// 拼出某子项的完整路径；base 缓存该目录的基准路径。
    fn child_path(&self, node: usize, base: &mut Option<PathBuf>, child: &Child) -> PathBuf {
        let base = base.get_or_insert_with(|| self.node_path(node));
        base.join(child.os_name())
    }

    /// 列出文件夹 `node`，删掉里面的文件（太多就分片/流式删，超大平铺目录不整表驻留），
    /// 把子文件夹排进队列。
    fn empty(&self, node: usize) -> usize {
        if self.is_cancelled() || self.handoff.load(Ordering::Relaxed) {
            return 0;
        }
        let (name, parent_dir, opened) = {
            let queue = self.queue.lock().unwrap();
            let n = &queue.nodes[node];
            (n.name.clone(), n.parent_dir.clone(), n.dir.clone())
        };
        let dir = match opened {
            Some(dir) => dir,
            None => {
                let (Some(parent), Some(name)) = (parent_dir, name) else {
                    self.leave(node, true);
                    return 0;
                };
                let opened = parent.open_child_dir(&name);
                let dir = match opened {
                    Ok(dir) => match dir.is_name_surrogate() {
                        Ok(false) => {
                            let dir = Arc::new(dir);
                            self.queue.lock().unwrap().nodes[node].dir = Some(Arc::clone(&dir));
                            dir
                        }
                        Ok(true) => {
                            drop(dir);
                            let failed = match parent.remove_dir_link(&name) {
                                Ok(()) => {
                                    self.progress.add(1, 0);
                                    self.paced();
                                    false
                                }
                                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                                Err(e) => {
                                    let path = self.node_path(node);
                                    self.report(win::plain(&path), e);
                                    true
                                }
                            };
                            drop(parent);
                            self.leave(node, failed);
                            return 0;
                        }
                        Err(e) => {
                            drop(dir);
                            drop(parent);
                            let path = self.node_path(node);
                            self.report(win::plain(&path), e);
                            self.leave(node, true);
                            return 0;
                        }
                    },
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        drop(parent);
                        self.leave(node, false);
                        return 0;
                    }
                    Err(e) => {
                        drop(parent);
                        let path = self.node_path(node);
                        self.report(win::plain(&path), e);
                        self.leave(node, true);
                        return 0;
                    }
                };
                drop(parent);
                dir
            }
        };
        let mut folders = Vec::new();
        let mut files = Vec::new();
        let mut links = Vec::new();
        let mut streaming = false;
        let mut stream_chunk: Vec<Child> = Vec::new();
        let stream_limit = stream_after();
        let per = (self.most * 32).clamp(64, 256);
        let mut failed = false;
        let mut seen = 0usize;
        let scanned = dir.for_each_entry(|kind, attrs, size, tag, units| {
            if self.is_cancelled() || self.handoff.load(Ordering::Relaxed) {
                return false;
            }
            seen += 1;
            let child = Child {
                name: Arc::from(units),
                attrs,
                size,
                kind,
                reparse_tag: tag,
            };
            if !streaming && seen > stream_limit {
                // 超大目录：已读到的文件立刻纳入流式分片，之后边枚举边删。
                streaming = true;
                stream_chunk.append(&mut files);
            }
            if streaming && kind == Kind::File {
                stream_chunk.push(child);
                if stream_chunk.len() >= per {
                    let chunk = std::mem::take(&mut stream_chunk);
                    failed |= self.remove(&dir, node, &chunk);
                    if self.handoff.load(Ordering::Relaxed) {
                        return false;
                    }
                }
                return true;
            }
            match kind {
                Kind::Dir => folders.push(child),
                Kind::DirLink => links.push(child),
                Kind::File => files.push(child),
            }
            true
        });
        if let Err(e) = scanned {
            let gone = e.kind() == io::ErrorKind::NotFound;
            if !gone {
                let path = self.node_path(node);
                self.report(win::plain(&path), e);
            }
            self.leave(node, !gone);
            return 0;
        }
        if self.is_cancelled() || self.handoff.load(Ordering::Relaxed) {
            return 0;
        }
        let count = seen;
        let mut logged_links = Vec::new();
        let link_base = if links.is_empty() {
            None
        } else {
            Some(self.node_path(node))
        };
        for child in &links {
            if self.is_cancelled() || self.handoff.load(Ordering::Relaxed) {
                break;
            }
            let base = link_base.as_deref().unwrap_or_else(|| Path::new(""));
            // --one-file-system 只跳过挂到其他卷的目录挂载点；同卷 junction / 目录符号链接
            // 本来就不跨卷，照常只删链接本身。
            if self.one_file_system && child.reparse_tag == win::IO_REPARSE_TAG_MOUNT_POINT {
                let full = base.join(child.os_name());
                if win::is_other_volume_mount(&full, child.reparse_tag, self.root_volume.as_deref())
                {
                    eprintln!(
                        "{}: skipping {}, since it's on a different device",
                        crate::prog(),
                        crate::quote(&win::plain(&full).to_string_lossy())
                    );
                    failed = true;
                    continue;
                }
            }
            if self.handoff_on_readonly && child.attrs & win::ATTR_READONLY != 0 {
                self.request_handoff();
                failed = true;
                break;
            }
            match dir.remove_dir_link(&child.name) {
                Ok(()) => {
                    self.progress.add(1, 0);
                    if self.verbose {
                        let full = base.join(child.os_name());
                        logged_links.push((win::plain(&full), false));
                    }
                    self.paced();
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    let full = base.join(child.os_name());
                    self.report(win::plain(&full), e);
                    failed = true;
                }
            }
        }
        if !logged_links.is_empty() {
            self.log.lock().unwrap().extend(logged_links);
        }
        if self.handoff.load(Ordering::Relaxed) {
            return 0;
        }
        let mut shares = Vec::new();
        if streaming {
            if !stream_chunk.is_empty() {
                failed |= self.remove(&dir, node, &stream_chunk);
                if self.handoff.load(Ordering::Relaxed) {
                    return 0;
                }
            }
        } else if files.len() < self.parallel_min {
            if !files.is_empty() {
                failed |= self.remove(&dir, node, &files);
            }
        } else {
            // 分片大小随线程上限自适应：线程越多，每片越小；控制在 16..=256。
            let per = (files.len() / (self.most * 8).max(1)).clamp(16, 256);
            let folder = Arc::new(Folder {
                dir: Arc::clone(&dir),
            });
            let mut iter = files.into_iter();
            loop {
                let chunk: Vec<Child> = iter.by_ref().take(per).collect();
                if chunk.is_empty() {
                    break;
                }
                shares.push((node, Arc::clone(&folder), chunk));
            }
            shares.reverse();
        }
        let added = folders.len() + shares.len();
        let mut queue = self.queue.lock().unwrap();
        queue.nodes[node].left = added + 1;
        for child in folders.into_iter().rev() {
            let at = queue.alloc(Node {
                path: None,
                name: Some(child.name),
                parent_dir: Some(Arc::clone(&dir)),
                dir: None,
                parent: Some(node),
                left: 0,
                failed: false,
            });
            queue.folders.push(at);
        }
        queue.files.append(&mut shares);
        let wake_n = if queue.allowed > queue.active
            && (!queue.files.is_empty() || (self.across && !queue.folders.is_empty()))
        {
            added.min(queue.allowed - queue.active)
        } else {
            0
        };
        drop(queue);
        drop(dir);
        for _ in 0..wake_n {
            self.changed.notify_one();
        }
        self.done(node, failed);
        count
    }

    /// 删掉 `files` 里的普通文件（都按“父句柄 + 名字”删，失败按规则回退完整路径）。
    fn remove(&self, dir: &win::Dir, node: usize, files: &[Child]) -> bool {
        let mut failed = false;
        let mut removed = 0u64;
        let mut bytes = 0u64;
        let mut logged = Vec::new();
        let mut base_path: Option<PathBuf> = None;
        for child in files {
            if self.is_cancelled() {
                break;
            }
            if self.handoff.load(Ordering::Relaxed) {
                failed = true;
                break;
            }
            if self.handoff_on_readonly
                && child.kind == Kind::File
                && child.attrs & win::ATTR_READONLY != 0
            {
                self.request_handoff();
                failed = true;
                break;
            }
            // 递归删除只走句柄 + 相对名，不再退回完整路径（防止祖先被换成链接时跟随）。
            let result = dir.remove_file(&child.name);
            match result {
                Ok(()) => {
                    removed += 1;
                    if child.kind == Kind::File && child.attrs & win::ATTR_REPARSE == 0 {
                        bytes += child.size;
                    }
                    if self.verbose {
                        let full = self.child_path(node, &mut base_path, child);
                        logged.push((win::plain(&full), false));
                    }
                    self.paced();
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    let full = self.child_path(node, &mut base_path, child);
                    self.report(win::plain(&full), e);
                    failed = true;
                }
            }
        }
        if !logged.is_empty() {
            self.log.lock().unwrap().extend(logged);
        }
        if removed > 0 {
            self.progress.add(removed, bytes);
        }
        failed
    }

    /// 文件夹 `node` 里又少了一个待处理项；最后一个处理完的人用句柄删掉它，再往上交给父文件夹。
    fn done(&self, mut node: usize, mut failed: bool) {
        loop {
            if self.handoff.load(Ordering::Relaxed) {
                return;
            }
            let mut queue = self.queue.lock().unwrap();
            if queue.cancelled {
                return;
            }
            {
                let at = &mut queue.nodes[node];
                at.left -= 1;
                at.failed |= failed;
                if at.left > 0 {
                    return;
                }
                failed = at.failed;
            }
            let parent = queue.nodes[node].parent;
            let dir = queue.nodes[node].dir.take();
            drop(queue);
            match dir {
                Some(dir) => match Arc::try_unwrap(dir) {
                    Ok(dir) => match dir.delete() {
                        Ok(()) => {
                            self.progress.add(1, 0);
                            if self.verbose {
                                let path = self.node_path(node);
                                self.log.lock().unwrap().push((win::plain(&path), true));
                            }
                            self.paced();
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => {
                            // 里面已经有报告过的失败，文件夹本身不再报一次。
                            if !failed {
                                let path = self.node_path(node);
                                self.report(win::plain(&path), e);
                                failed = true;
                            }
                        }
                    },
                    Err(shared) => {
                        // 正常情况下所有引用在 done 之前都已释放；异常时绝不回退完整路径删除。
                        drop(shared);
                        if !failed {
                            let path = self.node_path(node);
                            self.report(
                                win::plain(&path),
                                io::Error::other("directory handle was still shared"),
                            );
                            failed = true;
                        }
                    }
                },
                None => {
                    if !failed {
                        let path = self.node_path(node);
                        self.report(
                            win::plain(&path),
                            io::Error::other("directory handle was not retained"),
                        );
                        failed = true;
                    }
                }
            }
            {
                let mut queue = self.queue.lock().unwrap();
                queue.release(node);
            }
            let Some(parent) = parent else { return };
            node = parent;
        }
    }

    fn request_handoff(&self) {
        if !self.handoff.swap(true, Ordering::Relaxed) {
            crate::stats::bump(crate::stats::HANDOFF);
            let queue = self.queue.lock().unwrap();
            drop(queue);
            self.changed.notify_all();
        }
    }

    fn leave(&self, node: usize, failed: bool) {
        let parent = {
            let mut queue = self.queue.lock().unwrap();
            let parent = queue.nodes[node].parent;
            queue.release(node);
            parent
        };
        if let Some(parent) = parent {
            self.done(parent, failed);
        }
    }

    /// 一次删除成功之后：每 32 次才做一次时间检查，超过 250 ms 且到点才评估。
    fn paced(&self) {
        if self.pace.fixed {
            return;
        }
        let n = self.pace.ops.fetch_add(1, Ordering::Relaxed) + 1;
        if !n.is_multiple_of(32) {
            return;
        }
        if n < self.pace.next_eval.load(Ordering::Relaxed) {
            return;
        }
        let mut timing = self.pace.timing.lock().unwrap();
        let now = Instant::now();
        let start = timing.window_start.unwrap_or(now);
        let elapsed = now.saturating_duration_since(start);
        // 窗口太短就攒到 250 ms 再看：刚启动/极快目录的窗口噪声大，动不动调线程反而抖。
        if elapsed < Duration::from_millis(250) {
            return;
        }
        let mut queue = self.queue.lock().unwrap();
        let cpu = win::process_cpu_time();
        let cpu_delta = cpu.saturating_sub(timing.cpu_last);
        let count = n.wrapping_sub(timing.last_ops).max(1);
        let active = queue.active.max(1).min(queue.allowed);
        timing.last_ops = n;
        timing.window_start = Some(now);
        timing.cpu_last = cpu;
        let allowed = pace_of(
            &mut timing,
            queue.allowed,
            active,
            self.most,
            elapsed,
            count,
            cpu_delta,
        );
        drop(timing);
        self.pace
            .next_eval
            .store(n.saturating_add(WINDOW), Ordering::Relaxed);
        crate::stats::record_pace_window(
            elapsed.as_millis(),
            allowed,
            active,
            f64::from(count) / elapsed.as_secs_f64(),
            cpu_delta.as_secs_f64() * 1000.0 / f64::from(count),
        );
        let more = allowed > queue.allowed;
        queue.allowed = allowed;
        drop(queue);
        if more {
            self.changed.notify_all();
        }
    }
}

// ---------------------------------------------------------------------------
// 顺序删除
// ---------------------------------------------------------------------------

struct Frame {
    path: PathBuf,
    attrs: u32,
    /// 这个目录的句柄：列出子项、删除文件/链接、最后删目录本身都走它。
    dir: win::Dir,
    children: Vec<Child>,
    /// 子树里有真实删除错误：不尝试删本目录、不重复报错，把状态传给父帧。
    failed: bool,
    /// 子树被有意跳过（例如拒绝 descend、拒绝删子目录、--one-file-system 跳过）：
    /// 不尝试删本目录、不提示、不报错，把状态传给父帧（GNU mark_ancestor_dirs 语义）。
    blocked: bool,
}

impl Frame {
    fn mark_failed_in_parent(stack: &mut [Frame]) {
        if let Some(parent) = stack.last_mut() {
            parent.failed = true;
        }
    }

    fn mark_blocked_in_parent(stack: &mut [Frame]) {
        if let Some(parent) = stack.last_mut() {
            parent.blocked = true;
        }
    }
}

/// 顺序删除一棵树。返回是否被 Ctrl+C 中断。
pub fn remove_tree_seq(top: &Path, one_file_system: bool, sink: &mut dyn Sink) -> bool {
    let top = win::verbatim(top).unwrap_or_else(|_| top.to_path_buf());
    let top = top.as_path();
    let attrs = match win::attributes(top) {
        Ok(attrs) => attrs,
        Err(e) => {
            sink.failed(top, &e);
            return false;
        }
    };
    let dir = match win::open_top_dir(top) {
        Ok(dir) => dir,
        Err(e) => {
            sink.failed(top, &e);
            return false;
        }
    };
    let children = match dir.list() {
        Ok(children) => children,
        Err(e) => {
            sink.failed(top, &e);
            return false;
        }
    };
    // 与 GNU 一致：空目录不问 descend，直接进入后面的 remove directory 询问。
    if !children.is_empty() && !sink.descend(top) {
        return false;
    }
    let root_volume = one_file_system
        .then(|| win::volume_name_of_root(top))
        .flatten();
    let mut stack: Vec<Frame> = vec![Frame {
        path: top.to_path_buf(),
        attrs,
        dir,
        children,
        failed: false,
        blocked: false,
    }];
    loop {
        if cancelled() {
            return true;
        }
        let Some(frame) = stack.last_mut() else {
            return false;
        };
        let Some(child) = frame.children.pop() else {
            // 目录空了：按 failed/blocked 决定是否询问并删除（起点目录也一样）。
            let frame = stack.pop().unwrap();
            if frame.failed {
                Frame::mark_failed_in_parent(&mut stack);
                continue;
            }
            if frame.blocked {
                Frame::mark_blocked_in_parent(&mut stack);
                continue;
            }
            if sink.allow(ItemKind::Dir, &frame.path, frame.attrs) {
                // 句柄带 DELETE 权，POSIX 语义下关闭最后一个引用时目录消失。
                match frame.dir.delete() {
                    Ok(()) => sink.removed(ItemKind::Dir, &frame.path),
                    // 树内条目在遍历期间消失（例如链接目标/并发删除）：与并行引擎一致，静默忽略。
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        sink.failed(&frame.path, &e);
                        Frame::mark_failed_in_parent(&mut stack);
                    }
                }
            } else {
                // 用户拒绝删这个子目录：目录仍非空，父目录不能再尝试/报错。
                Frame::mark_blocked_in_parent(&mut stack);
            }
            continue;
        };
        let path = frame.path.join(child.os_name());
        match child.kind {
            Kind::Dir => {
                let opened = match frame.dir.open_child_dir(&child.name) {
                    Ok(dir) => dir,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => {
                        sink.failed(&path, &e);
                        frame.failed = true;
                        continue;
                    }
                };
                match opened.is_name_surrogate() {
                    Ok(false) => {}
                    Ok(true) => {
                        // 枚举后、进入前被换成链接：只删链接本身，不进入。
                        drop(opened);
                        let tag = win::attribute_tag(&path).map_or(0, |(_, tag)| tag);
                        if one_file_system
                            && win::is_other_volume_mount(&path, tag, root_volume.as_deref())
                        {
                            eprintln!(
                                "{}: skipping {}, since it's on a different device",
                                crate::prog(),
                                crate::quote(&win::plain(&path).to_string_lossy())
                            );
                            frame.blocked = true;
                            continue;
                        }
                        if !sink.allow(ItemKind::Link, &path, child.attrs) {
                            frame.blocked = true;
                            continue;
                        }
                        match frame.dir.remove_dir_link(&child.name) {
                            Ok(()) => sink.removed(ItemKind::Link, &path),
                            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                            Err(e) => {
                                sink.failed(&path, &e);
                                frame.failed = true;
                            }
                        }
                        continue;
                    }
                    Err(e) => {
                        sink.failed(&path, &e);
                        frame.failed = true;
                        continue;
                    }
                }
                let children = match opened.list() {
                    Ok(children) => children,
                    Err(e) => {
                        sink.failed(&path, &e);
                        frame.failed = true;
                        continue;
                    }
                };
                // 空目录不问 descend（GNU 只问 remove directory）；
                // 非空目录先展开再问，拒绝则父目录也不尝试删除。
                if !children.is_empty() && !sink.descend(&path) {
                    frame.blocked = true;
                    continue;
                }
                stack.push(Frame {
                    path,
                    attrs: child.attrs,
                    dir: opened,
                    children,
                    failed: false,
                    blocked: false,
                });
            }
            Kind::DirLink => {
                // --one-file-system：只跳过挂到其他卷的目录挂载点；同卷 junction / 目录
                // 符号链接照常只删链接本身。
                if one_file_system
                    && win::is_other_volume_mount(&path, child.reparse_tag, root_volume.as_deref())
                {
                    eprintln!(
                        "{}: skipping {}, since it's on a different device",
                        crate::prog(),
                        crate::quote(&win::plain(&path).to_string_lossy())
                    );
                    frame.blocked = true;
                    continue;
                }
                if !sink.allow(ItemKind::Link, &path, child.attrs) {
                    frame.blocked = true;
                    continue;
                }
                match frame.dir.remove_dir_link(&child.name) {
                    Ok(()) => sink.removed(ItemKind::Link, &path),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        sink.failed(&path, &e);
                        frame.failed = true;
                    }
                }
            }
            Kind::File => {
                if !sink.allow(ItemKind::File, &path, child.attrs) {
                    // 拒绝删普通文件：父目录仍会被询问/尝试一次（与 Git rm 实测一致），不置 blocked。
                    continue;
                }
                // 递归删除只走句柄 + 相对名（旧文件系统只读由 remove_file 在句柄上清属性），
                // 不再退回完整路径，避免祖先被换链接时跟随。
                let result = frame.dir.remove_file(&child.name);
                match result {
                    Ok(()) => sink.removed(ItemKind::File, &path),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        sink.failed(&path, &e);
                        frame.failed = true;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 并发数：吞吐 + CPU 成本
// ---------------------------------------------------------------------------

/// 一个窗口（[`WINDOW`] 次删除）之后允许多少个线程同时干。
///
/// 这是一个“非对称爬山”：
/// - **上涨快**：只要这个窗口的吞吐比“见过的最好吞吐”再快一点（2→4 往往只有几个
///   百分点，用固定百分比当门槛会把真实提升当成噪声挡掉），且每次删除的 CPU 成本
///   没有涨过 [`MAX_CPU_GROWTH`]，就再加一个档位（先翻倍，确认变慢过之后只 +1）；
/// - **下跌慢**：只有连续 [`MISSES_BEFORE_SETTLE`] 个窗口都没有变快，才退回
///   “吞吐最好的那个并发数”。只给一个窗口的话，一次噪声就会永久压回 1 线程。
///
/// 这样单目录（所有删除都争用同一棵目录索引、又被实时杀软串行化）也能爬到 4 线程：
/// 实测 1→2 线程吞吐 +15~25%，2→4 再 +2~8%，4→8 反而 −5%（CPU 却是 1.87×），
/// 于是在 4 停住。
fn pace_of(
    timing: &mut Timing,
    allowed: usize,
    active: usize,
    most: usize,
    window: Duration,
    count: u32,
    cpu_delta: Duration,
) -> usize {
    let allowed = allowed.max(1);
    // 实际并发才是这个档位的真实成本：线程池上限是 8 不代表 8 个都在干。
    let effective = active.max(1).min(allowed);
    let rate = f64::from(count.max(1)) / window.as_secs_f64().max(1e-9);
    let per_op_cpu = cpu_delta.as_secs_f64() / f64::from(count.max(1));
    if allowed <= 1 || timing.base_cpu.is_none() {
        timing.base_cpu = Some(
            timing
                .base_cpu
                .map_or(per_op_cpu, |base| base.min(per_op_cpu)),
        );
    }
    // 首个窗口只建立基准（base_cpu / best_rate / best_allowed），不急着加减线程。
    if timing.best_rate.is_none() {
        timing.best_rate = Some(rate);
        timing.best_allowed = effective;
        timing.misses = 0;
        return grow(allowed, most, timing.settled);
    }
    let cpu_ratio = match timing.base_cpu {
        Some(base) if base > 0.0 => per_op_cpu / base,
        _ => 1.0,
    };
    // 只要比“见过的最好吞吐”快一点，就认这个档位（2→4 往往只有几个百分点，
    // 用固定百分比当门槛会把真实提升当成噪声挡掉）。
    let improved = rate > timing.best_rate.unwrap_or(0.0);
    let cpu_ok = cpu_ratio <= MAX_CPU_GROWTH;

    if improved && cpu_ok {
        timing.best_rate = Some(rate);
        timing.best_allowed = effective;
        timing.misses = 0;
        return grow(allowed, most, timing.settled);
    }

    timing.misses += 1;
    if timing.misses >= MISSES_BEFORE_SETTLE {
        timing.settled = true;
        timing.settled_windows = timing.settled_windows.wrapping_add(1);
        // 定住之后每 8 个窗口仍允许 +1 试探一次，避免一次偶发变慢永久锁死低并发。
        if timing.settled_windows.is_multiple_of(8) {
            return (allowed + 1).min(most);
        }
        return timing.best_allowed.max(1);
    }
    // 还没到退回的时候：保持当前档位，再给一个窗口。
    allowed
}

fn grow(allowed: usize, most: usize, settled: bool) -> usize {
    if allowed >= most {
        most
    } else if settled {
        allowed + 1
    } else {
        (allowed * 2).min(most)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 以 `rate` 条/秒跑一个窗口（`count` 次删除共花 `cpu` 的 CPU）。
    fn window(timing: &mut Timing, allowed: usize, rate: f64, cpu: Duration) -> usize {
        window_with_active(timing, allowed, allowed, rate, cpu)
    }

    fn window_with_active(
        timing: &mut Timing,
        allowed: usize,
        active: usize,
        rate: f64,
        cpu: Duration,
    ) -> usize {
        let count = WINDOW;
        let wall = Duration::from_secs_f64(f64::from(count) / rate);
        pace_of(timing, allowed, active, 8, wall, count, cpu)
    }

    #[test]
    fn best_allowed_records_the_effective_concurrency() {
        let mut timing = Timing::default();
        // 上限 4 但实际只有 2 个线程在干：记有效并发 2，但增长仍从上限 4 起算。
        assert_eq!(
            window_with_active(&mut timing, 4, 2, 1000.0, Duration::from_millis(10)),
            8
        );
        assert_eq!(timing.best_allowed, 2);
    }

    #[test]
    fn settled_mode_probes_one_more_thread_every_eight_windows() {
        let mut timing = Timing::default();
        // 1 → 2，然后 2 一直不提速：settle 回 1（best_allowed=1）
        assert_eq!(window(&mut timing, 1, 1000.0, Duration::from_millis(10)), 2);
        assert_eq!(window(&mut timing, 2, 900.0, Duration::from_millis(11)), 2);
        assert_eq!(window(&mut timing, 2, 900.0, Duration::from_millis(11)), 1);
        assert!(timing.settled);
        let mut last = 1;
        for _ in 2..=8 {
            last = window(&mut timing, last, 900.0, Duration::from_millis(11));
        }
        // 第 8 个 settled 窗口（上面循环结束处）返回 2 做试探
        assert_eq!(last, 2);
        assert_eq!(window(&mut timing, 2, 900.0, Duration::from_millis(11)), 1);
    }

    #[test]
    fn climbs_while_each_level_is_faster() {
        let mut timing = Timing::default();
        assert_eq!(window(&mut timing, 1, 1000.0, Duration::from_millis(10)), 2);
        assert_eq!(window(&mut timing, 2, 1500.0, Duration::from_millis(9)), 4);
        assert_eq!(window(&mut timing, 4, 1600.0, Duration::from_millis(10)), 8);
        // 8 线程反而慢：第一个窗口只记一次 miss，保持 8
        assert_eq!(window(&mut timing, 8, 1400.0, Duration::from_millis(12)), 8);
        // 第二个窗口仍然没变快：退回吞吐最好的 4
        assert_eq!(window(&mut timing, 8, 1400.0, Duration::from_millis(12)), 4);
        assert!(timing.settled);
    }

    #[test]
    fn a_tiny_gain_still_counts() {
        // 2→4 线程的真实提升常常只有 2~3%，不能被当成噪声挡掉。
        let mut timing = Timing::default();
        assert_eq!(window(&mut timing, 1, 1000.0, Duration::from_millis(10)), 2);
        assert_eq!(window(&mut timing, 2, 1020.0, Duration::from_millis(10)), 4);
    }

    #[test]
    fn one_noisy_window_does_not_settle() {
        let mut timing = Timing::default();
        assert_eq!(window(&mut timing, 1, 1000.0, Duration::from_millis(10)), 2);
        // 噪声：这一窗比单线程还慢，只记一次 miss，仍留在 2
        assert_eq!(window(&mut timing, 2, 900.0, Duration::from_millis(11)), 2);
        // 下一窗真的更快：继续加
        assert_eq!(window(&mut timing, 2, 1200.0, Duration::from_millis(9)), 4);
    }

    #[test]
    fn cpu_blowup_stops_growth() {
        let mut timing = Timing::default();
        assert_eq!(window(&mut timing, 1, 1000.0, Duration::from_millis(10)), 2);
        // 快 50%，但每次删除的 CPU 是 2.5 倍：不认
        assert_eq!(window(&mut timing, 2, 1500.0, Duration::from_millis(25)), 2);
        assert_eq!(window(&mut timing, 2, 1500.0, Duration::from_millis(25)), 1);
    }

    #[test]
    fn nothing_ever_improves_so_it_returns_to_one_thread() {
        let mut timing = Timing::default();
        assert_eq!(window(&mut timing, 1, 1000.0, Duration::from_millis(10)), 2);
        assert_eq!(window(&mut timing, 2, 900.0, Duration::from_millis(11)), 2);
        assert_eq!(window(&mut timing, 2, 900.0, Duration::from_millis(11)), 1);
    }

    #[test]
    fn non_surrogate_reparse_points_keep_their_file_or_dir_kind() {
        use win::{ATTR_DIRECTORY, ATTR_REPARSE};
        assert_eq!(ItemKind::of(ATTR_REPARSE, 0x8000_0017), ItemKind::File); // WOF 文件
        assert_eq!(ItemKind::of(ATTR_REPARSE, 0x9000_001A), ItemKind::File); // 云占位符
        assert_eq!(
            ItemKind::of(ATTR_REPARSE | ATTR_DIRECTORY, 0x9000_001C),
            ItemKind::Dir
        );
        assert_eq!(ItemKind::of(ATTR_REPARSE, 0xA000_000C), ItemKind::Link);
    }

    #[test]
    fn a_slow_cold_start_still_tries_two_threads() {
        let mut timing = Timing::default();
        assert_eq!(window(&mut timing, 1, 100.0, Duration::from_millis(10)), 2);
        assert_eq!(window(&mut timing, 2, 210.0, Duration::from_millis(9)), 4);
    }

    #[test]
    fn fixed_pace_starts_at_full_concurrency() {
        assert_eq!(initial_allowed(true, 8), 8);
        assert_eq!(initial_allowed(false, 8), 1);
        assert_eq!(initial_allowed(true, 1), 1);
    }

    #[test]
    fn remote_volumes_use_a_lower_parallel_threshold() {
        assert_eq!(
            parallel_min_for(Path::new(r"\\?\UNC\server\share\dir")),
            PARALLEL_MIN_REMOTE
        );
        assert_eq!(
            parallel_min_for(Path::new(r"\\server\share\dir")),
            PARALLEL_MIN_REMOTE
        );
        assert_eq!(parallel_min_for(Path::new(r"C:\Windows")), PARALLEL_MIN);
    }
}
