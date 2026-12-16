//! 路径写法归一：Windows、Git Bash（MSYS2）、WSL 三种写法都映射到 Win32 路径，
//! 并把结果按“用户给的那种写法”打印回去（`rm -v` 的输出、错误信息）。
//!
//! | 输入 | 映射 |
//! |---|---|
//! | `C:\dir\x`、`C:/dir/x` | `C:\dir\x` |
//! | `\\server\share\x`、`\\?\C:\x` | 原样（UNC / 长路径） |
//! | `/c/dir/x`、`/cygdrive/c/dir/x` | `C:\dir\x`（Git Bash / Cygwin） |
//! | `/mnt/c/dir/x` | `C:\dir\x`（WSL 挂载点） |
//! | `/home/u/x`、`/tmp/x` | `\\wsl.localhost\<发行版>\home\u\x`（WSL 发行版内路径） |
//! | 相对路径 | 原样，由 Win32 按当前目录解析 |
//!
//! 绝对 POSIX 路径只有在 WSL 里存在时才会被当成 WSL 路径；否则报错并提示写法，
//! 不做“猜一个盘符”的危险推断。

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flavor {
    /// `C:\dir\x`
    Windows,
    /// `/c/dir/x`（Git Bash / Cygwin）
    Msys,
    /// `/mnt/c/dir/x`（WSL 挂载点）
    WslMount,
    /// `\\wsl.localhost\Ubuntu\home\u\x`
    WslDistro,
    /// `\\server\share\x`
    Unc,
}

/// 一个操作数映射后的样子。
pub struct Mapped {
    /// 交给 Win32 的路径（可能是相对路径）。
    pub path: PathBuf,
    pub flavor: Flavor,
    /// 用户原样的操作数（保留非 UTF-8 的 OsString）；输出用 `display`，原值保留在结构里。
    #[allow(dead_code)]
    pub original: OsString,
    /// `original` 的 lossy 显示，只算一次。
    pub display: String,
    /// `path` 的绝对形式，构造时算一次：`show()` 不再每行重新 `absolute()`。
    base: PathBuf,
    /// `base` 的 `\\?\` 形式：顺序/并行遍历树的路径都是 verbatim，直接按它匹配，免去每行 `plain()` 分配。
    verbatim_base: PathBuf,
}

impl Mapped {
    /// `path` 属于这个操作数时，按用户给的写法打印。
    pub fn show(&self, path: &Path) -> String {
        let relative = path
            .strip_prefix(self.base())
            .or_else(|_| path.strip_prefix(&self.verbatim_base));
        match relative {
            // 操作数本身：原样回显（`rm -v a.txt` 打的是 `a.txt`，不是绝对路径）。
            Ok(rest) if rest.as_os_str().is_empty() => self.display.clone(),
            Ok(rest) => {
                let mut out = self.display.trim_end_matches(['/', '\\']).to_owned();
                // 按操作数原文的风格选分隔符：`build/` 继续用 `/`，`C://dir` 用 `\`。
                let sep = if self.display.contains('/') && !self.display.contains('\\') {
                    '/'
                } else {
                    match self.flavor {
                        Flavor::Windows | Flavor::Unc => '\\',
                        _ => '/',
                    }
                };
                for part in rest.components() {
                    if let Component::Normal(name) = part {
                        out.push(sep);
                        out.push_str(&name.to_string_lossy());
                    }
                }
                out
            }
            _ => self.render(path),
        }
    }

    /// 绝对路径按操作数的写法打印。
    pub fn render(&self, path: &Path) -> String {
        let text = path.to_string_lossy().into_owned();
        match self.flavor {
            Flavor::Windows | Flavor::Unc => text,
            Flavor::Msys => to_msys(&text),
            Flavor::WslMount => {
                let msys = to_msys(&text);
                match msys.strip_prefix('/') {
                    Some(rest) => format!("/mnt/{rest}"),
                    None => text,
                }
            }
            Flavor::WslDistro => text,
        }
    }

