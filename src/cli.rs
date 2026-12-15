//! 命令行：与 GNU rm（git bash 里的 `rm`）同名的选项与语义，外加 rrm 自己的扩展。

use std::ffi::OsString;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const HELP: &str = "\
用法: rrm [选项]... 文件...
删除（unlink）指定的文件。

  -f, --force           忽略不存在的文件与参数，从不询问
  -i                    每次删除之前都询问
  -I                    删除超过三个文件、或递归删除之前询问一次
      --interactive[=WHEN]
                        按 WHEN 决定何时询问：never、once（等于 -I）、
                        always（等于 -i）；不带 WHEN 时等于 always
      --one-file-system 递归时跳过挂载到其他卷的目录挂载点（同卷链接只删链接本身）
      --no-preserve-root
                        不特殊对待卷根
      --preserve-root[=all]
                        不删除卷根（默认）；=all 时也拒绝挂载点目录
  -d, --dir             删除空目录
  -r, -R, --recursive   递归删除目录及其内容
  -v, --verbose         说明正在做什么
  -h, --help            显示本帮助并退出
      --version         显示版本信息并退出

rrm 扩展:
      --recycle         不永久删除，改为移入回收站（目录需配合 -r）
                        （改名 + 一条 $I 记录，不逐个打开文件；目录会先只读枚举大小）
  -j, --threads=N       递归删除的线程上限（1–32，默认 8，自适应会在此基础上降低）
  -q, --quiet           不显示进度行（默认只在终端显示）
      --nice            让出 CPU/IO 优先级（后台模式）；默认不启用

路径写法（三种都支持）:
  Windows   C:\\dir\\x   C:/dir/x   \\\\server\\share\\x   \\\\?\\C:\\x
  Git Bash  /c/dir/x   /cygdrive/c/dir/x
  WSL       /mnt/c/dir/x   \\\\wsl.localhost\\<发行版>\\home\\u\\x
            /home/u/x      （仅当该路径在默认 WSL 发行版里存在时）

退出状态:
  0  全部删除成功
  1  有文件无法删除、参数不合法，或删除了 '.' / '..'
  130  被 Ctrl+C 中断（已删的保留，后续不再处理）

注意: 与 rm 一样，'~' 由 shell 展开，rrm 不做展开；'--' 之后的参数一律当作路径。
";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Interactive {
    Never,
    Once,
    Always,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreserveRoot {
    /// `--no-preserve-root`
    None,
    /// 默认：只拒绝卷根
    Root,
    /// `--preserve-root=all`：额外拒绝挂载点目录
    All,
}

pub struct Options {
    pub force: bool,
    pub recursive: bool,
    pub dir: bool,
    pub verbose: bool,
    pub one_file_system: bool,
    pub preserve_root: PreserveRoot,
    pub interactive: Interactive,
    pub recycle: bool,
    pub threads: usize,
    pub quiet: bool,
    pub nice: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            force: false,
            recursive: false,
            dir: false,
            verbose: false,
            one_file_system: false,
            preserve_root: PreserveRoot::Root,
            interactive: Interactive::Never,
            recycle: false,
            threads: default_threads(),
            quiet: false,
            nice: false,
        }
    }
}

/// 默认并发上限：8（或更少的核）。删除的代价大半在文件系统与实时杀软里，
/// 线程再多只是排队；自适应会按吞吐与 CPU 成本继续往下收。
fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().min(8))
}

pub enum Parsed {
    Run(Options, Vec<OsString>),
    Help,
    Version,
}

