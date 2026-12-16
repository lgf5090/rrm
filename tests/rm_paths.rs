//! 路径写法：Windows、Git Bash（MSYS）、WSL，以及长路径、怪名字、相对路径。

mod common;

use common::{Sandbox, run, run_in};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};

#[test]
fn windows_paths_accept_both_separators() {
    let sb = Sandbox::new("win-path");
    let file = sb.file("a.txt", "x");
    let forward = file.to_string_lossy().replace('\\', "/");
    let out = run(&[forward.as_str()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());
}

#[test]
fn git_bash_paths_work() {
    let sb = Sandbox::new("msys-path");
    let file = sb.file("a.txt", "x");
    let msys = sb.msys(&file);
    assert!(msys.starts_with("/c/"), "{msys}");
    let out = run(&[msys.as_str()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists(), "{msys}");
}

#[test]
fn wsl_mount_paths_work() {
    let sb = Sandbox::new("wsl-path");
    let file = sb.file("a.txt", "x");
    let wsl = sb.wsl(&file);
    assert!(wsl.starts_with("/mnt/c/"), "{wsl}");
    let out = run(&[wsl.as_str()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists(), "{wsl}");
}

#[test]
fn verbose_prints_in_the_operands_style() {
    let sb = Sandbox::new("style");
    let file = sb.file("a.txt", "x");
    let msys = sb.msys(&file);
    let out = run(&["-v", msys.as_str()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(
        out.stdout_has(&format!("removed '{msys}'")),
        "{}",
        out.stdout
    );
}

#[test]
fn relative_paths_are_resolved_against_the_current_directory() {
    let sb = Sandbox::new("relative");
    let file = sb.file("sub/a.txt", "x");
    let out = run_in(Some(&sb.path("sub")), &["-v", "a.txt"], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());
    // 与 rm 一样，打印的是操作数原文，不是展开后的绝对路径。
    assert!(out.stdout_has("removed 'a.txt'"), "{}", out.stdout);
}

#[test]
fn long_paths_beyond_max_path_are_handled() {
    let sb = Sandbox::new("long-path");
    let mut relative = String::new();
    for _ in 0..7 {
        relative.push_str("a_rather_long_folder_name_0123456789/");
    }
    relative.push_str("deep.txt");
    let target = sb.path(&relative);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    let verbatim = format!(r"\\?\{}\{}", sb.root.display(), relative.replace('/', "\\"));
    std::fs::write(&verbatim, "x").unwrap();
    assert!(target.exists());

    let out = run(&["-rf", sb.root.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!target.exists());
}

#[test]
fn spaces_unicode_and_leading_dots_in_names() {
    let sb = Sandbox::new("names");
    let names = ["有 空格.txt", "dot.hidden", ".gitignore", "-dash.txt"];
    for name in names {
        sb.file(name, "x");
    }
    let mut args: Vec<String> = vec!["-f".into(), "--".into()];
    args.extend(
        names
            .iter()
            .map(|n| sb.path(n).to_string_lossy().into_owned()),
    );
    let out = run(&args, None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    for name in names {
        assert!(!sb.exists(name), "{name}");
    }
}

#[test]
fn names_windows_normally_mangles_are_removed() {
    let sb = Sandbox::new("mangled");
    for name in ["trailing.", "trailing "] {
        let verbatim = format!(r"\\?\{}\{}", sb.root.display(), name);
        std::fs::write(&verbatim, "x").unwrap();
    }
    let out = run(&["-f", sb.root.to_string_lossy().as_ref(), "-r"], None);
    // 上面故意把 -r 放在操作数之后：选项与操作数可以任意穿插。
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("trailing."));
    assert!(std::fs::symlink_metadata(format!(r"\\?\{}\trailing.", sb.root.display())).is_err());
    assert!(std::fs::symlink_metadata(format!(r"\\?\{}\trailing ", sb.root.display())).is_err());
}

#[test]
fn device_names_inside_a_tree_are_removed() {
    // con / nul 只能在 \\?\ 前缀下当普通文件名造出来。删的时候走的是
    // “父目录句柄 + 名字”，内核不能把它当成设备名（那样会删不动或删错对象）。
    let sb = Sandbox::new("device-names");
    for name in ["con", "nul"] {
        let verbatim = format!(r"\\?\{}\{}", sb.root.display(), name);
        std::fs::write(&verbatim, "x").unwrap();
    }
    let out = run(&["-rf", sb.root.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.root.exists());
}

#[test]
fn an_unmappable_posix_path_is_refused_with_a_hint() {
    let out = run(&["/definitely/not/a/wsl/path"], None);
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has("cannot map to a Windows path"),
        "{}",
        out.stderr
    );
}

#[test]
fn rrm_lang_zh_keeps_chinese_diagnostics() {
    let out = common::run_env(&["/definitely/not/a/wsl/path"], &[("RRM_LANG", "zh")]);
    assert_eq!(out.status, 1);
    assert!(out.stderr_has("无法映射到 Windows 路径"), "{}", out.stderr);
}

#[test]
fn verbatim_paths_pass_through() {
    let sb = Sandbox::new("verbatim");
    let file = sb.file("a.txt", "x");
    let verbatim = format!(r"\\?\{}\a.txt", sb.root.display());
    let out = run(&["-v", verbatim.as_str()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!file.exists());
}

#[test]
fn verbose_separator_follows_the_operand_style() {
    let sb = Sandbox::new("slash-style");
    sb.file("build/obj/x.o", "x");
    let out = run_in(Some(&sb.root), &["-rv", "build/"], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stdout_has("removed 'build/obj/x.o'"), "{}", out.stdout);
    assert!(
        out.stdout_has("removed directory 'build/obj'"),
        "{}",
        out.stdout
    );
}

#[test]
fn a_single_quote_in_a_name_uses_dollar_quoted_output() {
    // NTFS 不允许文件名含 0x00–0x1F 控制字符（\?\ 也不行）；控制字符的转义由
    // main 的单测 quote_escapes_control_characters_and_single_quotes 覆盖，
    // 这里用合法的单引号名字验证真实输出的 $'...' 形式。
    let sb = Sandbox::new("quote-name");
    let file = sb.file("it's.txt", "x");
    let out = run(&["-v", file.to_string_lossy().as_ref()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stdout.contains("$'"), "{}", out.stdout);
    assert!(out.stdout.contains("\\'"), "{}", out.stdout);
    assert!(!file.exists());
}

#[test]
fn operands_with_unpaired_surrogates_are_deleted_not_lossily_renamed() {
    // NTFS 允许孤立代理；把它们转成 U+FFFD 会指向另一个（不存在的）名字，
    // 带 -f 时甚至静默返回成功而文件还在。
    let sb = Sandbox::new("lone-surrogate");
    let name = |prefix: &str| {
        let mut units: Vec<u16> = prefix.encode_utf16().collect();
        units.push(0xD800);
        units.extend("b.txt".encode_utf16());
        OsString::from_wide(&units)
    };

    for (tag, force) in [("force", true), ("plain", false)] {
        let file = sb.root.join(Path::new(&name(tag)));
        std::fs::write(&file, b"x").unwrap();
        let mut args: Vec<PathBuf> = Vec::new();
        if force {
            args.push(PathBuf::from("-f"));
        }
        args.push(file.clone());
        let out = run(&args, None);
        assert_eq!(out.status, 0, "{tag}: {}", out.stderr);
        assert!(
            std::fs::symlink_metadata(&file).is_err(),
            "{tag}: lone-surrogate file was not removed"
        );
    }
}
