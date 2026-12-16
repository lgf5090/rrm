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

// 跨卷挂载点：在存在第二个可写固定卷（D:–Z:）的机器上真实创建跨卷 junction 验证；
// 单卷环境自动跳过（判定逻辑另有 win.rs 单测覆盖）。

struct OtherVolumeTemp(std::path::PathBuf);

impl Drop for OtherVolumeTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 在另一个可写固定卷（D:–Z:）上建一个临时目录；没有第二卷时返回 None。
fn other_volume_temp(tag: &str) -> Option<OtherVolumeTemp> {
    for letter in 'D'..='Z' {
        let root = format!("{letter}:\\");
        if !std::path::Path::new(&root).is_dir() {
            continue;
        }
        let dir =
            std::path::Path::new(&root).join(format!("rrm-test-xvol-{}-{tag}", std::process::id()));
        if std::fs::create_dir(&dir).is_ok() {
            return Some(OtherVolumeTemp(dir));
        }
    }
    None
}

#[test]
fn one_file_system_skips_a_cross_volume_junction_without_parent_cascade() {
    let sb = Sandbox::new("one-fs-cross");
    let Some(other) = other_volume_temp("skip") else {
        return; // 单卷环境跳过
    };
    let target = other.0.clone();
    sb.file("d/a.txt", "a");
    std::fs::write(target.join("keep.txt"), "keep").unwrap();
    let root = sb.path("d");
    let link = root.join("mounted");
    junction(&link, &target).unwrap();

    let out = run(
        &["-rf", "--one-file-system", root.to_string_lossy().as_ref()],
        None,
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d/a.txt"), "同目录普通文件仍应删除");
    assert!(std::fs::symlink_metadata(&link).is_ok(), "跨卷挂载点应保留");
    assert!(root.is_dir(), "含保留挂载点的父目录不应被删");
    assert_eq!(out.stderr.matches("skipping").count(), 1, "{}", out.stderr);
    assert!(!out.stderr_has("Directory not empty"), "{}", out.stderr);
    assert!(target.join("keep.txt").exists(), "目标内容必须完好");

    // 关闭 --one-file-system 后只删链接本身，目标仍完好。
    let out = run(&["-rf", root.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
    assert!(target.join("keep.txt").exists(), "目标内容必须完好");
}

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
