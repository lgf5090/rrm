//! rrm：与 GNU rm（git bash 的 `rm`）行为对齐的 Windows 删除工具，
//! 删除引擎与“快速回收站”移植自 Arke（AGPL-3.0-only）。

mod cli;
mod lang;
mod paths;
mod purge;
mod recycle;
mod stats;
mod win;

use std::fs;
use std::io::{self, IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use cli::{Interactive, Options, PreserveRoot};
use paths::Mapped;
use purge::{ItemKind, Sink};

/// 哪些字符在单引号里也不安全：Cc 控制字符、单引号，以及会被终端当成格式控制的
/// Cf 字符（bidi 覆盖/隔离、零宽、BOM）和行/段分隔符。
fn needs_escape(c: char) -> bool {
    c.is_control()
        || c == '\''
        || matches!(
            c,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{2028}'
                | '\u{2029}'
        )
}

/// 把名字包成 shell 安全的形式：普通名字 `'name'`；含控制字符、格式字符或单引号时用 `$'...'`
/// （`\n` `\r` `\t` `\\` `\'`，其余按 UTF-8 字节写成 `\xNN`）。
pub fn quote(name: &str) -> String {
    if !name.chars().any(needs_escape) {
        return format!("'{name}'");
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(name.len() + 8);
    out.push_str("$'");
    for c in name.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c if needs_escape(c) => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).as_bytes() {
                    out.push('\\');
                    out.push('x');
                    out.push(char::from(HEX[usize::from(b >> 4)]));
                    out.push(char::from(HEX[usize::from(b & 0x0F)]));
                }
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// 程序名（argv[0] 的文件茎）：复制/改名为 `rm.exe` 后错误前缀跟着变成 `rm:`。
pub fn prog() -> &'static str {
    static PROG: OnceLock<String> = OnceLock::new();
    PROG.get_or_init(program_name)
}

fn program_name() -> String {
    std::env::args_os()
        .next()
        .map(PathBuf::from)
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "rrm".to_owned())
}

fn main() -> ExitCode {
    match cli::parse(prog(), std::env::args_os().skip(1)) {
        Ok(cli::Parsed::Help) => {
            print!("{}", cli::HELP);
            ExitCode::SUCCESS
        }
        Ok(cli::Parsed::Version) => {
            println!(
                "{} {} (rm-compatible delete for Windows)",
                prog(),
                cli::VERSION
            );
            ExitCode::SUCCESS
        }
        Ok(cli::Parsed::Run(options, operands)) => {
            let code = run(&options, &operands);
            stats::dump();
            ExitCode::from(code)
        }
        Err(message) => {
            eprintln!("{message}");
            eprintln!("Try '{} --help' for more information.", prog());
            ExitCode::from(1)
        }
    }
}

