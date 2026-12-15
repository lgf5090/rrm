//! 链接、junction 与 `--one-file-system`，对应 coreutils `tests/rm/cycle.sh`、
//! `one-file-system.sh` 里最要紧的那部分：永远不跟随链接。

mod common;

use common::{Sandbox, is_empty_dir, junction, run};

#[test]
fn a_junction_to_a_directory_is_removed_without_recursive() {
    let sb = Sandbox::new("junction-plain");
    let target = sb.dir("target");
    sb.file("target/keep.txt", "keep");
    let link = sb.path("link");
    junction(&link, &target).unwrap();

    let out = run(&[link.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!link.exists(), "链接本身应该没了");
    assert!(sb.exists("target/keep.txt"), "目标必须完好");
}

#[test]
fn recursive_removes_the_link_but_not_what_it_points_at() {
    let sb = Sandbox::new("junction-tree");
    sb.file("target/keep.txt", "keep");
    sb.file("d/a.txt", "a");
    let target = sb.path("target");
    let link = sb.path("d/linked");
    junction(&link, &target).unwrap();

    let out = run(&["-rf", sb.path("d").to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
    assert!(sb.exists("target/keep.txt"), "目标必须完好");
}

#[test]
fn trailing_separator_on_a_junction_removes_only_the_link() {
    // 与 GNU rm 的差异：GNU 的尾斜杠会跟随 junction 清空目标；rrm 始终只删链接。
    for (tag, sep) in [("backslash", '\\'), ("slash", '/')] {
        let sb = Sandbox::new(&format!("junction-trailing-{tag}"));
        sb.file("target/keep.txt", "keep");
        let target = sb.path("target");
        let link = sb.path("link");
        junction(&link, &target).unwrap();
        let arg = format!("{}{sep}", link.display());

        let out = run(&["-rf", arg.as_str()], None);
        assert_eq!(out.status, 0, "{tag}: {}", out.stderr);
        assert!(sb.exists("target/keep.txt"), "{tag}: 链接目标必须完好");
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "{tag}: junction 本身应被删除"
        );
    }
}

#[test]
fn a_dangling_junction_is_removed_as_a_link() {
    let sb = Sandbox::new("dangling");
    let gone = sb.dir("gone");
    let link = sb.path("dangling");
    junction(&link, &gone).unwrap();
    std::fs::remove_dir(&gone).unwrap();

    let out = run(&[link.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!link.exists());
}

#[test]
fn one_file_system_still_removes_same_volume_junctions() {
    // 同卷 junction 不跨卷，只删链接本身；--one-file-system 不再把它整个跳过。
    let sb = Sandbox::new("one-fs-same");
    sb.file("target/keep.txt", "keep");
    sb.file("d/a.txt", "a");
    let target = sb.path("target");
    let link = sb.path("d/mounted");
    junction(&link, &target).unwrap();

    let out = run(
        &[
            "-rf",
            "--one-file-system",
            sb.path("d").to_string_lossy().as_ref(),
        ],
        None,
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
    assert!(sb.exists("target/keep.txt"), "目标必须完好");
}

// 跨卷挂载点需要管理员用 mountvol 挂载另一个卷，普通测试环境无法稳定创建，
// 因此只对纯判定（is_other_volume_mount 的 tag 门槛与取不到卷时的回退）做单测，
// 跨卷跳过路径由代码审阅覆盖。

#[test]
fn a_link_inside_a_tree_is_counted_before_the_folder_goes() {
    let sb = Sandbox::new("link-count");
    sb.file("target/keep.txt", "keep");
    let target = sb.path("target");
    sb.dir("d");
    junction(&sb.path("d/link"), &target).unwrap();

    let out = run(&["-rf", sb.path("d").to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
    assert!(sb.exists("target/keep.txt"));
}

#[test]
fn the_sandbox_helper_reports_emptiness_correctly() {
    // 顺带保证测试设施本身没写错：空目录判定不跟随链接。
    let sb = Sandbox::new("helper");
    let dir = sb.dir("e");
    assert!(is_empty_dir(&dir));
    sb.file("e/a.txt", "x");
    assert!(!is_empty_dir(&dir));
}
