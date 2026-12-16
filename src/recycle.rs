//! 快速移入回收站：把 Arke 的 `windows/fast_recycle.rs` 核心移植过来。
//!
//! Windows 的回收站本质上是同一卷上的一次改名：
//! `D:\dir\folder` → `D:\$Recycle.Bin\<SID>\$R<6位随机><原扩展名>`，
//! 再在它旁边写一条 `$I<同样 6 位><原扩展名>` 记录（版本 2，28 + 2n 字节）。
//!
//! `IFileOperation`（资源管理器 / `SHFileOperation`）会先把整棵树逐个文件过一遍 copy engine，
//! 实时杀软再逐个扫描；而这条路径**一个文件都不打开**，代价与子树大小无关，所以 2 万个文件
//! 的文件夹是毫秒级。
//!
//! 只在“与 Windows 行为等价”时才走：本地固定 NTFS 卷、该用户回收站文件夹已存在且确属本人、
//! `$I` 布局为 v2、没有策略禁止/限额、单项不超过回收站上限、不是链接或云占位符；
//! 否则不动它，并说明原因。

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::win;

/// 写入并接受的 `$I` 记录版本（Windows 10 / 11）。
const VERSION: i64 = 2;
/// 看几条已有记录来判断这个回收站的布局。
const PROBE_RECORDS: usize = 64;
/// 超过这么多项就不逐项通知外壳，改成每个原文件夹通知一次。
const NOTIFY_ITEMS: usize = 64;

/// 一个卷上可用的回收站。
struct Drive {
    bin: PathBuf,
    /// 会话期间按住这个文件夹：检查过的是它，写进去的就是它。
    _hold: fs::File,
    /// `MaxCapacity`（MB）；`None` 表示没设上限。
    max_mb: Option<u32>,
}

enum Volume {
    Ready(Drive),
    No(String),
}

pub struct Batch {
    sid: Option<String>,
    policy: bool,
    verbose: bool,
    threads: usize,
    volumes: HashMap<PathBuf, Volume>,
    /// 每个回收站的 `$I` 布局结论，一次运行只探一次。
    layouts: HashMap<PathBuf, bool>,
    moved: Vec<(PathBuf, bool)>,
    files: u64,
    bytes: u64,
}

impl Batch {
    pub fn new(verbose: bool, threads: usize) -> Self {
        Self {
            sid: win::user_sid(),
            policy: win::policy_allows(),
            verbose,
            threads,
            volumes: HashMap::new(),
            layouts: HashMap::new(),
            moved: Vec::new(),
            files: 0,
            bytes: 0,
        }
    }

