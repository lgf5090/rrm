//! 与 git bash 自带的 `rm` 做差分：同一棵树、同一条命令，比退出码、剩余文件和错误类别。
//!
//! 参考的就是 coreutils 的 `tests/rm/*.sh` 关心的事情：什么该删、什么该拒、
//! 什么算错误、询问时怎么答。找不到 Git 的 rm 时整组跳过。

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use common::{Output, Sandbox, junction, run, run_program};

const GIT_RM: &str = r"C:\Program Files\Git\usr\bin\rm.exe";

fn git_rm() -> Option<PathBuf> {
    let path = PathBuf::from(GIT_RM);
    path.exists().then_some(path)
}

struct Scenario {
    name: &'static str,
    setup: fn(&Sandbox),
    options: &'static [&'static str],
    operands: &'static [&'static str],
    input: Option<&'static str>,
}

/// 沙盒里还剩下哪些条目（相对路径，排序后），用来比较两边“删了什么”。
fn tree(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(relative);
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() && !meta.file_type().is_symlink() {
                pending.push(path);
            }
        }
    }
    out
}

/// 错误信息归一成“类别”，用来比较两边对同一件事的判定。
fn category(output: &Output) -> String {
    let stderr = output.stderr.to_ascii_lowercase();
    let known = [
        ("no such file or directory", "missing"),
        ("is a directory", "is-a-directory"),
        ("directory not empty", "not-empty"),
        ("refusing to remove", "refusing-dot"),
        ("permission denied", "denied"),
        ("invalid option", "bad-option"),
        ("unrecognized option", "bad-option"),
        ("missing operand", "missing-operand"),
        ("remove write-protected", "asked-write-protected"),
        ("remove regular empty file", "asked"),
        ("remove regular file", "asked"),
        ("descend into directory", "asked-descend"),
        ("remove 1 argument", "asked-arguments"),
    ];
    let mut found: Vec<&str> = known
        .iter()
        .filter(|(needle, _)| stderr.contains(needle))
        .map(|(_, tag)| *tag)
        .collect();
    found.sort_unstable();
    found.dedup();
    found.join(",")
}

/// 归一化 stdout 再比较：去掉各自沙盒根前缀，分隔符统一成 `/`，行排序。
fn normalized_stdout(text: &str, sandbox_root: &str) -> Vec<String> {
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| line.replace(sandbox_root, "<ROOT>").replace('\\', "/"))
        .collect();
    lines.sort();
    lines
}

fn compare(scenario: &Scenario) {
    let Some(git) = git_rm() else {
        return;
    };
    let ours = Sandbox::new(&format!("diff-{}-ours", scenario.name));
    let theirs = Sandbox::new(&format!("diff-{}-theirs", scenario.name));
    (scenario.setup)(&ours);
    (scenario.setup)(&theirs);

    let args = |sandbox: &Sandbox| -> Vec<String> {
        let mut args: Vec<String> = scenario.options.iter().map(|s| (*s).to_owned()).collect();
        for operand in scenario.operands {
            args.push(sandbox.msys(&sandbox.path(operand)));
        }
        args
    };

    let mine = run(&args(&ours), scenario.input);
    let reference = run_program(&git, &args(&theirs), scenario.input);

    assert_eq!(
        mine.status, reference.status,
        "{}: 退出码不一致\nrrm: {:?}\nrm : {:?}",
        scenario.name, mine, reference
    );
    assert_eq!(
        tree(&ours.root),
        tree(&theirs.root),
        "{}: 剩余文件不一致\nrrm: {:?}\nrm : {:?}",
        scenario.name,
        mine.stderr,
        reference.stderr
    );
    assert_eq!(
        category(&mine),
        category(&reference),
        "{}: 错误类别不一致\nrrm: {}\nrm : {}",
        scenario.name,
        mine.stderr,
        reference.stderr
    );
    assert_eq!(
        normalized_stdout(&mine.stdout, &ours.msys(&ours.root)),
        normalized_stdout(&reference.stdout, &theirs.msys(&theirs.root)),
        "{}: stdout 不一致\nrrm: {:?}\nrm : {:?}",
        scenario.name,
        mine.stdout,
        reference.stdout
    );
}

fn nothing(_: &Sandbox) {}

fn one_file(sb: &Sandbox) {
    sb.file("a.txt", "x");
}

fn one_dir(sb: &Sandbox) {
    sb.file("d/a.txt", "x");
}

fn empty_dir(sb: &Sandbox) {
    sb.dir("d");
}

fn tree_of_files(sb: &Sandbox) {
    sb.file("d/a.txt", "x");
    sb.file("d/sub/b.txt", "y");
    sb.file("d/sub/deep/c.txt", "z");
}

fn read_only_file(sb: &Sandbox) {
    let file = sb.file("ro.txt", "x");
    sb.read_only(&file);
}

fn empty_file(sb: &Sandbox) {
    sb.file("e.txt", "");
}

fn four_files(sb: &Sandbox) {
    for i in 0..4 {
        sb.file(&format!("f{i}.txt"), "x");
    }
}

fn dash_file(sb: &Sandbox) {
    sb.file("-f", "x");
}

fn read_only_dir(sb: &Sandbox) {
    let inner = sb.file("d/sub/a.txt", "x");
    let sub = inner.parent().unwrap().to_path_buf();
    sb.read_only(&sub);
}

fn read_only_empty_dir(sb: &Sandbox) {
    let dir = sb.dir("d");
    sb.read_only(&dir);
}

