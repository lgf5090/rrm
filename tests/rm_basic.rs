//! 基本行为，对应 coreutils `tests/rm/rm1.sh`、`rm2.sh`、`rm6.sh`、`rm11.sh` 等用例。

mod common;

use common::{Sandbox, run, run_env, run_in, run_program};

#[test]
fn removes_a_file() {
    let sb = Sandbox::new("file");
    let file = sb.file("a.txt", "x");
    let out = run(&[file.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());
    assert!(out.stdout.is_empty(), "成功时不该有输出: {}", out.stdout);
}

#[test]
fn force_ignores_missing_files() {
    let sb = Sandbox::new("missing");
    let missing = sb.path("nope.txt");
    let out = run(&["-f", missing.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr.is_empty(), "{}", out.stderr);
}

#[test]
fn force_ignores_empty_and_unmappable_operands() {
    for operand in ["", "/definitely/not/here"] {
        let out = run(&["-f", operand], None);
        assert_eq!(out.status, 0, "{operand:?}: {}", out.stderr);
        assert!(out.stderr.is_empty(), "{operand:?}: {}", out.stderr);
    }
}

#[test]
fn mapping_errors_mention_the_operand_once() {
    let out = run(&[""], None);
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has("cannot remove '': No such file or directory"),
        "{}",
        out.stderr
    );

    let out = run(&["/definitely/not/here"], None);
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has("cannot remove '/definitely/not/here': cannot map to a Windows path"),
        "{}",
        out.stderr
    );
    assert_eq!(
        out.stderr.matches("/definitely/not/here").count(),
        1,
        "操作数不该重复出现: {}",
        out.stderr
    );
}