    /// 操作数解析后的绝对形式（用于判断子项归属）。
    pub fn base(&self) -> &Path {
        &self.base
    }
}

fn to_msys(text: &str) -> String {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = text[2..].replace('\\', "/");
        if rest.is_empty() || rest == "/" {
            return format!("/{drive}");
        }
        return format!("/{drive}{rest}");
    }
    text.replace('\\', "/")
}

fn mapped_from(path: PathBuf, flavor: Flavor, original: &OsStr, display: &str) -> Mapped {
    let base = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
    let verbatim_base = crate::win::verbatim_absolute(&base);
    Mapped {
        path,
        flavor,
        original: original.to_os_string(),
        display: display.to_owned(),
        base,
        verbatim_base,
    }
}

/// 把命令行上的一个操作数映射成 Win32 路径。
///
/// 识别路径风格用 lossy 字符串即可（前缀都是 ASCII），但构造 `PathBuf` 必须保留
/// 原始 UTF-16 单元：NTFS 允许孤立代理，`to_string_lossy()` 会把它变成 U+FFFD，
/// 导致操作数指向另一个（或不存在）的名字。
pub fn map<S: AsRef<OsStr> + ?Sized>(operand: &S) -> Result<Mapped, String> {
    let original = operand.as_ref();
    let text_cow = original.to_string_lossy();
    let text: &str = &text_cow;
    let wide: Vec<u16> = original.encode_wide().collect();
    // 只返回原因；操作数原文由调用方（main）统一包进 "cannot remove '{text}': {why}"。
    let fail = |why: &str| Err(why.to_owned());
    if text.is_empty() {
        return fail("No such file or directory");
    }
    // 正斜杠 UNC 写法 `//server/share/x`，以及 `//?/C:/x` 归一化成 `\\?\C:\x`。
    if text.starts_with("//") && text[2..].chars().any(|c| c != '/') {
        if text.starts_with("//?/") {
            debug_assert!(wide.len() >= 4);
            let path = path_from_prefix(r"\\?\", &wide[4..]);
            return Ok(mapped_from(path, Flavor::Unc, original, text));
        } else if text.starts_with("//./") {
            return fail(&crate::lang::pick(
                "unsupported device path; use a regular drive path or the \\\\?\\ prefix",
                "不支持设备路径；请使用普通盘符路径或 \\\\?\\ 前缀",
            ));
        } else {
            let path = path_from_prefix(r"\\", &wide[2..]);
            return Ok(mapped_from(path, Flavor::Unc, original, text));
        }
    }
    // UNC、长路径：原样交给 Win32；`\\.\` 设备命名空间明确拒绝。
    if text.starts_with(r"\\") {
        if text.starts_with(r"\\.\") {
            return fail(&crate::lang::pick(
                "unsupported device path; use a regular drive path or the \\\\?\\ prefix",
                "不支持设备路径；请使用普通盘符路径或 \\\\?\\ 前缀",
            ));
        }
        let wsl = text.to_ascii_lowercase();
        let flavor = if wsl.starts_with(r"\\wsl.localhost\") || wsl.starts_with(r"\\wsl$\") {
            Flavor::WslDistro
        } else {
            Flavor::Unc
        };
        return Ok(mapped_from(PathBuf::from(original), flavor, original, text));
    }
    // 盘符绝对路径：C:\ 或 C:/
    if is_drive(text) {
        return Ok(mapped_from(
            path_from_prefix("", &wide),
            Flavor::Windows,
            original,
            text,
        ));
    }
    // Cygwin 的 /cygdrive/c/...
    if strip_prefix_ignore_case(text, "/cygdrive/").is_some()
        && let Some(mapped) = from_slash_drive_wide(&wide[10..])
    {
        return Ok(mapped_from(mapped, Flavor::Msys, original, text));
    }
    // WSL 挂载点 /mnt/c/...
    if text.strip_prefix("/mnt/").is_some()
        && let Some(mapped) = from_slash_drive_wide(&wide[5..])
    {
        return Ok(mapped_from(mapped, Flavor::WslMount, original, text));
    }
    // Git Bash 盘符 /c/...
    if text.strip_prefix('/').is_some()
        && let Some(mapped) = from_slash_drive_wide(&wide[1..])
    {
        return Ok(mapped_from(mapped, Flavor::Msys, original, text));
    }
    // 其余绝对 POSIX 路径：只有 WSL 里真的存在才认。
    if text.starts_with('/') {
        // 光一个 `/`（或 `//`）不对应任何 Windows 路径：Git Bash 的根是 `/c/..`，
        // WSL 得写成 `/mnt/c/..` 或 `\\wsl.localhost\..`。不能把它当成 WSL 的根目录。
        if wide.iter().all(|&unit| unit == b'/' as u16) {
            return fail(&crate::lang::pick(
                "cannot map to a Windows path ('/' is not a Windows path; in Git Bash use /c/..., in WSL use /mnt/c/...)",
                "无法映射到 Windows 路径（'/' 不是 Windows 路径；Git Bash 请写成 /c/...，WSL 请写成 /mnt/c/...）",
            ));
        }
        // Git Bash（MSYSTEM 存在）里的 /tmp、/home 是 MSYS 自己的；不去猜 WSL 发行版。
        // 显式设置合法 RRM_WSL_DISTRO 时才按用户意图探测。
        let explicit = std::env::var("RRM_WSL_DISTRO")
            .ok()
            .map(|name| name.trim().to_owned())
            .filter(|name| valid_wsl_distro(name));
        let msystem = std::env::var_os("MSYSTEM").is_some();
        if !should_probe_wsl(msystem, explicit.as_deref()) {
            return fail(&crate::lang::pick(
                "cannot map to a Windows path (in Git Bash use /c/... or cygpath -w; for WSL use /mnt/c/...)",
                "无法映射到 Windows 路径（Git Bash 下请写成 /c/... 或用 cygpath -w 转换；WSL 路径请写成 /mnt/c/...）",
            ));
        }
        let first = wide
            .iter()
            .position(|&unit| unit != b'/' as u16)
            .unwrap_or(wide.len());
        let relative = &wide[first..];
        for base in wsl_bases() {
            let mut units: Vec<u16> = base.encode_utf16().collect();
            for &unit in relative {
                units.push(if unit == b'/' as u16 {
                    b'\\' as u16
                } else {
                    unit
                });
            }
            let candidate = PathBuf::from(OsString::from_wide(&units));
            if candidate.exists() {
                return Ok(mapped_from(candidate, Flavor::WslDistro, original, text));
            }
        }
        return fail(&crate::lang::pick(
            "cannot map to a Windows path (Git Bash: /c/...; WSL: /mnt/c/... or \\\\wsl.localhost\\<distro>\\...)",
            "无法映射到 Windows 路径（Git Bash 请写成 /c/...，WSL 请写成 /mnt/c/... 或 \\\\wsl.localhost\\<发行版>\\...）",
        ));
    }
    Ok(mapped_from(
        PathBuf::from(original),
        Flavor::Windows,
        original,
        text,
    ))
}

/// ASCII 前缀 + 宽字符尾部拼成 `PathBuf`，只把尾部里的 `/` 换成 `\`。
fn path_from_prefix(prefix: &str, tail: &[u16]) -> PathBuf {
    let mut units: Vec<u16> = prefix.encode_utf16().collect();
    units.extend(tail.iter().map(|&unit| {
        if unit == b'/' as u16 {
            b'\\' as u16
        } else {
            unit
        }
    }));
    PathBuf::from(OsString::from_wide(&units))
}

/// `/c/foo` 或 `c/foo` 的宽字符版本（`rest` 已去掉前导斜杠）→ `C:\foo`。
fn from_slash_drive_wide(rest: &[u16]) -> Option<PathBuf> {
    let first = *rest.first()?;
    if !(first <= 0x7f && (first as u8).is_ascii_alphabetic()) {
        return None;
    }
    if rest.len() > 1 && rest[1] != b'/' as u16 {
        return None;
    }
    let drive = (first as u8).to_ascii_uppercase() as u16;
    let mut units = Vec::with_capacity(rest.len() + 2);
    units.push(drive);
    units.push(b':' as u16);
    if rest.len() <= 1 {
        units.push(b'\\' as u16);
    } else {
        units.extend(rest[1..].iter().map(|&unit| {
            if unit == b'/' as u16 {
                b'\\' as u16
            } else {
                unit
            }
        }));
    }
    Some(PathBuf::from(OsString::from_wide(&units)))
}

fn is_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/')
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// 发行版名只允许作为 UNC 的一段：非空、不是 `.`/`..`、不含 `\ / :`。
fn valid_wsl_distro(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['\\', '/', ':'])
}

