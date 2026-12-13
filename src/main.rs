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

use cli::{Interactive, Options};
use paths::Mapped;
use purge::{ItemKind, Sink};

fn main() -> ExitCode {
    match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli::Parsed::Help) => {
            print!("{}", cli::HELP);
            ExitCode::SUCCESS
        }
        Ok(cli::Parsed::Version) => {
            println!("rrm {} (rm-compatible delete for Windows)", cli::VERSION);
            ExitCode::SUCCESS
        }
        Ok(cli::Parsed::Run(options, operands)) => ExitCode::from(run(&options, &operands)),
        Err(message) => {
            eprintln!("{message}");
            eprintln!("Try 'rrm --help' for more information.");
            ExitCode::from(1)
        }
    }
}

fn run(options: &Options, operands: &[String]) -> u8 {
    if operands.is_empty() {
        if options.force {
            return 0;
        }
        eprintln!("rrm: missing operand");
        eprintln!("Try 'rrm --help' for more information.");
        return 1;
    }
    win::install_cancel_handler();

    let mut status = 0u8;
    let mut mapped: Vec<Mapped> = Vec::new();
    for text in operands {
        match paths::map(text) {
            Ok(entry) => mapped.push(entry),
            Err(why) => {
                eprintln!("rrm: cannot remove '{text}': {why}");
                status = 1;
            }
        }
    }

    // --preserve-root：默认不递归操作卷根。
    if options.recursive && options.preserve_root {
        let mut kept = Vec::new();
        for entry in mapped {
            if is_volume_root(&entry.path) {
                eprintln!(
                    "rrm: it is dangerous to operate recursively on '{}'",
                    entry.original
                );
                eprintln!("rrm: use --no-preserve-root to override this failsafe");
                status = 1;
            } else {
                kept.push(entry);
            }
        }
        mapped = kept;
    }

    // -I：一次性确认。
    if options.interactive == Interactive::Once && (options.recursive || mapped.len() > 3) {
        let count = mapped.len();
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

    let mut batch = options.recycle.then(|| recycle::Batch::new(options.verbose));
    for entry in &mapped {
        status |= remove_operand(entry, options, batch.as_mut());
    }
    if let Some(batch) = &batch {
        batch.finish();
    }
    status
}

fn remove_operand(
    map: &Mapped,
    options: &Options,
    batch: Option<&mut recycle::Batch>,
) -> u8 {
    // GNU rm 按“操作数原文”拒绝 '.' / '..'：绝对化会先把它们规范化掉，
    // 必须在此之前看最后一段（`rm -rf .`、`rm -rf ..`、`rm -rf a/.` 都拒绝）。
    if operand_ends_with_dot(&map.original) {
        eprintln!(
            "rrm: refusing to remove '.' or '..' directory: skipping '{}'",
            map.original
        );
        return 1;
    }
    let path = absolute(&map.path);
    // 所有文件系统操作都走 `\\?\`：超过 MAX_PATH、行尾点/空格这类名字才操作得了；
    // 显示与写进 `$I` 的仍然是普通路径。
    let native = win::verbatim(&path).unwrap_or_else(|_| path.clone());
    let attrs = match win::attributes(&native) {
        Ok(attrs) => attrs,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if options.force {
                return 0;
            }
            eprintln!(
                "rrm: cannot remove '{}': No such file or directory",
                map.show(&path)
            );
            return 1;
        }
        Err(e) => {
            eprintln!("rrm: cannot remove '{}': {}", map.show(&path), reason(&e));
            return 1;
        }
    };
    let kind = ItemKind::of(attrs);

    if kind != ItemKind::Dir {
        if !allow(map, kind, &path, attrs, options) {
            return 0;
        }
        if let Some(batch) = batch {
            return recycle_one(map, &path, batch, options);
        }
        let result = if kind == ItemKind::Link {
            // 目录链接 / junction 要用 RemoveDirectory，文件链接用 DeleteFile。
            if attrs & win::ATTR_DIRECTORY != 0 {
                fs::remove_dir(&native)
            } else {
                fs::remove_file(&native)
            }
        } else {
            purge::delete_file(&native)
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

    // 目录
    if !options.recursive && !options.dir {
        eprintln!(
            "rrm: cannot remove '{}': Is a directory",
            map.show(&path)
        );
        return 1;
    }
    if !options.recursive {
        // -d：只删空目录。
        if !allow(map, kind, &path, attrs, options) {
            return 0;
        }
        if let Some(batch) = batch {
            return recycle_one(map, &path, batch, options);
        }
        return match fs::remove_dir(&native) {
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
    if options.interactive == Interactive::Always
        && !ask(&format!("descend into directory '{}'? ", map.show(&path)))
    {
        return 0;
    }
    remove_dir_tree(map, &native, options)
}

/// 递归删除一棵树：能确定不需要询问时走并行引擎，否则顺序遍历以便逐项询问/输出。
fn remove_dir_tree(map: &Mapped, path: &Path, options: &Options) -> u8 {
    let fast =
        options.force && !options.verbose && options.interactive == Interactive::Never;
    if fast {
        let plan = purge::Plan {
            threads: options.threads,
            one_file_system: options.one_file_system,
            quiet: options.quiet,
        };
        let report = purge::remove_tree(path, &plan);
        for (failed, error) in &report.failed {
            eprintln!(
                "rrm: cannot remove '{}': {}",
                map.show(failed),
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
    };
    let cancelled = purge::remove_tree_seq(path, options.one_file_system, &mut reporter);
    if cancelled {
        130
    } else {
        u8::from(reporter.failed)
    }
}

fn recycle_one(
    map: &Mapped,
    path: &Path,
    batch: &mut recycle::Batch,
    options: &Options,
) -> u8 {
    match batch.recycle(path) {
        Ok(_) => {
            if options.verbose {
                println!("recycled '{}'", map.show(path));
            }
            0
        }
        Err(why) => {
            eprintln!("rrm: cannot remove '{}': {why}", map.show(path));
            1
        }
    }
}

/// 顺序遍历时的询问 / `-v` / 错误输出。
struct Reporter<'a> {
    map: &'a Mapped,
    options: &'a Options,
    failed: bool,
}

impl Sink for Reporter<'_> {
    fn descend(&mut self, path: &Path) -> bool {
        self.options.interactive != Interactive::Always
            || ask(&format!(
                "descend into directory '{}'? ",
                self.map.show(&win::plain(path))
            ))
    }

    fn allow(&mut self, kind: ItemKind, path: &Path, attrs: u32) -> bool {
        allow(self.map, kind, &win::plain(path), attrs, self.options)
    }

    fn removed(&mut self, kind: ItemKind, path: &Path) {
        if self.options.verbose {
            print_removed(self.map, kind, &win::plain(path));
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
        ItemKind::File => "regular file",
        ItemKind::Link => "symbolic link",
        ItemKind::Dir => "directory",
    };
    if options.interactive == Interactive::Always {
        return ask(&format!("remove {what} '{}'? ", map.show(path)));
    }
    if !options.force && attrs & win::ATTR_READONLY != 0 && stdin_is_terminal() {
        return ask(&format!(
            "remove write-protected {what} '{}'? ",
            map.show(path)
        ));
    }
    true
}

/// stdin 是不是终端。只读文件的询问以此为准，脚本里不会卡在提示上。
fn stdin_is_terminal() -> bool {
    static TTY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TTY.get_or_init(|| std::io::stdin().is_terminal())
}

fn print_removed(map: &Mapped, kind: ItemKind, path: &Path) {
    if kind == ItemKind::Dir {
        println!("removed directory '{}'", map.show(path));
    } else {
        println!("removed '{}'", map.show(path));
    }
}

fn report(map: &Mapped, path: &Path, error: &io::Error) {
    eprintln!(
        "rrm: cannot remove '{}': {}",
        map.show(path),
        reason(error)
    );
}

/// 把常见的 Win32 错误说成 rm 用的话，其余保留系统原文（例如“文件正被占用”）。
fn reason(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(2 | 3) => "No such file or directory".to_owned(),
        Some(5) => "Permission denied".to_owned(),
        Some(145) => "Directory not empty".to_owned(),
        Some(206) => "File name too long".to_owned(),
        _ => error.to_string(),
    }
}

/// 只在交互时从 stdin 读一行；EOF 视为“不”。
fn ask(question: &str) -> bool {
    eprint!("rrm: {question}");
    let _ = io::stderr().flush();
    let mut answer = String::new();
    match io::stdin().read_line(&mut answer) {
        Ok(0) | Err(_) => false,
        Ok(_) => {
            let answer = answer.trim();
            answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes")
        }
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `Path::components` 会把 `.` 抹掉，所以这里看操作数原文的最后一段。
fn operand_ends_with_dot(text: &str) -> bool {
    let trimmed = text.trim_end_matches(['\\', '/']);
    let last = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    last == "." || last == ".."
}

fn is_volume_root(path: &Path) -> bool {
    absolute(path).parent().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_and_dotdot_are_recognized_from_the_operand_text() {
        assert!(operand_ends_with_dot("."));
        assert!(operand_ends_with_dot(".."));
        assert!(operand_ends_with_dot("./"));
        assert!(operand_ends_with_dot(r"C:\a\."));
        assert!(operand_ends_with_dot(r"C:\a\.."));
        assert!(operand_ends_with_dot("/c/a/.."));
        assert!(!operand_ends_with_dot(r"C:\a"));
        assert!(!operand_ends_with_dot(r"C:\"));
        assert!(!operand_ends_with_dot("dir/"));
        assert!(!operand_ends_with_dot("..."));
    }

    #[test]
    fn volume_roots_are_recognized() {
        assert!(is_volume_root(Path::new(r"C:\")));
        assert!(is_volume_root(Path::new(r"\\?\C:\")));
        assert!(!is_volume_root(Path::new(r"C:\dir")));
    }

    #[test]
    fn error_text_follows_rm() {
        let not_found = io::Error::from_raw_os_error(2);
        assert_eq!(reason(&not_found), "No such file or directory");
        let denied = io::Error::from_raw_os_error(5);
        assert_eq!(reason(&denied), "Permission denied");
        let not_empty = io::Error::from_raw_os_error(145);
        assert_eq!(reason(&not_empty), "Directory not empty");
    }
}