#[test]
fn a_missing_file_is_an_error_without_force() {
    let sb = Sandbox::new("missing-error");
    let missing = sb.path("nope.txt");
    let out = run(&[missing.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has("cannot remove") && out.stderr_has("No such file or directory"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_directory_needs_recursive() {
    let sb = Sandbox::new("dir-no-r");
    sb.file("d/a.txt", "x");
    let dir = sb.path("d");
    let out = run(&[dir.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 1);
    assert!(out.stderr_has("Is a directory"), "{}", out.stderr);
    assert!(dir.exists());
}

#[test]
fn recursive_removes_the_whole_tree() {
    let sb = Sandbox::new("dir-r");
    sb.file("d/sub/deep.txt", "x");
    sb.file("d/a.txt", "y");
    sb.dir("d/empty");
    let dir = sb.path("d");
    let out = run(&["-r", dir.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!dir.exists());
}

#[test]
fn recursive_accepts_a_bundled_rf() {
    let sb = Sandbox::new("rf");
    sb.file("d/a/b.txt", "x");
    let dir = sb.path("d");
    let out = run(&["-rf", dir.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!dir.exists());
}

#[test]
fn recursive_also_works_on_a_plain_file() {
    let sb = Sandbox::new("r-file");
    let file = sb.file("a.txt", "x");
    let out = run(&["-r", file.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());
}

#[test]
fn dir_flag_removes_empty_directories_only() {
    let sb = Sandbox::new("dir-flag");
    let empty = sb.dir("empty");
    let full = sb.file("full/a.txt", "x");
    let full = full.parent().unwrap().to_path_buf();

    let out = run(&["-d", empty.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!empty.exists());

    let out = run(&["-d", full.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 1);
    assert!(out.stderr_has("Directory not empty"), "{}", out.stderr);
    assert!(full.exists());
}

#[test]
fn dir_flag_does_not_clear_readonly_on_a_non_empty_directory() {
    let sb = Sandbox::new("dir-flag-readonly-nonempty");
    let file = sb.file("d/keep.txt", "x");
    let dir = file.parent().unwrap().to_path_buf();
    sb.read_only(&dir);

    let out = run(&["-d", "-f", dir.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 1, "{}", out.stderr);
    assert!(out.stderr_has("Directory not empty"), "{}", out.stderr);
    assert!(file.exists());
    assert!(
        std::fs::metadata(&dir).unwrap().permissions().readonly(),
        "失败的 -d 不能清掉只读属性"
    );
}

#[test]
fn dir_flag_with_recycle_refuses_a_non_empty_directory() {
    // 检查发生在进回收站之前，不会触碰真实回收站。
    let sb = Sandbox::new("dir-recycle-nonempty");
    let file = sb.file("d/a.txt", "x");
    let dir = file.parent().unwrap().to_path_buf();
    let out = run(&["-d", "--recycle", dir.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 1, "{}", out.stderr);
    assert!(out.stderr_has("Directory not empty"), "{}", out.stderr);
    assert!(file.exists(), "非空目录不该被移进回收站");
}

#[test]
fn verbose_says_what_was_removed() {
    let sb = Sandbox::new("verbose");
    let file = sb.file("d/a.txt", "x");
    let dir = sb.path("d");
    let out = run(&["-r", "-v", dir.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(
        out.stdout_has(&format!("removed '{}'", file.display())),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout_has(&format!("removed directory '{}'", dir.display())),
        "{}",
        out.stdout
    );
}

#[test]
fn one_failing_operand_does_not_stop_the_others() {
    let sb = Sandbox::new("partial");
    let first = sb.file("a.txt", "a");
    let missing = sb.path("missing.txt");
    let last = sb.file("b.txt", "b");
    let out = run(
        &[
            first.to_string_lossy().as_ref(),
            missing.to_string_lossy().as_ref(),
            last.to_string_lossy().as_ref(),
        ],
        None,
    );
    assert_eq!(out.status, 1);
    assert!(!first.exists() && !last.exists());
    assert!(out.stderr_has("missing.txt"), "{}", out.stderr);
}

#[test]
fn force_deletes_read_only_directories_inside_a_tree() {
    let sb = Sandbox::new("read-only-dir");
    let inner = sb.file("d/sub/a.txt", "x");
    let inner = inner.parent().unwrap().to_path_buf();
    sb.read_only(&inner);
    assert!(inner.exists());

    let out = run(&["-rf", sb.path("d").to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
}

#[test]
fn recursive_removes_a_read_only_directory_in_script_mode() {
    // 非终端 stdin：没有交互询问，`-r` 也应能删掉只读子目录（与 Git rm 一致）。
    let sb = Sandbox::new("read-only-dir-seq");
    let inner = sb.file("d/sub/a.txt", "x");
    let sub = inner.parent().unwrap().to_path_buf();
    sb.read_only(&sub);

    let out = run(&["-r", sb.path("d").to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
}

#[test]
fn dir_flag_removes_a_read_only_empty_directory() {
    let sb = Sandbox::new("read-only-empty-dir");
    let ro = sb.dir("ro");
    sb.read_only(&ro);

    let out = run(&["-d", ro.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!ro.exists());
}

#[test]
fn force_deletes_read_only_files_without_asking() {
    let sb = Sandbox::new("read-only-force");
    let file = sb.file("ro.txt", "x");
    sb.read_only(&file);
    let out = run(&["-f", file.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());
}

#[test]
fn a_read_only_file_is_removed_silently_when_stdin_is_not_a_terminal() {
    // GNU rm：只读询问只在“stdin 是终端”时发生；脚本里直接删。
    let sb = Sandbox::new("read-only-pipe");
    let file = sb.file("ro.txt", "x");
    sb.read_only(&file);
    let out = run(&[file.to_string_lossy().as_ref()], Some("n\n"));
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr.is_empty(), "不该提问: {}", out.stderr);
    assert!(!file.exists());
}

#[test]
fn read_only_files_inside_a_tree_do_not_block_a_scripted_recursive_delete() {
    let sb = Sandbox::new("read-only-tree-pipe");
    sb.file("d/normal.txt", "n");
    let frozen = sb.file("d/frozen.txt", "f");
    sb.read_only(&frozen);

    let out = run(
        &["-r", sb.path("d").to_string_lossy().as_ref()],
        Some("n\n"),
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
}

#[test]
fn no_operands_is_an_error_unless_forced() {
    let out = run::<&str>(&[], None);
    assert_eq!(out.status, 1);
    assert!(out.stderr_has("missing operand"), "{}", out.stderr);

    let out = run::<&str>(&["-f"], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
}

#[test]
fn unknown_options_are_rejected() {
    let out = run(&["-z", "x"], None);
    assert_eq!(out.status, 1);
    assert!(out.stderr_has("invalid option -- 'z'"), "{}", out.stderr);
    assert!(out.stderr_has("Try 'rrm --help'"), "{}", out.stderr);

    let out = run(&["--nope"], None);
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has("unrecognized option '--nope'"),
        "{}",
        out.stderr
    );
}

#[test]
fn help_and_version_go_to_stdout() {
    let out = run(&["--help"], None);
    assert_eq!(out.status, 0);
    assert!(out.stdout_has("用法: rrm"), "{}", out.stdout);
    assert!(out.stdout_has("--recursive"), "{}", out.stdout);
    assert!(
        out.stdout_has("130"),
        "帮助应列出退出码 130: {}",
        out.stdout
    );

    let out = run(&["--version"], None);
    assert_eq!(out.status, 0);
    assert!(out.stdout.starts_with("rrm "), "{}", out.stdout);
}

#[test]
fn scripted_recursive_delete_handles_read_only_entries_without_a_terminal() {
    let sb = Sandbox::new("read-only-script-r");
    let file = sb.file("d/frozen.txt", "x");
    sb.read_only(&file);
    let sub = sb.dir("d/sub");
    sb.file("d/sub/deep.txt", "y");
    sb.read_only(&sub);

    let out = run(&["-r", sb.path("d").to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
}

#[test]
fn multiple_directory_operands_are_removed_together() {
    let sb = Sandbox::new("multi-root");
    sb.file("d1/a.txt", "x");
    sb.file("d2/sub/b.txt", "x");
    let out = run(
        &[
            "-rf",
            sb.path("d1").to_string_lossy().as_ref(),
            sb.path("d2").to_string_lossy().as_ref(),
        ],
        None,
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d1") && !sb.exists("d2"));
}

#[test]
fn multiple_directory_operands_report_the_right_operand_on_failure() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let sb = Sandbox::new("multi-root-fail");
    sb.file("d1/a.txt", "x");
    let locked = sb.file("d2/locked.txt", "x");
    let handle = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&locked)
        .unwrap();
    let out = run(
        &[
            "-rf",
            sb.path("d1").to_string_lossy().as_ref(),
            sb.path("d2").to_string_lossy().as_ref(),
        ],
        None,
    );
    drop(handle);
    assert_eq!(out.status, 1, "{}", out.stderr);
    assert!(
        out.stderr_has(&format!("cannot remove '{}'", locked.display())),
        "{}",
        out.stderr
    );
    assert!(!sb.exists("d1"), "第一个根仍应删干净");
}

#[test]
fn a_multi_root_batch_mixes_relative_and_absolute_operands() {
    let sb = Sandbox::new("multi-root-mixed");
    sb.file("rel/a.txt", "x");
    sb.file("abs/b.txt", "x");
    let rel = sb.path("rel");
    let abs = sb.path("abs");
    let out = run_in(
        Some(&sb.root),
        &[
            std::ffi::OsStr::new("-rf"),
            rel.as_os_str(),
            abs.as_os_str(),
        ],
        None,
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!rel.exists() && !abs.exists());
}

#[test]
fn error_prefix_follows_argv0() {
    let sb = Sandbox::new("argv0");
    let renamed = sb.root.join("rm.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_rrm"), &renamed).unwrap();
    let out = run_program(&renamed, &["--nope"], None);
    assert_eq!(out.status, 1, "{}", out.stderr);
    assert!(
        out.stderr.starts_with("rm: unrecognized option '--nope'"),
        "{}",
        out.stderr
    );
    assert!(out.stderr.contains("Try 'rm --help'"), "{}", out.stderr);
}

#[test]
fn a_large_batch_of_file_operands_is_deleted() {
    let sb = Sandbox::new("operand-batch");
    let dir = sb.dir("d");
    let mut args: Vec<std::ffi::OsString> = vec!["-f".into()];
    for i in 0..64 {
        let name = format!("f{i:03}.o");
        std::fs::write(dir.join(&name), b"x").unwrap();
        args.push(name.into());
    }
    let out = run_in(Some(&dir), &args, None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(
        std::fs::read_dir(&dir).unwrap().next().is_none(),
        "全部文件操作数都应被删除"
    );
}

#[test]
fn a_batch_with_a_busy_file_reports_it_and_deletes_the_rest() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let sb = Sandbox::new("operand-batch-busy");
    let dir = sb.dir("d");
    let busy = dir.join("locked.txt");
    std::fs::write(&busy, b"x").unwrap();
    let handle = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&busy)
        .unwrap();
    let mut args: Vec<std::ffi::OsString> = vec!["-f".into()];
    args.push("locked.txt".into());
    for i in 0..20 {
        let name = format!("f{i:02}.txt");
        std::fs::write(dir.join(&name), b"x").unwrap();
        args.push(name.into());
    }
    let out = run_in(Some(&dir), &args, None);
    drop(handle);
    assert_eq!(out.status, 1, "{}", out.stderr);
    assert!(out.stderr_has("locked.txt"), "{}", out.stderr);
    assert!(out.stderr_has("Device or resource busy"), "{}", out.stderr);
    assert!(busy.exists(), "被占用文件应保留");
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(left, vec![std::ffi::OsString::from("locked.txt")]);
}

#[test]
fn rrm_stats_reports_single_handle_delete_and_scan_counts() {
    let sb = Sandbox::new("stats");
    let file = sb.file("a.txt", "x");
    let out = run_env(
        &["-f", file.to_string_lossy().as_ref()],
        &[("RRM_STATS", "1")],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr_has("rrm stats:"), "{}", out.stderr);
    assert!(out.stderr_has("open_full=1"), "{}", out.stderr);
    assert!(out.stderr_has("set_disp=1"), "{}", out.stderr);

    sb.file("d/sub/b.txt", "y");
    let dir = sb.path("d");
    let out = run_env(
        &["-rf", dir.to_string_lossy().as_ref()],
        &[("RRM_STATS", "1")],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr_has("list_calls="), "{}", out.stderr);
    assert!(out.stderr_has("open_rel="), "{}", out.stderr);
}
