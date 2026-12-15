//! 真实回收站集成测试（默认跳过，避免污染当前用户的回收站）。
//! 需要时用 `RRM_TEST_RECYCLE=1 cargo test --test rm_recycle` 打开。

mod common;

use common::{Sandbox, run};

#[test]
fn recycle_moves_a_file_and_writes_a_version2_record() {
    if std::env::var_os("RRM_TEST_RECYCLE").is_none() {
        return;
    }
    let sb = Sandbox::new("recycle-live");
    let file = sb.file("recycle-me.txt", "hello");
    let out = run(
        &["--recycle", "-v", file.to_string_lossy().as_ref()],
        None,
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(
        out.stdout_has(&format!("recycled '{}'", file.display())),
        "{}",
        out.stdout
    );
    assert!(!file.exists());

    // 找到当前用户 SID（whoami /user 的 CSV 第二列）。
    let who = std::process::Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .expect("whoami");
    let text = String::from_utf8_lossy(&who.stdout).into_owned();
    let sid = text
        .split(',')
        .nth(1)
        .map(|s| s.trim().trim_matches('"').to_owned())
        .unwrap_or_default();
    assert!(sid.starts_with("S-1-5-"), "whoami: {text}");
    let drive = match std::env::temp_dir().components().next() {
        Some(std::path::Component::Prefix(prefix)) => prefix
            .as_os_str()
            .to_string_lossy()
            .trim_end_matches('\\')
            .to_owned(),
        _ => "C:".to_owned(),
    };
    let bin = format!(r"{drive}\$Recycle.Bin\{sid}");
    let mut found = false;
    if let Ok(entries) = std::fs::read_dir(&bin) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("$I") {
                continue;
            }
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            if bytes.len() < 28 {
                continue;
            }
            let version = i64::from_le_bytes(bytes[0..8].try_into().unwrap());
            if version != 2 {
                continue;
            }
            let len = u32::from_le_bytes(bytes[24..28].try_into().unwrap()) as usize;
            let mut units = Vec::new();
            for i in 0..len.saturating_sub(1) {
                let at = 28 + i * 2;
                if at + 2 > bytes.len() {
                    break;
                }
                units.push(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
            }
            let path = String::from_utf16_lossy(&units);
            if path.contains("recycle-me.txt") {
                found = true;
            }
        }
    }
    assert!(found, "回收站里没找到含该路径的 v2 $I 记录: {bin}");
}