/// 解析参数；`Err` 里是完整的错误行（调用方补一句 “Try '<prog> --help'”）。
pub fn parse<I: IntoIterator<Item = OsString>>(prog: &str, args: I) -> Result<Parsed, String> {
    let mut options = Options::default();
    let mut operands: Vec<OsString> = Vec::new();
    let mut only_operands = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy().into_owned();
        if only_operands {
            operands.push(arg);
            continue;
        }
        if text == "--" {
            only_operands = true;
            continue;
        }
        if let Some(long) = text.strip_prefix("--") {
            let (raw_name, value) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            let name = resolve_long(prog, raw_name)?;
            let no_value = |name: &str| -> Result<(), String> {
                if value.is_some() {
                    Err(format!(
                        "{prog}: option '--{name}' doesn't allow an argument"
                    ))
                } else {
                    Ok(())
                }
            };
            match name {
                "help" => {
                    no_value(name)?;
                    return Ok(Parsed::Help);
                }
                "version" => {
                    no_value(name)?;
                    return Ok(Parsed::Version);
                }
                "force" => {
                    no_value(name)?;
                    options.force = true;
                    options.interactive = Interactive::Never;
                }
                "recursive" => {
                    no_value(name)?;
                    options.recursive = true;
                }
                "dir" => {
                    no_value(name)?;
                    options.dir = true;
                }
                "verbose" => {
                    no_value(name)?;
                    options.verbose = true;
                }
                "one-file-system" => {
                    no_value(name)?;
                    options.one_file_system = true;
                }
                "no-preserve-root" => {
                    no_value(name)?;
                    options.preserve_root = PreserveRoot::None;
                }
                "preserve-root" => {
                    options.preserve_root = match value {
                        None => PreserveRoot::Root,
                        Some("all") => PreserveRoot::All,
                        Some(other) => {
                            return Err(format!(
                                "{prog}: unrecognized '--preserve-root' argument: '{other}'\nValid arguments are:\n  - 'all'"
                            ));
                        }
                    };
                }
                "recycle" => {
                    no_value(name)?;
                    options.recycle = true;
                }
                "quiet" => {
                    no_value(name)?;
                    options.quiet = true;
                }
                "nice" => {
                    no_value(name)?;
                    options.nice = true;
                }
                "interactive" => {
                    options.interactive = match value {
                        None => Interactive::Always,
                        Some(value) => parse_interactive(prog, value)?,
                    };
                }
                "threads" => {
                    let value = match value {
                        Some(value) => value.to_owned(),
                        None => next_value(prog, &mut args, "--threads")?,
                    };
                    options.threads = parse_threads(prog, &value)?;
                }
                _ => unreachable!("resolve_long returns a known long option"),
            }
            continue;
        }
        if text.starts_with('-') && text.len() > 1 {
            let mut chars = text.chars().skip(1);
            while let Some(c) = chars.next() {
                match c {
                    'f' => {
                        options.force = true;
                        options.interactive = Interactive::Never;
                    }
                    'r' | 'R' => options.recursive = true,
                    'd' => options.dir = true,
                    'v' => options.verbose = true,
                    'q' => options.quiet = true,
                    'i' => options.interactive = Interactive::Always,
                    'I' => options.interactive = Interactive::Once,
                    'h' => return Ok(Parsed::Help),
                    'j' => {
                        let rest: String = chars.collect();
                        let value = if rest.is_empty() {
                            next_value(prog, &mut args, "-j")?
                        } else {
                            rest
                        };
                        options.threads = parse_threads(prog, &value)?;
                        break;
                    }
                    other => return Err(format!("{prog}: invalid option -- '{other}'")),
                }
            }
            continue;
        }
        operands.push(arg);
    }
    Ok(Parsed::Run(options, operands))
}

/// 长选项名表（含 rrm 扩展）。支持 GNU 风格无歧义前缀缩写；`--rec` 作为
/// `--recursive` 的兼容别名（否则会与扩展 `--recycle` 冲突，`--re` 仍报歧义）。
const LONG_OPTIONS: &[&str] = &[
    "help",
    "version",
    "force",
    "recursive",
    "dir",
    "verbose",
    "one-file-system",
    "no-preserve-root",
    "preserve-root",
    "recycle",
    "quiet",
    "interactive",
    "threads",
    "nice",
];

