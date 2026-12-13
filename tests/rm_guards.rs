//! 安全护栏，对应 coreutils `tests/rm/rm4.sh`（拒绝 `.` / `..`）、`rm9.sh`（--preserve-root）。

mod common;

use common::{Sandbox, run, run_in};

#[test]
fn a_single_dot_is_refused_and_nothing_is_deleted() {
    let sb = Sandbox::new("dot");
    sb.file("keep.txt", "keep");
    let out = run_in(Some(&sb.root), &["-rf", "."], None);
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has("refusing to remove '.' or '..' directory"),
        "{}",
        out.stderr
    );
    assert!(sb.exists("keep.txt"));
}

#[test]
fn a_dot_with_trailing_separator_is_refused_too() {
    let sb = Sandbox::new("dot-slash");
    sb.file("keep.txt", "keep");
    let out = run_in(Some(&sb.root), &["-rf", "./"], None);
    assert_eq!(out.status, 1);
    assert!(out.stderr_has("refusing to remove"), "{}", out.stderr);
    assert!(sb.exists("keep.txt"));
}

#[test]
fn dotdot_is_refused_and_the_parent_survives() {
    let sb = Sandbox::new("dotdot");
    let inner = sb.dir("inner");
    sb.file("inner/keep.txt", "keep");
    sb.file("parent-keep.txt", "keep");

    for operand in ["..", "../"] {
        let out = run_in(Some(&inner), &["-rf", operand], None);
        assert_eq!(out.status, 1, "{operand}: {}", out.stderr);
        assert!(
            out.stderr_has("refusing to remove '.' or '..' directory"),
            "{operand}: {}",
            out.stderr
        );
        assert!(sb.exists("inner/keep.txt"), "{operand}");
        assert!(sb.exists("parent-keep.txt"), "{operand}");
    }
}

#[test]
fn a_trailing_dot_component_is_refused() {
    let sb = Sandbox::new("trailing-dot");
    sb.file("d/keep.txt", "keep");
    let out = run(&["-rf", sb.path("d/.").to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 1);
    assert!(out.stderr_has("refusing to remove"), "{}", out.stderr);
    assert!(sb.exists("d/keep.txt"));
}

#[test]
fn double_dash_allows_a_file_called_dash_f() {
    let sb = Sandbox::new("dash-file");
    let file = sb.file("-f", "x");
    let out = run(&["--", file.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());
}

/// 真正对卷根跑一次是要靠护栏活命的，默认跳过；需要时用 `RRM_TEST_ROOT=1` 打开。
#[test]
fn preserve_root_refuses_a_volume_root() {
    if std::env::var_os("RRM_TEST_ROOT").is_none() {
        return;
    }
    let temp = std::env::temp_dir();
    let root = match temp.components().next() {
        Some(std::path::Component::Prefix(prefix)) => {
            std::path::PathBuf::from(format!("{}\\", prefix.as_os_str().to_string_lossy()))
        }
        _ => return,
    };
    let out = run(
        &["-r", "--preserve-root", root.to_string_lossy().as_ref()],
        Some("y\n"),
    );
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has("it is dangerous to operate recursively"),
        "{}",
        out.stderr
    );
    assert!(root.exists());
}

#[test]
fn no_operands_and_force_is_silent() {
    let out = run::<&str>(&["-f"], None);
    assert_eq!(out.status, 0);
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
}
