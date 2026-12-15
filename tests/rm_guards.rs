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

#[test]
fn win32_normalized_dot_forms_are_refused() {
    // `...`、`. `、`.. ` 会被 GetFullPathNameW 解析成当前目录；`C:`/`C:.` 是当前目录、`C:..` 是父目录。
    let sb = Sandbox::new("dot-variants");
    sb.file("keep.txt", "keep");
    for operand in ["...", "....", ". ", ".. ", "C:", "C:.", "C:.."] {
        let out = run_in(Some(&sb.root), &["-r", "--", operand], None);
        assert_eq!(out.status, 1, "{operand}: {}", out.stderr);
        assert!(
            out.stderr_has("refusing to remove '.' or '..' directory"),
            "{operand}: {}",
            out.stderr
        );
        assert!(sb.exists("keep.txt"), "{operand} 不该删掉任何东西");
    }
}

#[test]
fn a_drive_root_is_still_handled_by_preserve_root() {
    let out = run(&["-r", r"C:\"], None);
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has(r"it is dangerous to operate recursively on 'C:\'"),
        "{}",
        out.stderr
    );
    assert!(
        !out.stderr_has("refusing to remove '.' or '..'"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_verbatim_triple_dot_name_is_a_real_name() {
    // verbatim 路径不归一化：`\\?\...\...` 是一个可以真实存在并删除的名字。
    let sb = Sandbox::new("verbatim-dots");
    let verbatim = format!(r"\\?\{}\...", sb.root.display());
    std::fs::write(&verbatim, "x").unwrap();
    let out = run(&["-f", verbatim.as_str()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(std::fs::symlink_metadata(&verbatim).is_err());
}

#[test]
fn a_forward_verbatim_triple_dot_name_is_also_a_real_name() {
    // `//?/` 会被映射成 `\\?\`，护栏不能把它误当成普通 Win32 路径。
    let sb = Sandbox::new("forward-verbatim-dots");
    let made = format!(r"\\?\{}\...", sb.root.display());
    std::fs::create_dir(&made).unwrap();
    let forward = format!(
        "//?/{}/...",
        sb.root.display().to_string().replace('\\', "/")
    );

    let refused = run(&["-rf", &format!("{forward}/.")], None);
    assert_eq!(refused.status, 1, "{}", refused.stderr);
    assert!(
        refused.stderr_has("refusing to remove '.' or '..'"),
        "{}",
        refused.stderr
    );
    assert!(
        std::fs::symlink_metadata(&made).is_ok(),
        "guard must not delete the directory"
    );

    let out = run(&["-rf", forward.as_str()], None);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(std::fs::symlink_metadata(&made).is_err());
}

#[test]
fn preserve_root_refuses_a_globalroot_device_volume() {
    // 用 `-ri` + 回答 "n"：即使护栏失效也只会拒绝进入，不会真的删除卷根。
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryDosDeviceW(device: *const u16, target: *mut u16, max: u32) -> u32;
    }
    let dev: Vec<u16> = "C:".encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 512];
    let len = unsafe { QueryDosDeviceW(dev.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 {
        return;
    }
    let device = String::from_utf16_lossy(&buf[..len])
        .trim_end_matches('\0')
        .to_owned();
    let root = format!(r"\\?\GLOBALROOT{device}\");
    let out = run(&["-ri", "--preserve-root", root.as_str()], Some("n\n"));
    assert_eq!(out.status, 1, "{}", out.stderr);
    assert!(
        out.stderr_has("it is dangerous to operate recursively"),
        "{}",
        out.stderr
    );
}

#[test]
fn preserve_root_all_refuses_volume_root_and_allows_normal_dirs() {
    let out = run(&["-r", "--preserve-root=all", r"C://"], None);
    assert_eq!(out.status, 1);
    assert!(
        out.stderr_has("it is dangerous to operate recursively"),
        "{}",
        out.stderr
    );

    let sb = Sandbox::new("preserve-all-normal");
    sb.file("d/a.txt", "x");
    let out = run(
        &[
            "-r",
            "--preserve-root=all",
            sb.path("d").to_string_lossy().as_ref(),
        ],
        None,
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
}