fn run(options: &Options, operands: &[std::ffi::OsString]) -> u8 {
    if operands.is_empty() {
        if options.force {
            return 0;
        }
        eprintln!("{}: missing operand", prog());
        eprintln!("Try '{} --help' for more information.", prog());
        return 1;
    }
    win::install_cancel_handler();

    let mut status = 0u8;
    let mut mapped: Vec<Mapped> = Vec::new();
    for text in operands {
        match paths::map(text) {
            Ok(entry) => mapped.push(entry),
            Err(why) => {
                // GNU rm -f 忽略不存在/无法解析的目标；脚本里 `rm -f /tmp/x.lock` 依赖这一点。
                if options.force {
                    continue;
                }
                eprintln!(
                    "{}: cannot remove {}: {why}",
                    prog(),
                    quote(&text.to_string_lossy())
                );
                status = 1;
            }
        }
    }

    // --preserve-root：默认不递归操作卷根；=all 时也拒绝挂载点目录。
    if options.recursive && options.preserve_root != PreserveRoot::None {
        let check_mounts = options.preserve_root == PreserveRoot::All;
        let mut kept = Vec::new();
        for entry in mapped {
            if is_volume_root(&entry.path) || (check_mounts && is_mount_point(&entry.path)) {
                eprintln!(
                    "{}: it is dangerous to operate recursively on {}",
                    prog(),
                    quote(&entry.display)
                );
                eprintln!(
                    "{}: use --no-preserve-root to override this failsafe",
                    prog()
                );
                status = 1;
            } else {
                kept.push(entry);
            }
        }
        mapped = kept;
    }

    // -I：一次性确认。
    // GNU 按命令行操作数个数判断（包括映射失败/被 preserve-root 拒绝的），不是过滤后的个数。
    if options.interactive == Interactive::Once && (options.recursive || operands.len() > 3) {
        let count = operands.len();
        let plural = if count == 1 { "argument" } else { "arguments" };
        let what = if options.recursive {
            format!("{count} {plural} recursively")
        } else {
            format!("{count} {plural}")
        };
        if !ask(&format!("remove {what}? ")) {
            return status;
        }
    }

    let mut batch = options
        .recycle
        .then(|| recycle::Batch::new(options.verbose, options.threads));
    let mut cancelled = false;
    let exec = Execution::for_options(options, batch.is_some());
    // 每个操作数只分类一次（属性/重开句柄结果缓存），执行阶段只消费 Target。
    let mut states: Vec<State> = (0..mapped.len()).map(|_| State::Pending).collect();
    let mut index = 0;
    while index < mapped.len() {
        if win::cancel_flag().load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        ensure_classified(&mut states[index], &mapped[index], exec.direct_delete);
        if exec.fast_batch
            && let Some(root) = fast_root(&states[index])
        {
            let mut roots = vec![root];
            index += 1;
            while index < mapped.len() {
                if win::cancel_flag().load(Ordering::Relaxed) {
                    break;
                }
                ensure_classified(&mut states[index], &mapped[index], exec.direct_delete);
                match fast_root(&states[index]) {
                    Some(next) => {
                        roots.push(next);
                        index += 1;
                    }
                    None => {
                        // 批次边界的非目录操作数：先释放判型时打开的句柄，轮到它时再打开。
                        if let State::Target(target) = &mut states[index] {
                            target.release_entry();
                        }
                        break;
                    }
                }
            }
            if win::cancel_flag().load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let plan = exec.plan(options, false);
            let report = purge::remove_trees(&roots, &plan);
            let mut failures: Vec<&(PathBuf, io::Error)> = report.failed.iter().collect();
            // 多个根操作数时按操作数顺序（再按路径）输出错误，避免按路径排序打乱根序。
            failures.sort_by(|(a, _), (b, _)| {
                operand_index_for_failed(&mapped, a)
                    .cmp(&operand_index_for_failed(&mapped, b))
                    .then_with(|| a.cmp(b))
            });
            for (failed, error) in failures {
                // 归属于哪个根操作数，就按那个操作数的写法回显；重叠根取匹配最长者。
                let shown = map_for_failed(&mapped, failed).map(|entry| entry.show(failed));
                match shown {
                    Some(path) => {
                        eprintln!(
                            "{}: cannot remove {}: {}",
                            prog(),
                            quote(&path),
                            reason(error)
                        );
                    }
                    None => {
                        eprintln!(
                            "{}: cannot remove {}: {}",
                            prog(),
                            quote(&failed.display().to_string()),
                            reason(error)
                        );
                    }
                }
            }
            if report.cancelled {
                cancelled = true;
                break;
            }
            if !report.failed.is_empty() {
                status = 1;
            }
            continue;
        }
        let consumed =
            try_batch_file_operands(&mut states, index, &mapped, options, &exec, &mut status);
        if consumed > 0 {
            index += consumed;
            continue;
        }
        let current = index;
        let state = std::mem::replace(&mut states[current], State::Done);
        index += 1;
        match state {
            State::Refused => {
                eprintln!(
                    "{}: refusing to remove '.' or '..' directory: skipping {}",
                    prog(),
                    quote(&mapped[current].display)
                );
                status = 1;
            }
            State::Failed(error) => {
                let code = report_classify_failure(&mapped[current], options, &error);
                status |= code;
            }
            State::Target(target) => {
                let code = remove_target(&mapped[current], target, options, &exec, batch.as_mut());
                if code == 130 {
                    cancelled = true;
                    break;
                }
                status |= code;
            }
            State::Pending | State::Done => {}
        }
    }
    if let Some(batch) = &batch {
        batch.finish();
    }
    if cancelled {
        return 130;
    }
    status
}

/// 无询问、无 `-v` 时，顶层文件/链接操作数的并行批次大小与最小触发数。
const TOP_BATCH_WINDOW: usize = 256;
const TOP_BATCH_MIN_OPERANDS: usize = 8;

struct BatchDelete {
    entry: win::Entry,
    native: PathBuf,
    kind: ItemKind,
    attrs: u32,
}

