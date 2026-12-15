//! `-i` / `-I` / `--interactive`，对应 coreutils `tests/rm/interactive.sh` 等用例。

mod common;

use common::{Sandbox, run};

#[test]
fn i_declines_and_accepts() {
    let sb = Sandbox::new("i");
    let file = sb.file("a.txt", "x");

    let out = run(&["-i", file.to_string_lossy().as_ref()], Some("n\n"));
    assert!(out.stderr_has("remove regular file"), "{}", out.stderr);
    assert_eq!(out.status, 0);
    assert!(file.exists());

    let out = run(&["-i", file.to_string_lossy().as_ref()], Some("yes\n"));
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());
}

#[test]
fn eof_means_no() {
    let sb = Sandbox::new("i-eof");
    let file = sb.file("a.txt", "x");
    let out = run(&["-i", file.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0);
    assert!(file.exists());
}

#[test]
fn i_asks_before_descending_into_a_directory() {
    let sb = Sandbox::new("i-descend");
    let file = sb.file("d/a.txt", "x");
    let dir = sb.path("d");

    // 拒绝进入：整个目录留下。
    let out = run(&["-i", "-r", dir.to_string_lossy().as_ref()], Some("n\n"));
    assert!(out.stderr_has("descend into directory"), "{}", out.stderr);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(file.exists() && dir.exists());

    // 进入、删文件、删目录：三问都答 yes。
    let out = run(
        &["-i", "-r", dir.to_string_lossy().as_ref()],
        Some("y\ny\ny\n"),
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!dir.exists());
}

#[test]
fn interactive_once_asks_for_more_than_three_operands() {
    let sb = Sandbox::new("I-many");
    let files: Vec<_> = (0..4).map(|i| sb.file(&format!("f{i}.txt"), "x")).collect();
    let mut args: Vec<String> = vec!["-I".into()];
    args.extend(files.iter().map(|p| p.to_string_lossy().into_owned()));

    let out = run(&args, Some("n\n"));
    assert!(out.stderr_has("remove 4 arguments"), "{}", out.stderr);
    assert_eq!(out.status, 0);
    assert!(files.iter().all(|f| f.exists()), "拒绝后一个都不该删");

    let out = run(&args, Some("y\n"));
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(files.iter().all(|f| !f.exists()));
}

#[test]
fn interactive_once_stays_quiet_for_three_operands() {
    let sb = Sandbox::new("I-three");
    let files: Vec<_> = (0..3).map(|i| sb.file(&format!("f{i}.txt"), "x")).collect();
    let mut args: Vec<String> = vec!["-I".into()];
    args.extend(files.iter().map(|p| p.to_string_lossy().into_owned()));

    // 没有询问，所以 "n" 根本不会被读到。
    let out = run(&args, Some("n\n"));
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(files.iter().all(|f| !f.exists()));
}

#[test]
fn interactive_once_counts_unmappable_operands_too() {
    // 3 个有效操作数 + 1 个不可映射操作数 = 4 个参数，GNU 会询问。
    let sb = Sandbox::new("I-unmappable");
    let files: Vec<_> = (0..3).map(|i| sb.file(&format!("f{i}.txt"), "x")).collect();
    let mut args: Vec<String> = vec!["-I".into()];
    args.extend(files.iter().map(|p| p.to_string_lossy().into_owned()));
    args.push("/".into());

    let out = run(&args, Some("n\n"));
    assert!(out.stderr_has("remove 4 arguments"), "{}", out.stderr);
    assert_eq!(
        out.status, 1,
        "不可映射的操作数仍应计为失败: {}",
        out.stderr
    );
    assert!(files.iter().all(|f| f.exists()), "拒绝后一个都不该删");
}

#[test]
fn interactive_once_asks_for_recursive() {
    let sb = Sandbox::new("I-recursive");
    let file = sb.file("d/a.txt", "x");
    let dir = sb.path("d");
    let out = run(&["-I", "-r", dir.to_string_lossy().as_ref()], Some("n\n"));
    assert!(
        out.stderr_has("remove 1 argument recursively"),
        "{}",
        out.stderr
    );
    assert!(file.exists());
}

#[test]
fn the_last_of_f_and_i_decides() {
    let sb = Sandbox::new("fi-order");
    let file = sb.file("a.txt", "x");

    let out = run(&["-i", "-f", file.to_string_lossy().as_ref()], Some("n\n"));
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists(), "-f 在后：不问，直接删");

    let second = sb.file("b.txt", "x");
    let out = run(
        &["-f", "-i", second.to_string_lossy().as_ref()],
        Some("n\n"),
    );
    assert!(out.stderr_has("remove regular file"), "{}", out.stderr);
    assert!(second.exists(), "-i 在后：问，拒绝后保留");
}

#[test]
fn interactive_long_form_matches_short() {
    let sb = Sandbox::new("interactive-long");
    let file = sb.file("a.txt", "x");
    let out = run(
        &["--interactive=never", file.to_string_lossy().as_ref()],
        Some("n\n"),
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());

    let second = sb.file("b.txt", "x");
    let out = run(
        &["--interactive=always", second.to_string_lossy().as_ref()],
        Some("n\n"),
    );
    assert!(out.stderr_has("remove regular file"), "{}", out.stderr);
    assert!(second.exists());
}

#[test]
fn interactive_accepts_any_word_starting_with_y() {
    // GNU rpmatch 在 POSIX locale 下按 ^[yY] 判断，yeah 也算肯定。
    let sb = Sandbox::new("interactive-yeah");
    let file = sb.file("a.txt", "x");
    let out = run(&["-i", file.to_string_lossy().as_ref()], Some("yeah\n"));
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists(), "yeah 应被视为肯定回答");
}

#[test]
fn interactive_long_form_accepts_yes_and_no_aliases() {
    let sb = Sandbox::new("interactive-alias");
    let no = sb.file("no.txt", "x");
    let out = run(
        &["--interactive=no", no.to_string_lossy().as_ref()],
        Some("n\n"),
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!no.exists(), "--interactive=no 不应询问");

    let yes = sb.file("yes.txt", "x");
    let out = run(
        &["--interactive=yes", yes.to_string_lossy().as_ref()],
        Some("y\n"),
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr_has("remove regular file"), "{}", out.stderr);
    assert!(!yes.exists());

    let bad = run(&["--interactive=bogus", "whatever"], None);
    assert_eq!(bad.status, 1);
    assert!(bad.stderr.contains("Valid arguments are"), "{}", bad.stderr);
}

#[test]
fn i_empty_file_says_regular_empty_file() {
    let sb = Sandbox::new("i-empty");
    let file = sb.file("empty.txt", "");
    let out = run(&["-i", file.to_string_lossy().as_ref()], Some("n\n"));
    assert!(
        out.stderr_has("remove regular empty file"),
        "{}",
        out.stderr
    );
    assert_eq!(out.status, 0);
    assert!(file.exists());
}

#[test]
fn i_read_only_file_is_called_write_protected() {
    let sb = Sandbox::new("i-readonly");
    let file = sb.file("ro.txt", "x");
    sb.read_only(&file);
    let out = run(&["-i", file.to_string_lossy().as_ref()], Some("n\n"));
    assert!(
        out.stderr_has("remove write-protected regular file"),
        "{}",
        out.stderr
    );
    assert_eq!(out.status, 0);
    assert!(file.exists());
}
