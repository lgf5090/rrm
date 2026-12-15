//! rrm：与 GNU rm（git bash 的 `rm`）行为对齐的 Windows 删除工具，
//! 删除引擎与“快速回收站”移植自 Arke（AGPL-3.0-only）。

mod cli;
mod paths;
mod purge;
mod recycle;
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
        Ok(cli::Parsed::Run(options, operands)) => ExitCode::from(run(&options, &operands)),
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
        .then(|| recycle::Batch::new(options.verbose));
    let mut cancelled = false;
    // 脚本里的 `-r/-rf` 且无 `-v`：连续的递归目录操作数合并成一次多根遍历，共用线程池。
    let fast = options.recursive
        && !options.verbose
        && options.interactive != Interactive::Always
        && (options.force || !stdin_is_terminal())
        && batch.is_none();
    let mut index = 0;
    while index < mapped.len() {
        if win::cancel_flag().load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        if fast && let Some(root) = fast_dir_root(&mapped[index], options) {
            let mut roots = vec![root];
            index += 1;
            while index < mapped.len() {
                if win::cancel_flag().load(Ordering::Relaxed) {
                    break;
                }
                match fast_dir_root(&mapped[index], options) {
                    Some(next) => {
                        roots.push(next);
                        index += 1;
                    }
                    None => break,
                }
            }
            if win::cancel_flag().load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let plan = purge::Plan {
                threads: options.threads,
                one_file_system: options.one_file_system,
                quiet: options.quiet,
                nice: options.nice,
                verbose: false,
            };
            let report = purge::remove_trees(&roots, &plan);
            for (failed, error) in &report.failed {
                // 归属于哪个根操作数，就按那个操作数的写法回显。
                let shown = mapped
                    .iter()
                    .find(|entry| failed.starts_with(entry.base()))
                    .map(|entry| entry.show(failed));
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
        let code = remove_operand(&mapped[index], options, batch.as_mut());
        index += 1;
        if code == 130 {
            cancelled = true;
            break;
        }
        status |= code;
    }
    if let Some(batch) = &batch {
        batch.finish();
    }
    if cancelled {
        return 130;
    }
    status
}

/// 这个操作数能否走多根并行引擎：真实目录、且入口护栏不会拒绝（拒绝/报错交给逐项路径）。
fn fast_dir_root(map: &Mapped, options: &Options) -> Option<PathBuf> {
    if refuses_dot(&map.display) {
        return None;
    }
    let path = map.base().to_path_buf();
    if is_relative_operand(&map.display) && is_cwd_or_ancestor(&path) {
        return None;
    }
    if options.preserve_root != PreserveRoot::None
        && (is_volume_root(&path)
            || (options.preserve_root == PreserveRoot::All && is_mount_point(&path)))
    {
        return None;
    }
    let native = win::verbatim_absolute(&path);
    let (attrs, tag) = win::attribute_tag(&native).ok()?;
    if ItemKind::of(attrs, tag) != ItemKind::Dir {
        return None;
    }
    Some(path)
}

fn remove_operand(map: &Mapped, options: &Options, batch: Option<&mut recycle::Batch>) -> u8 {
    // GNU rm 按“操作数原文”拒绝 '.' / '..'：绝对化会先把它们规范化掉，
    // 必须在此之前判断；Win32 归一化还会把 `...`、`. `、`C:` 等也解析成 '.' / '..'。
    if refuses_dot(&map.display) {
        eprintln!(
            "{}: refusing to remove '.' or '..' directory: skipping {}",
            prog(),
            quote(&map.display)
        );
        return 1;
    }
    let path = map.base().to_path_buf();
    // 纵深防御：相对写法的操作数绝对化后若正好落在当前目录或其祖先上，同样拒绝。
    if is_relative_operand(&map.display) && is_cwd_or_ancestor(&path) {
        eprintln!(
            "{}: refusing to remove '.' or '..' directory: skipping {}",
            prog(),
            quote(&map.display)
        );
        return 1;
    }
    // 所有文件系统操作都走 `\\?\`：超过 MAX_PATH、行尾点/空格这类名字才操作得了；
    // 显示与写进 `$I` 的仍然是普通路径。
    let native = win::verbatim_absolute(&path);
    let no_prompt = options.interactive == Interactive::Never
        && (options.force || !stdin_is_terminal())
        && batch.is_none();
    // 无询问的顶层文件/链接：一次打开同时完成判型与删除（只读由 Ex 忽略）。
    // 申请 DELETE 被拒（例如目录没有 DELETE ACL）时退回仅判型的旧路径，语义不变。
    let entry = if no_prompt {
        match win::Entry::open(&native, true) {
            Ok(entry) => Some(entry),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if options.force {
                    return 0;
                }
                eprintln!(
                    "{}: cannot remove {}: No such file or directory",
                    prog(),
                    quote(&map.show(&path))
                );
                return 1;
            }
            Err(e) if e.raw_os_error() == Some(5) => None,
            Err(e) => {
                eprintln!(
                    "{}: cannot remove {}: {}",
                    prog(),
                    quote(&map.show(&path)),
                    reason(&e)
                );
                return 1;
            }
        }
    } else {
        None
    };
    let (attrs, tag) = match entry.as_ref() {
        Some(entry) => (entry.attrs, entry.tag),
        None => match win::attribute_tag(&native) {
            Ok(pair) => pair,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if options.force {
                    return 0;
                }
                eprintln!(
                    "{}: cannot remove {}: No such file or directory",
                    prog(),
                    quote(&map.show(&path))
                );
                return 1;
            }
            Err(e) => {
                eprintln!(
                    "{}: cannot remove {}: {}",
                    prog(),
                    quote(&map.show(&path)),
                    reason(&e)
                );
                return 1;
            }
        },
    };
    let kind = ItemKind::of(attrs, tag);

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
    remove_dir_tree(map, &native, options)
}

/// 递归删除一棵树：能确定不需要询问时走并行引擎（含并行 `-v`），否则顺序遍历以便逐项询问。
fn remove_dir_tree(map: &Mapped, path: &Path, options: &Options) -> u8 {
    // 脚本（stdin 不是终端）里即使没加 -f，只读项也不会触发询问；没有 -i 就能走并行引擎。
    let needs_prompt =
        options.interactive == Interactive::Always || (!options.force && stdin_is_terminal());
    let fast = !needs_prompt;
    if fast {
        let plan = purge::Plan {
            threads: options.threads,
            one_file_system: options.one_file_system,
            quiet: options.quiet,
            nice: options.nice,
            verbose: options.verbose,
        };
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
        for (failed, error) in &report.failed {
            eprintln!(
                "{}: cannot remove {}: {}",
                prog(),
                quote(&map.show(failed)),
                reason(error)
            );
        }
        if report.cancelled {
            return 130;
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
                quote(&self.map.show(&win::plain(path)))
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
        allow(self.map, kind, &win::plain(path), attrs, self.options)
    }

    fn removed(&mut self, kind: ItemKind, path: &Path) {
        if self.options.verbose {
            write_removed(&mut self.out, self.map, kind, &win::plain(path));
        }
    }

    fn failed(&mut self, path: &Path, error: &io::Error) {
        report(self.map, &win::plain(path), error);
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
    *TTY.get_or_init(|| std::io::stdin().is_terminal())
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
}