/// 把同批顶层文件/链接操作数并行分类后并行删除：每项仍是单句柄 `Entry::open`+删除
/// （CREATE 次数与逐项路径相同），总墙钟随线程数下降；返回消耗的操作数个数（0 表示
/// 本窗口不满足条件，交回逐项路径以保持目录/错误顺序）。
fn try_batch_file_operands(
    states: &mut [State],
    index: usize,
    mapped: &[Mapped],
    options: &Options,
    exec: &Execution,
    status: &mut u8,
) -> usize {
    if !exec.direct_delete || options.verbose || options.threads <= 1 {
        return 0;
    }
    // 当前操作数必须是可一次性删除的非目录 Target；目录/失败/拒绝留给逐项路径。
    let State::Target(current) = &states[index] else {
        return 0;
    };
    if current.entry.is_none() {
        return 0;
    }
    let width = (mapped.len() - index).min(TOP_BATCH_WINDOW);
    if width < TOP_BATCH_MIN_OPERANDS {
        return 0;
    }
    let threads = options.threads.clamp(1, 32);
    let mut pending: Vec<(usize, ())> = Vec::new();
    for (pos, slot) in states.iter().enumerate().skip(index).take(width) {
        if matches!(slot, State::Pending) {
            pending.push((pos, ()));
        }
    }
    let classified = run_parallel(pending, threads, |pos, ()| {
        if win::cancel_flag().load(Ordering::Relaxed) {
            (pos, State::Done)
        } else {
            (pos, classify(&mapped[pos], exec.direct_delete))
        }
    });
    for (pos, state) in classified {
        states[pos] = state;
    }
    let all_deletable = (index..index + width)
        .all(|pos| matches!(&states[pos], State::Target(target) if target.entry.is_some()));
    if !all_deletable {
        // 混合窗口（含目录/失败/拒绝/已释放句柄）：丢弃前瞻分类，保持逐项语义。
        for slot in &mut states[index + 1..index + width] {
            *slot = State::Pending;
        }
        return 0;
    }
    let mut items = Vec::with_capacity(width);
    for (pos, slot) in states.iter_mut().enumerate().skip(index).take(width) {
        let state = std::mem::replace(slot, State::Done);
        if let State::Target(target) = state {
            items.push((
                pos,
                BatchDelete {
                    entry: target.entry.expect("checked all_deletable"),
                    native: target.native,
                    kind: target.kind,
                    attrs: target.attrs,
                },
            ));
        }
    }
    let results = run_parallel(items, threads, |pos, item| {
        if win::cancel_flag().load(Ordering::Relaxed) {
            return (pos, Ok(()));
        }
        let result = item.entry.delete().or_else(|e| {
            if e.kind() == io::ErrorKind::PermissionDenied
                || matches!(e.raw_os_error(), Some(50 | 87))
            {
                delete_top_without_handle(item.kind, item.attrs, &item.native)
            } else {
                Err(e)
            }
        });
        (pos, result)
    });
    let mut ordered = results;
    ordered.sort_by_key(|(pos, _)| *pos);
    for (pos, result) in ordered {
        match result {
            Ok(()) => {}
            Err(e) if options.force && e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                report(&mapped[pos], mapped[pos].base(), &e);
                *status = 1;
            }
        }
    }
    width
}