    /// 把 `path` 移进它所在卷的回收站；失败时不移动任何东西。
    /// 成功返回（文件数，字节数）。
    pub fn recycle(&mut self, path: &Path) -> Result<(u64, u64), String> {
        let Some(sid) = self.sid.as_deref() else {
            return Err(crate::lang::pick(
                "cannot read the current user's SID",
                "读不到当前用户的 SID",
            ));
        };
        if !self.policy {
            return Err(crate::lang::pick(
                "group policy disables moving files to the Recycle Bin",
                "组策略禁止把文件移入回收站",
            ));
        }
        let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
        let Some(root) = win::drive_root(&absolute) else {
            return Err(crate::lang::pick(
                "not a local drive-letter path",
                "不是带盘符的本地路径",
            ));
        };
        if !self.volumes.contains_key(&root) {
            let volume = check_volume(&root, sid, &mut self.layouts);
            self.volumes.insert(root.clone(), volume);
        }
        let drive = match self.volumes.get_mut(&root) {
            Some(Volume::Ready(drive)) => drive,
            Some(Volume::No(why)) => return Err(why.clone()),
            None => {
                return Err(crate::lang::pick("internal error", "内部错误"));
            }
        };
        let verbatim = win::verbatim(&absolute).map_err(|e| e.to_string())?;
        let (attrs, tag) = win::attribute_tag(&verbatim).map_err(|e| e.to_string())?;
        if win::is_link_tag(attrs, tag) || win::is_cloud_tag(tag) {
            return Err(crate::lang::pick(
                "link or cloud placeholder; leaving it to Explorer",
                "链接或云占位符，交给资源管理器",
            ));
        }
        let is_dir = win::is_dir(attrs);
        // 记录里要写文件夹的总大小；只看目录列表，不打开文件。超过容量上限即提前收手。
        let limit = drive
            .max_mb
            .map(|mb| u64::from(mb).saturating_mul(1024 * 1024));
        let (size, files) = if is_dir {
            win::tree_size_with_threads(&verbatim, limit, self.threads).ok_or_else(|| {
                crate::lang::pick(
                    "a subdirectory could not be listed",
                    "子树里有文件夹列不出来",
                )
            })?
        } else {
            let len = fs::symlink_metadata(&verbatim)
                .map_err(|e| e.to_string())?
                .len();
            (len, 1)
        };
        if let Some(max_mb) = drive.max_mb {
            let max = u64::from(max_mb).saturating_mul(1024 * 1024);
            if size > max {
                return Err(if crate::lang::zh() {
                    format!(
                        "大于该盘回收站上限（{max_mb} MB），Windows 会直接永久删除它；需要的话去掉 --recycle 直接永久删除"
                    )
                } else {
                    format!(
                        "larger than the Recycle Bin limit for this drive ({max_mb} MB); Windows would permanently delete it (drop --recycle to delete permanently)"
                    )
                });
            }
        }
        place(&verbatim, &drive.bin, size, &absolute, self.verbose)?;
        self.moved.push((absolute, is_dir));
        self.files += files;
        self.bytes = self.bytes.saturating_add(size);
        Ok((files, size))
    }

    /// 告诉资源管理器这些东西没了、回收站图标该变了。全部处理完之后调用一次。
    pub fn finish(&self) {
        if self.moved.is_empty() {
            return;
        }
        if self.moved.len() > NOTIFY_ITEMS {
            let mut folders: Vec<&Path> = self
                .moved
                .iter()
                .filter_map(|(path, _)| path.parent())
                .collect();
            folders.sort_unstable();
            folders.dedup();
            for folder in folders {
                win::notify_updated(folder);
            }
        } else {
            for (path, is_dir) in &self.moved {
                win::notify_removed(path, *is_dir);
            }
        }
        win::update_bin_icon();
    }
}

fn check_volume(root: &Path, sid: &str, layouts: &mut HashMap<PathBuf, bool>) -> Volume {
    if !win::fixed_ntfs(root) {
        return Volume::No(crate::lang::pick(
            "not a local fixed NTFS volume",
            "不是本地固定 NTFS 卷",
        ));
    }
    let (bin, hold) = match win::own_bin(root, sid) {
        Ok(found) => found,
        Err(why) => return Volume::No(why),
    };
    if !layout_ok(&bin, layouts) {
        return Volume::No(crate::lang::pick(
            "the Recycle Bin contains $I records of another format; leaving it to Explorer",
            "回收站里已有其他版本的 $I 记录，交给资源管理器更稳妥",
        ));
    }
    let (max_mb, nuke) = win::bin_settings(root);
    if nuke {
        return Volume::No(crate::lang::pick(
            "this drive is set to delete files immediately instead of using the Recycle Bin",
            "该盘设置了“不移动到回收站”（直接永久删除）",
        ));
    }
    Volume::Ready(Drive {
        bin,
        _hold: hold,
        max_mb,
    })
}