/// 裸 POSIX 路径要不要去探测 WSL：Git Bash（MSYSTEM）下默认不探测，
/// 除非用户显式给了合法的 RRM_WSL_DISTRO。
fn should_probe_wsl(msystem: bool, explicit_distro: Option<&str>) -> bool {
    explicit_distro.is_some() || !msystem
}

/// 可以尝试的 WSL 路径前缀（缓存一次），按优先级：`RRM_WSL_DISTRO`、默认发行版，
/// 以及两种 UNC 名字空间。
fn wsl_bases() -> &'static [String] {
    static BASES: OnceLock<Vec<String>> = OnceLock::new();
    BASES.get_or_init(|| {
        let mut names: Vec<String> = Vec::new();
        if let Ok(raw) = std::env::var("RRM_WSL_DISTRO") {
            let name = raw.trim();
            if valid_wsl_distro(name) {
                names.push(name.to_owned());
            } else if !name.is_empty() {
                eprintln!(
                    "{}: ignoring invalid RRM_WSL_DISTRO {:?}",
                    crate::prog(),
                    raw
                );
            }
        }
        if let Some(name) = crate::win::default_wsl_distro()
            && valid_wsl_distro(&name)
            && !names.iter().any(|known| known.eq_ignore_ascii_case(&name))
        {
            names.push(name);
        }
        let mut bases = Vec::new();
        for name in names {
            bases.push(format!(r"\\wsl.localhost\{name}\"));
            bases.push(format!(r"\\wsl$\{name}\"));
        }
        bases
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_paths_stay_windows() {
        let mapped = map(r"C:\dir\x").unwrap();
        assert_eq!(mapped.path, PathBuf::from(r"C:\dir\x"));
        assert_eq!(mapped.flavor, Flavor::Windows);
        let slash = map("C:/dir/x").unwrap();
        assert_eq!(slash.path, PathBuf::from(r"C:\dir\x"));
    }

    #[test]
    fn git_bash_paths_map_to_drives() {
        for text in ["/c/dir/x", "/C/dir/x", "/cygdrive/c/dir/x"] {
            let mapped = map(text).unwrap();
            assert_eq!(mapped.path, PathBuf::from(r"C:\dir\x"), "{text}");
            assert_eq!(mapped.flavor, Flavor::Msys, "{text}");
        }
        assert_eq!(map("/c").unwrap().path, PathBuf::from(r"C:\"));
        assert_eq!(map("/c/").unwrap().path, PathBuf::from(r"C:\"));
    }

    #[test]
    fn wsl_mount_paths_map_to_drives() {
        let mapped = map("/mnt/d/dir/x").unwrap();
        assert_eq!(mapped.path, PathBuf::from(r"D:\dir\x"));
        assert_eq!(mapped.flavor, Flavor::WslMount);
        assert_eq!(mapped.render(Path::new(r"D:\dir\x")), "/mnt/d/dir/x");
    }

    #[test]
    fn unc_and_verbatim_are_kept() {
        let unc = map(r"\\server\share\x").unwrap();
        assert_eq!(unc.path, PathBuf::from(r"\\server\share\x"));
        assert_eq!(unc.flavor, Flavor::Unc);
        let long = map(r"\\?\C:\deep\x").unwrap();
        assert_eq!(long.path, PathBuf::from(r"\\?\C:\deep\x"));
        let wsl = map(r"\\wsl.localhost\Ubuntu\home\u\x").unwrap();
        assert_eq!(wsl.flavor, Flavor::WslDistro);
    }

    #[test]
    fn relative_paths_are_left_alone() {
        assert_eq!(map("dir/x").unwrap().path, PathBuf::from("dir/x"));
        assert_eq!(map("./dir").unwrap().path, PathBuf::from("./dir"));
    }

    #[test]
    fn children_are_shown_in_the_operands_style() {
        let mapped = map("/c/dir").unwrap();
        assert_eq!(
            mapped.show(Path::new(r"C:\dir\sub\f.txt")),
            "/c/dir/sub/f.txt"
        );
        // 操作数本身按原样回显。
        assert_eq!(mapped.show(Path::new(r"C:\dir")), "/c/dir");
        let windows = map(r"C:\dir").unwrap();
        assert_eq!(
            windows.show(Path::new(r"C:\dir\sub\f.txt")),
            r"C:\dir\sub\f.txt"
        );
        assert_eq!(windows.show(Path::new(r"C:\dir")), r"C:\dir");
        assert_eq!(
            windows.show(Path::new(r"\\?\C:\dir\sub\f.txt")),
            r"C:\dir\sub\f.txt"
        );
    }

    #[test]
    fn a_bare_slash_is_not_a_windows_path() {
        for text in ["/", "//", "///"] {
            assert!(map(text).is_err(), "{text} 不该被映射");
        }
    }

    #[test]
    fn wsl_distro_validation_and_msystem_gate() {
        assert!(valid_wsl_distro("Ubuntu-22.04"));
        assert!(!valid_wsl_distro(""));
        assert!(!valid_wsl_distro("."));
        assert!(!valid_wsl_distro(".."));
        assert!(!valid_wsl_distro(r"..\.."));
        assert!(!valid_wsl_distro("a/b"));
        assert!(!valid_wsl_distro("a:b"));
        assert!(should_probe_wsl(false, None));
        assert!(!should_probe_wsl(true, None));
        assert!(should_probe_wsl(true, Some("Ubuntu")));
    }

    #[test]
    fn forward_slash_unc_and_verbatim_are_normalized() {
        let unc = map("//server/share/x").unwrap();
        assert_eq!(unc.path, PathBuf::from(r"\\server\share\x"));
        assert_eq!(unc.flavor, Flavor::Unc);
        let verbatim = map("//?/C:/x/y").unwrap();
        assert_eq!(verbatim.path, PathBuf::from(r"\\?\C:\x\y"));
        assert_eq!(verbatim.flavor, Flavor::Unc);
    }

    #[test]
    fn device_paths_are_rejected_with_a_hint() {
        for text in [r"\\.\C:\x", "//./C:/x", r"\\.\PhysicalDrive0"] {
            let err = map(text).err().unwrap_or_else(|| panic!("{text} 应被拒绝"));
            let expected = if crate::lang::zh() {
                "设备路径"
            } else {
                "device path"
            };
            assert!(err.contains(expected), "{text}: {err}");
            assert!(err.contains("\\\\?\\"), "{text}: {err}");
        }
    }

    #[test]
    fn the_original_operand_is_kept_as_an_os_string() {
        use std::os::windows::ffi::OsStringExt as _;
        let odd = OsString::from_wide(&[b'a' as u16, 0xD800]);
        let mapped = map(&odd).unwrap();
        assert_eq!(mapped.original, odd);
        assert!(mapped.display.contains('a'));
    }

    #[test]
    fn a_relative_operand_is_printed_as_typed() {
        let mapped = map("a.txt").unwrap();
        let absolute = std::path::absolute("a.txt").unwrap();
        assert_eq!(mapped.show(&absolute), "a.txt");
    }
}