/// 把任务均分到多个作用域线程上执行并收回结果（`-j 1` 时直接原地执行）。
fn run_parallel<T: Send, R: Send>(
    items: Vec<(usize, T)>,
    threads: usize,
    work: impl Fn(usize, T) -> (usize, R) + Sync,
) -> Vec<(usize, R)> {
    if threads <= 1 || items.len() <= 1 {
        return items
            .into_iter()
            .map(|(pos, item)| work(pos, item))
            .collect();
    }
    let workers = threads.min(items.len());
    let mut buckets: Vec<Vec<(usize, T)>> = (0..workers).map(|_| Vec::new()).collect();
    for (n, item) in items.into_iter().enumerate() {
        buckets[n % workers].push(item);
    }
    let work = &work;
    std::thread::scope(|scope| {
        let handles: Vec<_> = buckets
            .into_iter()
            .map(|bucket| {
                scope.spawn(move || {
                    bucket
                        .into_iter()
                        .map(|(pos, item)| work(pos, item))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect()
    })
}

/// 把并行引擎的失败路径归属到最具体的操作数下标（重叠根时不会归到更短的父根）。
fn operand_index_for_failed(mapped: &[Mapped], failed: &Path) -> Option<usize> {
    mapped
        .iter()
        .enumerate()
        .filter(|(_, entry)| failed.starts_with(entry.base()))
        .max_by_key(|(_, entry)| entry.base().as_os_str().len())
        .map(|(index, _)| index)
}

/// 失败路径对应的操作数（显示风格来源）。
fn map_for_failed<'a>(mapped: &'a [Mapped], failed: &Path) -> Option<&'a Mapped> {
    operand_index_for_failed(mapped, failed).map(|index| &mapped[index])
}

/// 一次运行里由选项推导出的执行策略：`fast` 批次、单句柄删除与 `Plan` 构造只在这里决定。
struct Execution {
    /// 连续的递归目录操作数合并成一次多根并行遍历。
    fast_batch: bool,
    /// 无询问的顶层条目可一次打开同时完成判型与删除。
    direct_delete: bool,
    /// 递归树可走并行引擎（否则顺序遍历以便逐项询问/输出）。
    tree_parallel: bool,
    /// 并行遇到只读项时交回顺序引擎逐项询问（TTY 且未加 `-f`）。
    handoff_on_readonly: bool,
}

impl Execution {
    fn for_options(options: &Options, has_batch: bool) -> Self {
        Self::from_conditions(options, has_batch, stdin_is_terminal())
    }

    fn from_conditions(options: &Options, has_batch: bool, tty: bool) -> Self {
        Self {
            fast_batch: options.recursive
                && !options.verbose
                && options.interactive != Interactive::Always
                && (options.force || !tty)
                && !has_batch,
            direct_delete: options.interactive == Interactive::Never
                && (options.force || !tty)
                && !has_batch,
            tree_parallel: options.interactive != Interactive::Always,
            handoff_on_readonly: options.interactive != Interactive::Always
                && !options.force
                && tty,
        }
    }

    fn plan(&self, options: &Options, verbose: bool) -> purge::Plan {
        purge::Plan {
            threads: options.threads,
            one_file_system: options.one_file_system,
            quiet: options.quiet,
            nice: options.nice,
            verbose,
            handoff_on_readonly: self.handoff_on_readonly,
        }
    }
}

/// 一个操作数的一次性分类结果：后续删除/回收不再重新探测属性或重复打开。
struct Target {
    path: PathBuf,
    native: PathBuf,
    attrs: u32,
    kind: ItemKind,
    /// 无询问顶层非目录：判型时一并打开、可直接用同一句柄删除。
    entry: Option<win::Entry>,
}

impl Target {
    fn release_entry(&mut self) {
        self.entry = None;
    }
}

enum State {
    Pending,
    Target(Target),
    /// 操作数原文是 `.`/`..`（含 Win32 归一化形式）或相对写法落在 cwd/祖先上。
    Refused,
    Failed(io::Error),
    Done,
}

fn ensure_classified(slot: &mut State, map: &Mapped, direct_delete: bool) {
    if matches!(slot, State::Pending) {
        *slot = classify(map, direct_delete);
    }
}

/// 一个操作数只在这里做入口护栏与判型：返回缓存结果，执行阶段直接消费。
fn classify(map: &Mapped, direct_delete: bool) -> State {
    // GNU rm 按“操作数原文”拒绝 '.' / '..'：绝对化会先把它们规范化掉，
    // 必须在此之前判断；Win32 归一化还会把 `...`、`. `、`C:` 等也解析成 '.' / '..'。
    if refuses_dot(&map.display) {
        return State::Refused;
    }
    let path = map.base().to_path_buf();
    // 纵深防御：相对写法的操作数绝对化后若正好落在当前目录或其祖先上，同样拒绝。
    if is_relative_operand(&map.display) && is_cwd_or_ancestor(&path) {
        return State::Refused;
    }
    // 所有文件系统操作都走 `\\?\`：超过 MAX_PATH、行尾点/空格这类名字才操作得了；
    // 显示与写进 `$I` 的仍然是普通路径。
    let native = win::verbatim_absolute(&path);
    if direct_delete {
        match win::Entry::open(&native, true) {
            Ok(entry) => {
                let attrs = entry.attrs;
                let tag = entry.tag;
                let kind = ItemKind::of(attrs, tag);
                // 目录交给目录引擎重新打开；只有非目录保留 DELETE 句柄直接删。
                let entry = (kind != ItemKind::Dir).then_some(entry);
                return State::Target(Target {
                    path,
                    native,
                    attrs,
                    kind,
                    entry,
                });
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return State::Failed(e),
            // 申请 DELETE 被拒（例如目录没有 DELETE ACL）：退回仅判型的旧路径。
            Err(e) if e.raw_os_error() == Some(5) => {}
            Err(e) => return State::Failed(e),
        }
    }
    match win::attribute_tag(&native) {
        Ok((attrs, tag)) => State::Target(Target {
            path,
            native,
            attrs,
            kind: ItemKind::of(attrs, tag),
            entry: None,
        }),
        Err(e) => State::Failed(e),
    }
}

fn fast_root(state: &State) -> Option<PathBuf> {
    match state {
        State::Target(target) if target.kind == ItemKind::Dir => Some(target.path.clone()),
        _ => None,
    }
}

fn report_classify_failure(map: &Mapped, options: &Options, error: &io::Error) -> u8 {
    if error.kind() == io::ErrorKind::NotFound {
        stats::bump(stats::NOT_FOUND);
        if options.force {
            return 0;
        }
        eprintln!(
            "{}: cannot remove {}: No such file or directory",
            prog(),
            quote(&map.display)
        );
        return 1;
    }
    eprintln!(
        "{}: cannot remove {}: {}",
        prog(),
        quote(&map.display),
        reason(error)
    );
    1
}

fn remove_target(
    map: &Mapped,
    target: Target,
    options: &Options,
    exec: &Execution,
    batch: Option<&mut recycle::Batch>,
) -> u8 {
    let Target {
        path,
        native,
        attrs,
        kind,
        entry,
    } = target;

    if kind != ItemKind::Dir {
        if !allow(map, kind, &path, attrs, options) {
            return 0;
        }
        if let Some(batch) = batch {
            return recycle_one(map, &path, batch, options);
        }
        let result = match entry {
            Some(entry) => entry.delete().or_else(|e| {
                if e.kind() == io::ErrorKind::PermissionDenied
                    || matches!(e.raw_os_error(), Some(50 | 87))
                {
                    delete_top_without_handle(kind, attrs, &native)
                } else {
                    Err(e)
                }
            }),
            None => delete_top_without_handle(kind, attrs, &native),
        };
        return match result {
            Ok(()) => {
                if options.verbose {
                    print_removed(map, kind, &path);
                }
                0
            }
            // 判型后条目已消失（例如同一命令行前面已删除它的目录）：-f 静默。
            Err(e) if options.force && e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => {
                report(map, &path, &e);
                1
            }
        };
    }
    // 目录分支不保留 Entry（其 DELETE 句柄由目录引擎重新打开/接管）。
    drop(entry);

    // 目录
    if !options.recursive && !options.dir {
        eprintln!(
            "{}: cannot remove {}: Is a directory",
            prog(),
            quote(&map.show(&path))
        );
        return 1;
    }
    if !options.recursive {
        // -d：只删空目录。先判空再走清只读属性/删除，避免非空只读目录被
        // remove_writable 清掉 R 属性后才报 Directory not empty。
        if !allow(map, kind, &path, attrs, options) {
            return 0;
        }
        match dir_is_empty(&native) {
            Ok(true) => {}
            Ok(false) => {
                eprintln!(
                    "{}: cannot remove {}: Directory not empty",
                    prog(),
                    quote(&map.show(&path))
                );
                return 1;
            }
            Err(e) => {
                report(map, &path, &e);
                return 1;
            }
        }
        if let Some(batch) = batch {
            return recycle_one(map, &path, batch, options);
        }
        return match purge::delete_dir(&native) {
            Ok(()) => {
                if options.verbose {
                    print_removed(map, kind, &path);
                }
                0
            }
            Err(e) => {
                report(map, &path, &e);
                1
            }
        };
    }

    // 递归
    if let Some(batch) = batch {
        if !allow(map, kind, &path, attrs, options) {
            return 0;
        }
        return recycle_one(map, &path, batch, options);
    }
    remove_dir_tree(map, &native, options, exec)
}

/// 递归删除一棵树：能确定不需要询问时走并行引擎（含并行 `-v`），否则顺序遍历以便逐项询问。
fn remove_dir_tree(map: &Mapped, path: &Path, options: &Options, exec: &Execution) -> u8 {
    if exec.tree_parallel {
        let plan = exec.plan(options, options.verbose);
        let report = purge::remove_tree(path, &plan);
        if options.verbose {
            let mut out = io::BufWriter::new(io::stdout().lock());
            for (done, is_dir) in &report.verbose {
                let kind = if *is_dir {
                    ItemKind::Dir
                } else {
                    ItemKind::File
                };
                write_removed(&mut out, map, kind, done);
            }
            let _ = out.flush();
        }
        if report.cancelled {
            return 130;
        }
        if report.handoff {
            // 并行预删遇到第一个只读项：剩余部分交给顺序引擎逐项询问；
            // 并行阶段的 failed 丢弃（顺序引擎会重新遇到并只报告一次）。
            let mut reporter = Reporter {
                map,
                options,
                failed: false,
                out: io::BufWriter::new(io::stdout().lock()),
            };
            let cancelled = purge::remove_tree_seq(path, options.one_file_system, &mut reporter);
            let _ = reporter.out.flush();
            return if cancelled {
                130
            } else {
                u8::from(reporter.failed)
            };
        }
        for (failed, error) in &report.failed {
            eprintln!(
                "{}: cannot remove {}: {}",
                prog(),
                quote(&map.show(failed)),
                reason(error)
            );
        }
        return u8::from(!report.failed.is_empty());
    }
    let mut reporter = Reporter {
        map,
        options,
        failed: false,
        out: io::BufWriter::new(io::stdout().lock()),
    };
    let cancelled = purge::remove_tree_seq(path, options.one_file_system, &mut reporter);
    let _ = reporter.out.flush();
    if cancelled {
        130
    } else {
        u8::from(reporter.failed)
    }
}

fn recycle_one(map: &Mapped, path: &Path, batch: &mut recycle::Batch, options: &Options) -> u8 {
    match batch.recycle(path) {
        Ok(_) => {
            if options.verbose {
                println!("recycled {}", quote(&map.show(path)));
            }
            0
        }
        Err(why) => {
            if win::cancel_flag().load(Ordering::Relaxed) {
                return 130;
            }
            eprintln!(
                "{}: cannot remove {}: {why}",
                prog(),
                quote(&map.show(path))
            );
            1
        }
    }
}

/// 顺序遍历时的询问 / `-v` / 错误输出。
struct Reporter<'a> {
    map: &'a Mapped,
    options: &'a Options,
    failed: bool,
    /// `-v` 可能输出很多行：攒着批量写，别每行一次系统调用。
    out: io::BufWriter<io::StdoutLock<'static>>,
}

impl Sink for Reporter<'_> {
    fn descend(&mut self, path: &Path) -> bool {
        self.options.interactive != Interactive::Always
            || ask(&format!(
                "descend into directory {}? ",
                quote(&self.map.show(path))
            ))
    }

    fn allow(&mut self, kind: ItemKind, path: &Path, attrs: u32) -> bool {
        let needs_prompt = self.options.interactive == Interactive::Always
            || (!self.options.force
                && kind != ItemKind::Dir
                && attrs & win::ATTR_READONLY != 0
                && stdin_is_terminal());
        if !needs_prompt {
            return true;
        }
        allow(self.map, kind, path, attrs, self.options)
    }

    fn removed(&mut self, kind: ItemKind, path: &Path) {
        if self.options.verbose {
            write_removed(&mut self.out, self.map, kind, path);
        }
    }

    fn failed(&mut self, path: &Path, error: &io::Error) {
        report(self.map, path, error);
        self.failed = true;
    }
}

/// 是否允许删这一项：`-i` 每次都问；未加 `-f` 时只读项只在交互终端下问
/// （与 GNU rm 一致：脚本里 stdin 不是终端，不问）。
fn allow(map: &Mapped, kind: ItemKind, path: &Path, attrs: u32, options: &Options) -> bool {
    let what = match kind {
        ItemKind::File => {
            let empty = fs::symlink_metadata(path).is_ok_and(|meta| meta.len() == 0);
            if empty {
                "regular empty file"
            } else {
                "regular file"
            }
        }
        ItemKind::Link => "symbolic link",
        ItemKind::Dir => "directory",
    };
    // 目录的 R 属性是“自定义文件夹”标志，不代表写保护；只读文件在 -i 下也会说 write-protected。
    let write_protected =
        !options.force && kind != ItemKind::Dir && attrs & win::ATTR_READONLY != 0;
    if options.interactive == Interactive::Always || (write_protected && stdin_is_terminal()) {
        let prefix = if write_protected {
            "write-protected "
        } else {
            ""
        };
        return ask(&format!(
            "remove {prefix}{what} {}? ",
            quote(&map.show(path))
        ));
    }
    true
}

/// stdin 是不是终端。只读文件的询问以此为准，脚本里不会卡在提示上。
fn stdin_is_terminal() -> bool {
    static TTY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TTY.get_or_init(|| {
        // 测试用：管道 stdin 下模拟交互终端（仅集成测试/探针使用）。
        if std::env::var_os("RRM_TEST_TTY").is_some_and(|v| v == "1") {
            return true;
        }
        std::io::stdin().is_terminal()
    })
}

fn write_removed<W: io::Write>(out: &mut W, map: &Mapped, kind: ItemKind, path: &Path) {
    let _ = if kind == ItemKind::Dir {
        writeln!(out, "removed directory {}", quote(&map.show(path)))
    } else {
        writeln!(out, "removed {}", quote(&map.show(path)))
    };
}

fn print_removed(map: &Mapped, kind: ItemKind, path: &Path) {
    write_removed(&mut io::stdout().lock(), map, kind, path);
}

fn report(map: &Mapped, path: &Path, error: &io::Error) {
    eprintln!(
        "{}: cannot remove {}: {}",
        prog(),
        quote(&map.show(path)),
        reason(error)
    );
}

/// 把常见的 Win32 错误说成 rm 用的话；其余保留系统原文（去掉 Rust 追加的 `(os error N)`）。
fn reason(error: &io::Error) -> String {
    if error.raw_os_error() == Some(303) {
        stats::bump(stats::DELETE_PENDING);
    }
    let mapped = match error.raw_os_error() {
        Some(2 | 3 | 303) => Some("No such file or directory"),
        Some(5 | 1920) => Some("Permission denied"),
        Some(19) => Some("Read-only file system"),
        Some(32 | 33) => Some("Device or resource busy"),
        Some(123) => Some("Invalid argument"),
        Some(145) => Some("Directory not empty"),
        Some(206) => Some("File name too long"),
        Some(267) => Some("Not a directory"),
        _ => None,
    };
    match mapped {
        Some(text) => text.to_owned(),
        None => strip_os_error_suffix(error.to_string()),
    }
}

fn strip_os_error_suffix(mut text: String) -> String {
    if text.ends_with(')')
        && let Some(at) = text.rfind(" (os error ")
    {
        text.truncate(at);
    }
    text
}

/// 只在交互时从 stdin 读一行；EOF 视为“不”。
fn ask(question: &str) -> bool {
    eprint!("{}: {question}", prog());
    let _ = io::stderr().flush();
    let mut answer = String::new();
    match io::stdin().read_line(&mut answer) {
        Ok(0) | Err(_) => false,
        Ok(_) => answer.trim_start().starts_with(['y', 'Y']),
    }
}

/// 旧路径删除顶层非目录条目（Entry 不可用或 Ex 删除失败后的安全回退）。
fn delete_top_without_handle(kind: ItemKind, attrs: u32, native: &Path) -> io::Result<()> {
    stats::bump(stats::FALLBACK_PATH);
    if kind == ItemKind::Link {
        // 目录链接 / junction 要用 RemoveDirectory，文件链接用 DeleteFile。
        if attrs & win::ATTR_DIRECTORY != 0 {
            fs::remove_dir(native)
        } else {
            fs::remove_file(native)
        }
    } else {
        purge::delete_file(native)
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 目录是否为空（只读一个条目即返回）。
fn dir_is_empty(native: &Path) -> io::Result<bool> {
    Ok(fs::read_dir(native)?.next().is_none())
}

/// 操作数是否等价于 `.` 或 `..`（按 Win32 归一化规则判断，而不是只看原文）。
///
/// `GetFullPathNameW` 会剥掉每段末尾的 `.` 与空格：`...`、`. `、`.. ` 都会变成当前目录，
/// 盘符相对写法 `C:` / `C:.` 是 C 盘当前目录、`C:..` 是它的父目录。这些都必须拒绝。
fn refuses_dot(original: &str) -> bool {
    // `\\?\` 与正斜杠写法 `//?/` 都会映射到 verbatim 路径（不归一化）：
    // 只拒绝严格以 . / .. 结尾的路径段（`...` 是合法真实名字）。
    if original.starts_with(r"\\?\") || original.starts_with("//?/") {
        let last = original
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("");
        return last == "." || last == "..";
    }
    let trimmed = original.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return false; // 裸 "/" 由 paths::map 报错
    }
    let bytes = trimmed.as_bytes();
    // X:\ 是卷根（交给 preserve-root）；单独的 X: 是盘符相对路径（= 该盘当前目录），拒绝。
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return trimmed.len() == original.len();
    }
    let last = trimmed.rsplit(['\\', '/', ':']).next().unwrap_or("");
    // Win32 会剥掉每段末尾的 '.' 和 ' '：剥完为空 ⇒ 实际就是 '.' 或 '..'。
    last.trim_end_matches(['.', ' ']).is_empty()
}

/// 相对写法（不带根、不带盘符）的操作数。
fn is_relative_operand(text: &str) -> bool {
    let bytes = text.as_bytes();
    if text.starts_with('/') || text.starts_with('\\') {
        return false;
    }
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    true
}

/// `path` 是否就是当前目录或当前目录的祖先（Windows 路径大小写不敏感）。
fn is_cwd_or_ancestor(path: &Path) -> bool {
    let Ok(cwd) = std::env::current_dir() else {
        return false;
    };
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    let path = norm(path);
    let cwd = norm(&cwd);
    if path == cwd {
        return true;
    }
    cwd.len() > path.len()
        && cwd.starts_with(&path)
        && cwd.as_bytes().get(path.len()) == Some(&b'\\')
}

/// `path` 是不是挂载点目录（自身所在卷与父目录不同，如 `C://mnt` 上挂了别的卷）。
fn is_mount_point(path: &Path) -> bool {
    let abs = absolute(path);
    let Some(parent) = abs.parent() else {
        return true;
    };
    match (win::volume_path_name(&abs), win::volume_path_name(parent)) {
        (Some(child), Some(par)) => !child.eq_ignore_ascii_case(&par),
        _ => false,
    }
}

fn is_volume_root(path: &Path) -> bool {
    let abs = absolute(path);
    if abs.parent().is_none() {
        return true;
    }
    // 普通盘符路径只要还有父目录就不可能是卷根；只有设备/verbatim 别名命名空间
    // （\\?\GLOBALROOT、\\?\Volume{} 等）或 UNC 根才需要打开句柄看最终路径。
    if matches!(
        abs.components().next(),
        Some(std::path::Component::Prefix(prefix))
            if matches!(
                prefix.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
            )
    ) {
        return false;
    }
    // 设备路径没有普通父目录语义：卷根的 VOLUME_NAME_NONE 最终路径就是 "\"。
    win::final_path_no_volume(&abs).is_some_and(|final_path| final_path.as_os_str() == "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_and_dotdot_are_recognized_from_the_operand_text() {
        assert!(refuses_dot("."));
        assert!(refuses_dot(".."));
        assert!(refuses_dot("./"));
        assert!(refuses_dot(r"C:\a\."));
        assert!(refuses_dot(r"C:\a\.."));
        assert!(refuses_dot("/c/a/.."));
        assert!(!refuses_dot(r"C:\a"));
        assert!(!refuses_dot(r"C:\"));
        assert!(!refuses_dot("dir/"));
    }

    #[test]
    fn win32_normalized_dot_forms_are_refused() {
        for text in ["...", "....", ". ", ".. ", "C:", "C:.", "C:..", "C:\\a\\. "] {
            assert!(refuses_dot(text), "{text:?} 应被拒绝");
        }
        // 卷根交给 preserve-root；普通名字、带尾点的普通名字放行；verbatim 下 `...` 是真实名字。
        for text in [
            r"C:\",
            "C:/",
            "a",
            "foo.",
            "foo ",
            "C:dir",
            r"C:..\foo",
            r"\\?\C:\a\...",
        ] {
            assert!(!refuses_dot(text), "{text:?} 不应被拒绝");
        }
        assert!(refuses_dot(r"\\?\C:\a\."));
        assert!(refuses_dot(r"\\?\C:\a\.."));
        // 正斜杠 verbatim 写法也被 paths::map 映射到 \\?\，护栏需同等对待。
        assert!(!refuses_dot("//?/C:/a/..."));
        assert!(refuses_dot("//?/C:/a/."));
        assert!(refuses_dot("//?/C:/a/../"));
        assert!(!refuses_dot("/"));
        assert!(!refuses_dot("//"));
    }

    #[test]
    fn volume_roots_are_recognized() {
        assert!(is_volume_root(Path::new(r"C:\")));
        assert!(is_volume_root(Path::new(r"\\?\C:\")));
        assert!(!is_volume_root(Path::new(r"C:\dir")));
    }

    #[test]
    fn a_globalroot_device_volume_is_recognized_as_a_volume_root() {
        let Some(device) = win::volume_device_path(Path::new(r"C:\")) else {
            return;
        };
        let root = PathBuf::from(format!(r"\\?\GLOBALROOT{device}\"));
        assert!(is_volume_root(&root), "{}", root.display());
        let sub = PathBuf::from(format!(r"\\?\GLOBALROOT{device}\Windows"));
        assert!(!is_volume_root(&sub), "{}", sub.display());
    }

    #[test]
    fn mount_point_detection_matches_drive_root_and_not_plain_dirs() {
        assert!(is_mount_point(Path::new(r"C://")));
        let dir = std::env::temp_dir().join(format!("rrm-mount-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let verdict = is_mount_point(&dir);
        let _ = fs::remove_dir(&dir);
        assert!(!verdict, "plain temp dir must not look like a mount point");
    }

    #[test]
    fn quote_escapes_control_characters_and_single_quotes() {
        assert_eq!(quote("a.txt"), "'a.txt'");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("a\nb\x1b"), "$'a\\nb\\x1b'");
        assert_eq!(quote("it's"), "$'it\\'s'");
        assert_eq!(quote("a\\b"), "'a\\b'");
    }

    #[test]
    fn quote_escapes_unicode_format_and_line_separator_characters() {
        assert_eq!(quote("a\u{202E}b"), "$'a\\xe2\\x80\\xaeb'");
        assert_eq!(quote("a\u{2066}b"), "$'a\\xe2\\x81\\xa6b'");
        assert_eq!(quote("a\u{2028}b"), "$'a\\xe2\\x80\\xa8b'");
        assert_eq!(quote("a\u{200B}b"), "$'a\\xe2\\x80\\x8bb'");
        assert_eq!(quote("中文.txt"), "'中文.txt'");
    }

    #[test]
    fn error_text_follows_rm() {
        let not_found = io::Error::from_raw_os_error(2);
        assert_eq!(reason(&not_found), "No such file or directory");
        let denied = io::Error::from_raw_os_error(5);
        assert_eq!(reason(&denied), "Permission denied");
        let not_empty = io::Error::from_raw_os_error(145);
        assert_eq!(reason(&not_empty), "Directory not empty");
        let busy = io::Error::from_raw_os_error(32);
        assert_eq!(reason(&busy), "Device or resource busy");
        let not_dir = io::Error::from_raw_os_error(267);
        assert_eq!(reason(&not_dir), "Not a directory");
        assert_eq!(
            strip_os_error_suffix("something failed (os error 32)".to_owned()),
            "something failed"
        );
    }

    #[test]
    fn execution_policy_centralizes_parallel_and_direct_delete_conditions() {
        let mut options = Options::default();
        let exec = Execution::from_conditions(&options, false, false);
        assert!(!exec.fast_batch);
        assert!(exec.direct_delete);
        assert!(exec.tree_parallel);

        // 递归脚本场景：连续目录批次开启；-v 关闭批次但树内仍并行记录。
        options.recursive = true;
        let exec = Execution::from_conditions(&options, false, false);
        assert!(exec.fast_batch && exec.direct_delete && exec.tree_parallel);
        options.verbose = true;
        let exec = Execution::from_conditions(&options, false, false);
        assert!(!exec.fast_batch && exec.direct_delete && exec.tree_parallel);

        // TTY 且无 -f：批处理/单句柄删除关闭；树先并行，遇只读项再交回顺序引擎。
        options.verbose = false;
        let exec = Execution::from_conditions(&options, false, true);
        assert!(!exec.fast_batch && !exec.direct_delete);
        assert!(exec.tree_parallel && exec.handoff_on_readonly);
        options.force = true;
        let exec = Execution::from_conditions(&options, false, true);
        assert!(exec.fast_batch && exec.direct_delete && exec.tree_parallel);
        assert!(!exec.handoff_on_readonly);

        // -i always 关闭所有跳过询问的路径；--recycle 批处理关闭。
        options.interactive = Interactive::Always;
        let exec = Execution::from_conditions(&options, false, false);
        assert!(!exec.fast_batch && !exec.direct_delete && !exec.tree_parallel);
        options.interactive = Interactive::Never;
        let exec = Execution::from_conditions(&options, true, false);
        assert!(!exec.fast_batch && !exec.direct_delete && exec.tree_parallel);
    }

    #[test]
    fn classification_refuses_dot_and_reports_missing_paths_once() {
        let dot = paths::map(".").unwrap();
        assert!(matches!(classify(&dot, true), State::Refused));

        let missing =
            std::env::temp_dir().join(format!("rrm-missing-classify-{}.txt", std::process::id()));
        let _ = fs::remove_file(&missing);
        let mapped = paths::map(&missing).unwrap();
        match classify(&mapped, true) {
            State::Failed(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
            _ => panic!("missing path should fail classification"),
        }
    }

    #[test]
    fn failed_paths_attribute_to_the_most_specific_operand() {
        let parent = paths::map("C:\\rrm-attr-parent").unwrap();
        let child = paths::map("C:\\rrm-attr-parent\\child").unwrap();
        let mapped = vec![parent, child];
        let failed = Path::new("C:\\rrm-attr-parent\\child\\gone.txt");
        assert_eq!(
            map_for_failed(&mapped, failed).unwrap().base(),
            Path::new("C:\\rrm-attr-parent\\child")
        );
    }
}