/// 回收站里已有的 `$I` 记录是不是都写着这里用的版本 2；空的（还没有记录）也算可以。
fn layout_ok(bin: &Path, cache: &mut HashMap<PathBuf, bool>) -> bool {
    if let Some(&known) = cache.get(bin) {
        return known;
    }
    let mut verdict = true;
    let mut seen = 0;
    match fs::read_dir(bin) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with("$I") {
                    continue;
                }
                seen += 1;
                let mut head = [0u8; 8];
                let version = fs::File::open(entry.path())
                    .and_then(|mut file| file.read_exact(&mut head))
                    .ok()
                    .map(|()| i64::from_le_bytes(head));
                if version != Some(VERSION) {
                    verdict = false;
                    break;
                }
                if seen >= PROBE_RECORDS {
                    break;
                }
            }
        }
        Err(_) => verdict = false,
    }
    // 空的回收站没有可比的记录，下次再探。
    if seen > 0 {
        cache.insert(bin.to_path_buf(), verdict);
    }
    verdict
}

/// 写 `$I` 记录，再把条目改名进回收站。任何一步失败都不留下半条记录。
/// 外层最多重试 8 次：`create_new` 撞名（其他进程同时写记录）就换一组随机名。
fn place(
    path: &Path,
    bin: &Path,
    size: u64,
    shown: &Path,
    verbose: bool,
) -> Result<PathBuf, String> {
    let ext = extension(path);
    let record = encode(VERSION, size, win::now_filetime(), &win::plain(shown));
    for _ in 0..8 {
        let Some((info, item)) = free_names(bin, &ext) else {
            return Err(crate::lang::pick(
                "could not allocate a free $R name in the Recycle Bin",
                "回收站里找不到可用的 $R 名字（连续撞名）",
            ));
        };
        // 记录必须先完整落盘，然后才可以动条目。
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info)
        {
            Ok(mut file) => {
                let written = file.write_all(&record);
                let complete = fs::symlink_metadata(&info)
                    .ok()
                    .is_some_and(|meta| meta.len() == record.len() as u64);
                if written.is_err() || !complete {
                    let _ = fs::remove_file(&info);
                    if verbose {
                        eprintln!(
                            "{}: cannot recycle {}: $I record was not written",
                            crate::prog(),
                            crate::quote(&shown.to_string_lossy())
                        );
                    }
                    return Err(crate::lang::pick(
                        "the $I record was not written",
                        "$I 记录没写成功",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                if verbose {
                    eprintln!(
                        "{}: cannot recycle {}: $I record was not written: {error}",
                        crate::prog(),
                        crate::quote(&shown.to_string_lossy())
                    );
                }
                return Err(if crate::lang::zh() {
                    format!("$I 记录没写成功: {error}")
                } else {
                    format!("the $I record was not written: {error}")
                });
            }
        }
        if let Err(error) = win::move_no_replace(path, &item) {
            let _ = fs::remove_file(&info);
            if verbose {
                eprintln!(
                    "{}: cannot recycle {}: rename into the recycle bin failed: {error}",
                    crate::prog(),
                    crate::quote(&shown.to_string_lossy())
                );
            }
            return Err(if crate::lang::zh() {
                format!("改名到回收站失败（文件可能正被占用）: {error}")
            } else {
                format!("rename into the Recycle Bin failed (file may be in use): {error}")
            });
        }
        return Ok(item);
    }
    if verbose {
        eprintln!(
            "{}: cannot recycle {}: $I name collision",
            crate::prog(),
            crate::quote(&shown.to_string_lossy())
        );
    }
    Err(crate::lang::pick(
        "$I name kept colliding (8 attempts); nothing was moved",
        "回收站里 $I 名字连续撞名（8 次），未移动文件",
    ))
}

/// 条目名里从最后一个点开始的部分（与 Windows 一致；`.gitignore` 整个保留）。
fn extension(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.rfind('.')
        .map(|at| name[at..].to_owned())
        .unwrap_or_default()
}

/// 回收站里一个没用过的 `$I` / `$R` 名字对。
fn free_names(bin: &Path, ext: &str) -> Option<(PathBuf, PathBuf)> {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos() as u64
        ^ u64::from(std::process::id()).rotate_left(32)
        ^ COUNTER
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for _ in 0..32 {
        let mut tag = String::with_capacity(6);
        for _ in 0..6 {
            // 名字只需要互不相同，不需要不可猜。
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            tag.push(char::from(CHARS[(seed % CHARS.len() as u64) as usize]));
        }
        let info = bin.join(format!("$I{tag}{ext}"));
        let item = bin.join(format!("$R{tag}{ext}"));
        if !info.exists() && !item.exists() {
            return Some((info, item));
        }
    }
    None
}

/// 版本 2 的 `$I` 记录：版本(8) 大小(8) 删除时间(8) 路径长度(4) 路径(UTF-16, 含结尾 0)。
fn encode(version: i64, size: u64, deleted: i64, path: &Path) -> Vec<u8> {
    let units: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut out = Vec::with_capacity(28 + units.len() * 2);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&deleted.to_le_bytes());
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for unit in units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rrm-recycle-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn encode_layout_matches_version2_record() {
        let path = Path::new(r"C:\a\b.txt");
        let bytes = encode(2, 1234, 0x1122_3344_5566_7788, path);
        // "C:\a\b.txt" 10 个 UTF-16 单元 + 结尾 0。
        assert_eq!(bytes.len(), 28 + 2 * 11);
        assert_eq!(i64::from_le_bytes(bytes[0..8].try_into().unwrap()), 2);
        assert_eq!(u64::from_le_bytes(bytes[8..16].try_into().unwrap()), 1234);
        assert_eq!(
            i64::from_le_bytes(bytes[16..24].try_into().unwrap()),
            0x1122_3344_5566_7788
        );
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 11);
        let mut units = Vec::new();
        let mut i = 28;
        while i + 1 < bytes.len() {
            units.push(u16::from_le_bytes([bytes[i], bytes[i + 1]]));
            i += 2;
        }
        assert_eq!(units[10], 0);
        assert_eq!(String::from_utf16(&units[..10]).unwrap(), r"C:\a\b.txt");
    }

    #[test]
    fn extension_matches_windows_rules() {
        assert_eq!(extension(Path::new(".gitignore")), ".gitignore");
        assert_eq!(extension(Path::new(r"C://dir//a.tar.gz")), ".gz");
        assert_eq!(extension(Path::new("noext")), "");
        assert_eq!(extension(Path::new("foo.")), ".");
    }

    #[test]
    fn free_names_are_unique_paired_and_keep_the_extension() {
        let dir = temp_dir("free-names");
        let mut seen = std::collections::HashSet::new();
        for _ in 0..100 {
            let (info, item) = free_names(&dir, ".txt").unwrap();
            let info_name = info.file_name().unwrap().to_string_lossy().into_owned();
            let item_name = item.file_name().unwrap().to_string_lossy().into_owned();
            assert!(info_name.starts_with("$I") && info_name.ends_with(".txt"));
            assert!(item_name.starts_with("$R") && item_name.ends_with(".txt"));
            assert_eq!(info_name[2..8], item_name[2..8], "同 tag");
            assert_eq!(info_name.len(), 2 + 6 + 4);
            assert!(seen.insert(info_name.clone()), "名字不能重复");
            // 造出这个 $I，下一次必须避开已存在名字。
            fs::write(&info, b"x").unwrap();
        }
        for name in &seen {
            let _ = fs::remove_file(dir.join(name));
        }
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn layout_ok_checks_the_record_version() {
        let dir = temp_dir("layout");
        fs::write(dir.join("$IAAAAAA.txt"), 2i64.to_le_bytes()).unwrap();
        assert!(layout_ok(&dir, &mut HashMap::new()));
        fs::write(dir.join("$IBBBBBB.txt"), 1i64.to_le_bytes()).unwrap();
        assert!(!layout_ok(&dir, &mut HashMap::new()));
        // 不足 8 字节 / 读不到按非 v2 处理。
        fs::write(dir.join("$ICCCCCC.txt"), b"short").unwrap();
        assert!(!layout_ok(&dir, &mut HashMap::new()));
        let _ = fs::remove_dir_all(&dir);
    }
}
