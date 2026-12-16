//! 面向用户的诊断文案语言：默认英文（便于和 `rm` 对比/脚本处理），
//! 设置 `RRM_LANG=zh`（或 `zh-CN`/`zh_CN` 等）时保留中文文案。
//! 只影响错误原因文本；用法帮助仍为中文。

use std::sync::OnceLock;

pub fn zh() -> bool {
    static ZH: OnceLock<bool> = OnceLock::new();
    *ZH.get_or_init(|| {
        std::env::var("RRM_LANG").is_ok_and(|value| {
            let value = value.trim().to_ascii_lowercase();
            value == "zh" || value.starts_with("zh-") || value.starts_with("zh_")
        })
    })
}

/// 按当前语言选择文案。
pub fn pick(en: &str, zh_text: &str) -> String {
    if zh() {
        zh_text.to_owned()
    } else {
        en.to_owned()
    }
}