fn build_tree(sb: &Sandbox) {
    sb.file("build/obj/x.o", "x");
}

fn link_tree(sb: &Sandbox) {
    sb.file("target/keep.txt", "keep");
    sb.file("d/a.txt", "a");
    let link = sb.path("d/linked");
    let _ = junction(&link, &sb.path("target"));
}

#[test]
fn a_plain_file() {
    compare(&Scenario {
        name: "file",
        setup: one_file,
        options: &[],
        operands: &["a.txt"],
        input: None,
    });
}

#[test]
fn a_missing_file() {
    compare(&Scenario {
        name: "missing",
        setup: nothing,
        options: &[],
        operands: &["nope.txt"],
        input: None,
    });
}

#[test]
fn a_missing_file_with_force() {
    compare(&Scenario {
        name: "missing-force",
        setup: nothing,
        options: &["-f"],
        operands: &["nope.txt"],
        input: None,
    });
}

#[test]
fn a_directory_without_recursive() {
    compare(&Scenario {
        name: "dir-no-r",
        setup: one_dir,
        options: &[],
        operands: &["d"],
        input: None,
    });
}

#[test]
fn a_directory_with_recursive() {
    compare(&Scenario {
        name: "dir-r",
        setup: one_dir,
        options: &["-r"],
        operands: &["d"],
        input: None,
    });
}

#[test]
fn a_tree_with_rf() {
    compare(&Scenario {
        name: "tree-rf",
        setup: tree_of_files,
        options: &["-rf"],
        operands: &["d"],
        input: None,
    });
}

#[test]
fn an_empty_directory_with_dir() {
    compare(&Scenario {
        name: "empty-d",
        setup: empty_dir,
        options: &["-d"],
        operands: &["d"],
        input: None,
    });
}

#[test]
fn a_non_empty_directory_with_dir() {
    compare(&Scenario {
        name: "full-d",
        setup: one_dir,
        options: &["-d"],
        operands: &["d"],
        input: None,
    });
}

#[test]
fn a_read_only_file_declined() {
    compare(&Scenario {
        name: "read-only-no",
        setup: read_only_file,
        options: &[],
        operands: &["ro.txt"],
        input: Some("n\n"),
    });
}

#[test]
fn a_read_only_file_accepted() {
    compare(&Scenario {
        name: "read-only-yes",
        setup: read_only_file,
        options: &[],
        operands: &["ro.txt"],
        input: Some("y\n"),
    });
}

#[test]
fn a_read_only_file_with_force() {
    compare(&Scenario {
        name: "read-only-force",
        setup: read_only_file,
        options: &["-f"],
        operands: &["ro.txt"],
        input: None,
    });
}

#[test]
fn interactive_declined() {
    compare(&Scenario {
        name: "i-no",
        setup: one_file,
        options: &["-i"],
        operands: &["a.txt"],
        input: Some("n\n"),
    });
}

#[test]
fn interactive_accepted() {
    compare(&Scenario {
        name: "i-yes",
        setup: one_file,
        options: &["-i"],
        operands: &["a.txt"],
        input: Some("y\n"),
    });
}

#[test]
fn interactive_once_declined() {
    compare(&Scenario {
        name: "I-no",
        setup: four_files,
        options: &["-I"],
        operands: &["f0.txt", "f1.txt", "f2.txt", "f3.txt"],
        input: Some("n\n"),
    });
}

#[test]
fn an_empty_file_with_interactive() {
    compare(&Scenario {
        name: "empty-i",
        setup: empty_file,
        options: &["-i"],
        operands: &["e.txt"],
        input: Some("n\n"),
    });
}

#[test]
fn double_dash_before_a_dash_file() {
    compare(&Scenario {
        name: "dash",
        setup: dash_file,
        options: &["--"],
        operands: &["-f"],
        input: None,
    });
}

#[test]
fn a_dot_is_refused() {
    compare(&Scenario {
        name: "dot",
        setup: one_file,
        options: &["-rf"],
        operands: &["."],
        input: None,
    });
}

#[test]
fn a_read_only_directory_with_recursive() {
    compare(&Scenario {
        name: "read-only-dir-r",
        setup: read_only_dir,
        options: &["-r"],
        operands: &["d"],
        input: None,
    });
}

#[test]
fn a_read_only_empty_directory_with_dir() {
    compare(&Scenario {
        name: "read-only-dir-d",
        setup: read_only_empty_dir,
        options: &["-d"],
        operands: &["d"],
        input: None,
    });
}

#[test]
fn verbose_relative_tree_has_the_same_stdout() {
    compare(&Scenario {
        name: "verbose-tree",
        setup: build_tree,
        options: &["-rv"],
        operands: &["build/"],
        input: None,
    });
}

#[test]
fn interactive_once_three_files_does_not_ask() {
    compare(&Scenario {
        name: "I-three",
        setup: four_files,
        options: &["-I"],
        operands: &["f0.txt", "f1.txt", "f2.txt"],
        input: Some("n\n"),
    });
}

#[test]
fn interactive_once_recursive_asks() {
    compare(&Scenario {
        name: "I-recursive",
        setup: one_dir,
        options: &["-I", "-r"],
        operands: &["d"],
        input: Some("n\n"),
    });
}

#[test]
fn a_link_inside_a_tree_is_not_followed() {
    compare(&Scenario {
        name: "links",
        setup: link_tree,
        options: &["-rf"],
        operands: &["d"],
        input: None,
    });
}