fn resolve_long(prog: &str, name: &str) -> Result<&'static str, String> {
    if name == "rec" {
        return Ok("recursive");
    }
    if let Some(exact) = LONG_OPTIONS.iter().find(|option| **option == name) {
        return Ok(exact);
    }
    let mut matches = LONG_OPTIONS
        .iter()
        .copied()
        .filter(|option| option.starts_with(name));
    let first = matches.next();
    let second = matches.next();
    match (first, second) {
        (Some(one), None) => Ok(one),
        (Some(_), Some(_)) => Err(format!("{prog}: option '--{name}' is ambiguous")),
        (None, _) => Err(format!("{prog}: unrecognized option '--{name}'")),
    }
}

fn next_value<I: Iterator<Item = OsString>>(
    prog: &str,
    args: &mut I,
    option: &str,
) -> Result<String, String> {
    args.next()
        .map(|value| value.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{prog}: option '{option}' requires an argument"))
}

/// `--interactive=WHEN` 的 GNU 兼容取值与无歧义前缀。
fn parse_interactive(prog: &str, value: &str) -> Result<Interactive, String> {
    const TABLE: &[(&str, Interactive)] = &[
        ("never", Interactive::Never),
        ("no", Interactive::Never),
        ("none", Interactive::Never),
        ("once", Interactive::Once),
        ("always", Interactive::Always),
        ("yes", Interactive::Always),
    ];
    if let Some((_, interactive)) = TABLE.iter().find(|(name, _)| *name == value) {
        return Ok(*interactive);
    }
    let mut matches = TABLE
        .iter()
        .filter(|(name, _)| name.starts_with(value))
        .map(|(_, interactive)| *interactive);
    match (matches.next(), matches.next()) {
        (Some(one), None) => Ok(one),
        (Some(_), Some(_)) => Err(format!(
            "{prog}: ambiguous argument '{value}' for '--interactive'\nValid arguments are: never, no, none, once, always, yes"
        )),
        (None, _) => Err(format!(
            "{prog}: invalid argument '{value}' for '--interactive'\nValid arguments are: never, no, none, once, always, yes"
        )),
    }
}

fn parse_threads(prog: &str, value: &str) -> Result<usize, String> {
    match value.parse::<usize>() {
        Ok(n) if (1..=32).contains(&n) => Ok(n),
        _ => Err(format!("{prog}: invalid thread count '{value}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Parsed, String> {
        parse("rrm", args.iter().map(|a| OsString::from(*a)))
    }

    fn options(args: &[&str]) -> Options {
        match parse_args(args).unwrap() {
            Parsed::Run(options, _) => options,
            _ => panic!("expected a run"),
        }
    }

    #[test]
    fn short_options_bundle_like_rm() {
        let bundled = options(&["-rf", "x"]);
        assert!(bundled.recursive && bundled.force);
        let verbose = options(&["-rv", "x"]);
        assert!(verbose.recursive && verbose.verbose);
        let dir = options(&["-dr", "x"]);
        assert!(dir.dir && dir.recursive);
    }

    #[test]
    fn the_last_of_f_and_i_wins_for_prompting() {
        assert_eq!(options(&["-if", "x"]).interactive, Interactive::Never);
        assert_eq!(options(&["-fi", "x"]).interactive, Interactive::Always);
        assert!(options(&["-fi", "x"]).force);
    }

    #[test]
    fn interactive_forms() {
        assert_eq!(
            options(&["--interactive", "x"]).interactive,
            Interactive::Always
        );
        assert_eq!(
            options(&["--interactive=never", "x"]).interactive,
            Interactive::Never
        );
        assert_eq!(
            options(&["--interactive=once", "x"]).interactive,
            Interactive::Once
        );
        assert_eq!(options(&["-I", "x"]).interactive, Interactive::Once);
        assert!(parse_args(&["--interactive=sometimes"]).is_err());
    }

    #[test]
    fn interactive_accepts_gnu_aliases_and_unambiguous_prefixes() {
        for (value, expected) in [
            ("yes", Interactive::Always),
            ("ye", Interactive::Always),
            ("no", Interactive::Never),
            ("none", Interactive::Never),
            ("ne", Interactive::Never),
            ("onc", Interactive::Once),
        ] {
            let arg = format!("--interactive={value}");
            assert_eq!(
                options(&[arg.as_str(), "x"]).interactive,
                expected,
                "{value}"
            );
        }
        let err = parse_args(&["--interactive=n", "x"]).err().unwrap();
        assert!(err.contains("ambiguous"), "{err}");
        let err = parse_args(&["--interactive=bogus", "x"]).err().unwrap();
        assert!(err.contains("Valid arguments are"), "{err}");
    }

    #[test]
    fn double_dash_ends_options() {
        match parse_args(&["-r", "--", "-f", "--help"]).unwrap() {
            Parsed::Run(options, operands) => {
                assert!(options.recursive && !options.force);
                let operands: Vec<String> = operands
                    .iter()
                    .map(|s| s.to_string_lossy().into_owned())
                    .collect();
                assert_eq!(operands, ["-f", "--help"]);
            }
            _ => panic!("expected a run"),
        }
    }

    #[test]
    fn unknown_options_are_errors() {
        assert_eq!(
            parse_args(&["-z"]).err().unwrap(),
            "rrm: invalid option -- 'z'"
        );
        assert_eq!(
            parse_args(&["--nope"]).err().unwrap(),
            "rrm: unrecognized option '--nope'"
        );
    }

    #[test]
    fn help_and_version_win_over_the_rest() {
        assert!(matches!(
            parse_args(&["-rf", "--help", "x"]).unwrap(),
            Parsed::Help
        ));
        assert!(matches!(
            parse_args(&["--version"]).unwrap(),
            Parsed::Version
        ));
        assert!(matches!(parse_args(&["-h"]).unwrap(), Parsed::Help));
    }

    #[test]
    fn threads_take_a_value_either_way() {
        assert_eq!(options(&["-j", "6", "x"]).threads, 6);
        assert_eq!(options(&["-j6", "x"]).threads, 6);
        assert_eq!(options(&["--threads=6", "x"]).threads, 6);
        assert!(parse_args(&["-j", "0", "x"]).is_err());
        assert!(parse_args(&["-j", "33", "x"]).is_err());
        assert!(parse_args(&["--threads=64", "x"]).is_err());
        assert!(parse_args(&["-j"]).is_err());
    }

    #[test]
    fn nice_is_off_by_default_and_can_be_enabled() {
        assert!(!options(&["x"]).nice);
        assert!(options(&["--nice", "x"]).nice);
    }

    #[test]
    fn preserve_root_is_the_default() {
        assert_eq!(options(&["-r", "x"]).preserve_root, PreserveRoot::Root);
        assert_eq!(
            options(&["-r", "--no-preserve-root", "x"]).preserve_root,
            PreserveRoot::None
        );
        assert_eq!(
            options(&["-r", "--preserve-root=all", "x"]).preserve_root,
            PreserveRoot::All
        );
        assert!(parse_args(&["--preserve-root=bogus", "x"]).is_err());
    }

    #[test]
    fn long_options_reject_arguments_they_do_not_take() {
        for args in [
            &["--force=yes"][..],
            &["--recursive=1"],
            &["--dir=x"],
            &["--verbose=1"],
            &["--one-file-system=x"],
            &["--no-preserve-root=x"],
            &["--recycle=x"],
            &["--quiet=1"],
            &["--nice=1"],
            &["--help=x"],
        ] {
            let err = parse_args(args).err().expect("must reject value");
            assert!(err.contains("doesn't allow an argument"), "{args:?}: {err}");
        }
    }

    #[test]
    fn long_options_accept_unambiguous_prefixes() {
        assert!(options(&["--rec", "x"]).recursive);
        assert!(options(&["--recu", "x"]).recursive);
        assert!(options(&["--for", "x"]).force);
        assert!(options(&["--qu", "x"]).quiet);
        assert!(options(&["--inter=once", "x"]).interactive == Interactive::Once);
        assert!(
            parse_args(&["--re", "x"])
                .err()
                .unwrap()
                .contains("ambiguous")
        );
        assert!(
            parse_args(&["--zz", "x"])
                .err()
                .unwrap()
                .contains("unrecognized")
        );
    }
}
