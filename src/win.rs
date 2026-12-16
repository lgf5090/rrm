//! Windows 层：本工具用到的 Win32 调用与最小封装。
//!
//! 没有任何第三方依赖：只声明需要的函数，静态链接 kernel32 / ntdll，advapi32 / shell32 按需加载。
//! 目录枚举用 `NtQueryDirectoryFile(FileFullDirectoryInformation)`，一次拿到名字、属性、
//! 大小与重解析 tag：删除时不需要再对每个条目 stat，也没有 `FindFirstFileExW` 的包装开销。

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE: u32 = 0x400;

const INVALID: isize = -1;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const TOKEN_QUERY: u32 = 0x8;
const TOKEN_USER: u32 = 1;
const SE_FILE_OBJECT: u32 = 1;
const OWNER_SECURITY_INFORMATION: u32 = 0x1;
const READ_CONTROL: u32 = 0x0002_0000;
const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const FILE_SHARE_DELETE: u32 = 0x0000_0004;
const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
const DELETE: u32 = 0x0001_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
/// Win32 的 `FILE_FLAG_OPEN_REPARSE_POINT` 与 NT 的 `FILE_OPEN_REPARSE_POINT` 是同一个位。
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// `NtSetInformationFile` 的信息类：`FILE_DISPOSITION_INFORMATION`（传统语义，单字节 BOOLEAN）。
const FILE_DISPOSITION_INFORMATION: u32 = 13;
/// `FILE_BASIC_INFORMATION`：句柄上读/清只读属性（不经过完整路径）。
const FILE_BASIC_INFORMATION: u32 = 4;
/// `FileDispositionInformationEx`（POSIX 语义 + 忽略只读）。
const FILE_DISPOSITION_INFORMATION_EX: u32 = 64;
const FILE_DISPOSITION_DELETE: u32 = 0x0000_0001;
const FILE_DISPOSITION_POSIX_SEMANTICS: u32 = 0x0000_0002;
const FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE: u32 = 0x0000_0010;
const STATUS_INVALID_INFO_CLASS: u32 = 0xC000_0003;
const STATUS_INVALID_PARAMETER: u32 = 0xC000_000D;
const STATUS_NOT_SUPPORTED: u32 = 0xC000_00BB;
const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;
const VOLUME_NAME_NONE: u32 = 4;
const OPEN_EXISTING: u32 = 3;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const RRF_RT_REG_DWORD: u32 = 0x10;
const HKEY_CURRENT_USER: isize = -2147483647;
const HKEY_LOCAL_MACHINE: isize = -2147483646;
const SHCNE_DELETE: i32 = 0x4;
const SHCNE_RMDIR: i32 = 0x10;
const SHCNE_UPDATEDIR: i32 = 0x1000;
const SHCNF_PATHW: u32 = 0x0005;
const THREAD_MODE_BACKGROUND_BEGIN: i32 = 0x0001_0000;
const THREAD_MODE_BACKGROUND_END: i32 = 0x0002_0000;
const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
const FILE_OPEN_FOR_BACKUP_INTENT: u32 = 0x0000_4000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_ATTRIBUTE_TAG_INFO_CLASS: u32 = 9;
/// 读取重解析点数据：`CTL_CODE(FILE_DEVICE_FILE_SYSTEM=9, 42, METHOD_BUFFERED=0, FILE_ANY_ACCESS=0)`。
const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
const STATUS_NO_MORE_FILES: i32 = 0x8000_0006u32 as i32;
const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005u32 as i32;
const STATUS_NO_SUCH_FILE: i32 = 0xC000_000F_u32 as i32;
/// name-surrogate（symlink / junction / mount point）重解析 tag 都带这一位。
const IO_REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
/// 目录 junction / 卷挂载点的重解析 tag（与目录符号链接 0xA000000C 区分）。
pub const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const NOT_FOUND_ATTRIBUTES: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FileTime {
    pub low: u32,
    pub high: u32,
}

/// `UNICODE_STRING`：长度字段是**字节数**（不含结尾 0），不是字符数。
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

/// `OBJECT_ATTRIBUTES`：把要打开的对象挂在一个已有句柄下面（`root_directory`）。
#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: isize,
    object_name: *mut UnicodeString,
    attributes: u32,
    security_descriptor: *const core::ffi::c_void,
    security_quality_of_service: *const core::ffi::c_void,
}

/// `IO_STATUS_BLOCK`：NT 调用的“第二返回值”。
#[repr(C)]
#[derive(Default)]
struct IoStatusBlock {
    status: isize,
    information: usize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileAttributesW(name: *const u16) -> u32;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetVolumeInformationW(
        root: *const u16,
        label: *mut u16,
        label_len: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs: *mut u16,
        fs_len: u32,
    ) -> i32;
    fn GetVolumeNameForVolumeMountPointW(mount: *const u16, name: *mut u16, len: u32) -> i32;
    fn GetSystemTimeAsFileTime(out: *mut FileTime);
    fn GetCurrentProcess() -> isize;
    fn GetCurrentThread() -> isize;
    fn CloseHandle(handle: isize) -> i32;
    fn LocalFree(memory: isize) -> isize;
    fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    fn GetFinalPathNameByHandleW(handle: isize, buf: *mut u16, len: u32, flags: u32) -> u32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sa: *const core::ffi::c_void,
        disposition: u32,
        flags: u32,
        template: isize,
    ) -> isize;
    fn DeviceIoControl(
        handle: isize,
        code: u32,
        inbuf: *const core::ffi::c_void,
        inlen: u32,
        outbuf: *mut core::ffi::c_void,
        outlen: u32,
        returned: *mut u32,
        overlapped: *mut core::ffi::c_void,
    ) -> i32;
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(u32) -> i32>,
        add: i32,
    ) -> i32;
    fn LoadLibraryExW(name: *const u16, file: isize, flags: u32) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const core::ffi::c_void;
    fn GetProcessTimes(
        process: isize,
        creation: *mut FileTime,
        exit: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn GetFileInformationByHandleEx(
        handle: isize,
        class: u32,
        buf: *mut core::ffi::c_void,
        len: u32,
    ) -> i32;
    fn GetVolumePathNameW(path: *const u16, out: *mut u16, len: u32) -> i32;
    #[cfg(test)]
    fn QueryDosDeviceW(device: *const u16, target: *mut u16, max: u32) -> u32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtOpenFile(
        handle: *mut isize,
        access: u32,
        attributes: *mut ObjectAttributes,
        status: *mut IoStatusBlock,
        share: u32,
        options: u32,
    ) -> i32;
    fn NtSetInformationFile(
        handle: isize,
        status: *mut IoStatusBlock,
        info: *mut core::ffi::c_void,
        len: u32,
        class: u32,
    ) -> i32;
    fn NtQueryInformationFile(
        handle: isize,
        status: *mut IoStatusBlock,
        info: *mut core::ffi::c_void,
        len: u32,
        class: u32,
    ) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
    fn NtQueryDirectoryFile(
        handle: isize,
        event: isize,
        apc: *const core::ffi::c_void,
        ctx: *const core::ffi::c_void,
        iosb: *mut IoStatusBlock,
        info: *mut core::ffi::c_void,
        len: u32,
        class: u32,
        single: u8,
        name: *mut UnicodeString,
        restart: u8,
    ) -> i32;
}

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

/// 按需从 System32 加载 DLL 并取符号地址；模块保留到进程结束。
/// advapi32 / shell32 只在回收站与注册表路径用到，按需加载可避免每次启动都静态加载它们。
fn load_system_proc(module: &str, symbol: &[u8]) -> usize {
    let name = wide_str(module);
    // SAFETY: name 以 0 结尾；LOAD_LIBRARY_SEARCH_SYSTEM32 只搜索 System32。
    unsafe {
        let handle = LoadLibraryExW(name.as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if handle == 0 {
            return 0;
        }
        GetProcAddress(handle, symbol.as_ptr()) as usize
    }
}

/// 缓存并返回按需解析的函数指针；解析失败返回 None。
macro_rules! lazy_proc {
    ($module:literal, $symbol:literal, $ty:ty) => {{
        static PROC: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let addr =
            *PROC.get_or_init(|| load_system_proc($module, concat!($symbol, "\0").as_bytes()));
        if addr == 0 {
            None
        } else {
            // SAFETY: 地址来自系统 DLL 的导出表，签名与 $ty 对应。
            Some(unsafe { std::mem::transmute::<usize, $ty>(addr) })
        }
    }};
}

type ConvertSidFn =
    unsafe extern "system" fn(sid: *mut core::ffi::c_void, out: *mut *mut u16) -> i32;
type GetSecurityInfoFn = unsafe extern "system" fn(
    handle: isize,
    object_type: u32,
    info: u32,
    owner: *mut *mut core::ffi::c_void,
    group: *mut *mut core::ffi::c_void,
    dacl: *mut *mut core::ffi::c_void,
    sacl: *mut *mut core::ffi::c_void,
    sd: *mut *mut core::ffi::c_void,
) -> u32;
type RegGetValueFn = unsafe extern "system" fn(
    hive: isize,
    subkey: *const u16,
    value: *const u16,
    flags: u32,
    kind: *mut u32,
    data: *mut core::ffi::c_void,
    len: *mut u32,
) -> i32;
type OpenProcessTokenFn = unsafe extern "system" fn(isize, u32, *mut isize) -> i32;
type GetTokenInformationFn = unsafe extern "system" fn(
    token: isize,
    class: u32,
    info: *mut core::ffi::c_void,
    len: u32,
    needed: *mut u32,
) -> i32;
type SHChangeNotifyFn =
    extern "system" fn(i32, u32, *const core::ffi::c_void, *const core::ffi::c_void);

fn open_process_token() -> Option<OpenProcessTokenFn> {
    lazy_proc!("advapi32.dll", "OpenProcessToken", OpenProcessTokenFn)
}

fn get_token_information() -> Option<GetTokenInformationFn> {
    lazy_proc!("advapi32.dll", "GetTokenInformation", GetTokenInformationFn)
}

fn convert_sid_to_string_sid_w() -> Option<ConvertSidFn> {
    lazy_proc!("advapi32.dll", "ConvertSidToStringSidW", ConvertSidFn)
}

fn get_security_info() -> Option<GetSecurityInfoFn> {
    lazy_proc!("advapi32.dll", "GetSecurityInfo", GetSecurityInfoFn)
}

fn reg_get_value_w() -> Option<RegGetValueFn> {
    lazy_proc!("advapi32.dll", "RegGetValueW", RegGetValueFn)
}

fn sh_change_notify() -> Option<SHChangeNotifyFn> {
    lazy_proc!("shell32.dll", "SHChangeNotify", SHChangeNotifyFn)
}

/// 一个目录条目：名字、属性与大小都来自目录列表本身（不对每个条目单独 stat）。
/// 只保留名字，完整路径在要删它的时候才拼出来：大文件夹里能省掉几万条路径的分配与拷贝。
pub struct Child {
    /// UTF-16 名字（不含结尾 0）：删除时直接填进 `UNICODE_STRING`，不再来回转码分配。
    /// `Arc` 让文件夹任务共享同名而不复制。
    pub name: Arc<[u16]>,
    pub attrs: u32,
    pub size: u64,
    pub kind: Kind,
    /// 重解析 tag（非重解析点为 0）；`--one-file-system` 用 MOUNT_POINT 判定跨卷挂载点。
    pub reparse_tag: u32,
}

impl Child {
    /// 需要拼路径 / 报错时才把名字转回 `OsString`（每目录少量）。
    pub fn os_name(&self) -> OsString {
        OsString::from_wide(&self.name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 真实文件夹：清空后删除。
    Dir,
    /// 文件，或指向文件的链接。
    File,
    /// junction / 目录符号链接：只删链接，绝不进入。
    DirLink,
}

/// 路径的 UTF-16 形式，带结尾 0。
pub fn wide(path: &Path) -> Vec<u16> {
    wide_str_os(path.as_os_str())
}

fn wide_str(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_str_os(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// 绝对化并加上 `\\?\` 前缀（长路径、行尾点空格、con/nul 这类名字才能操作）。
pub fn verbatim(path: &Path) -> io::Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    Ok(verbatim_absolute(&abs))
}

/// 同 [`verbatim`]，但调用方保证 `abs` 已是绝对路径（省一次 `absolute()`）。
pub fn verbatim_absolute(abs: &Path) -> PathBuf {
    let units: Vec<u16> = abs.as_os_str().encode_wide().collect();
    if units.len() >= 4 && units[..3] == [b'\\' as u16, b'\\' as u16, b'?' as u16] {
        return abs.to_path_buf();
    }
    let mut out: Vec<u16> = Vec::with_capacity(units.len() + 8);
    if units.len() >= 2 && units[..2] == [b'\\' as u16, b'\\' as u16] {
        out.extend(r"\\?\UNC\".encode_utf16());
        out.extend_from_slice(&units[2..]);
    } else {
        out.extend(r"\\?\".encode_utf16());
        out.extend_from_slice(&units);
    }
    PathBuf::from(OsString::from_wide(&out))
}

/// 去掉 `\\?\` / `\\?\UNC\` 前缀：给用户看、写进 `$I` 记录、告诉外壳程序。
pub fn plain(path: &Path) -> PathBuf {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    let prefix = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    if units.len() >= 4 && units[..4] == prefix {
        let unc = units.len() >= 8
            && (units[4..8] == [b'U' as u16, b'N' as u16, b'C' as u16, b'\\' as u16]
                || units[4..8] == [b'u' as u16, b'n' as u16, b'c' as u16, b'\\' as u16]);
        if unc {
            let mut out: Vec<u16> = vec![b'\\' as u16, b'\\' as u16];
            out.extend_from_slice(&units[8..]);
            return PathBuf::from(OsString::from_wide(&out));
        }
        return PathBuf::from(OsString::from_wide(&units[4..]));
    }
    path.to_path_buf()
}

/// `X:\`（只有盘符路径才有；共享、设备路径返回 None）。
pub fn drive_root(path: &Path) -> Option<PathBuf> {
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some(PathBuf::from(format!("{}:\\", char::from(letter))))
            }
            _ => None,
        },
        _ => None,
    }
}

/// 打开 `path`（不跟随重解析点）并返回 `GetFinalPathNameByHandleW(VOLUME_NAME_NONE)`。
/// 卷根的返回值就是 `"\"`；失败返回 None。
pub fn final_path_no_volume(path: &Path) -> Option<PathBuf> {
    let name = wide(path);
    // SAFETY: name 以 0 结尾；0 访问权限 + BACKUP_SEMANTICS 可打开目录读取属性。
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            0,
        )
    };
    if handle == INVALID {
        return None;
    }
    let mut buffer = vec![0u16; 1024];
    // SAFETY: 句柄在借用期间有效；buffer 可写且长度一同传入。
    let len = unsafe {
        GetFinalPathNameByHandleW(
            handle,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            VOLUME_NAME_NONE,
        )
    } as usize;
    // SAFETY: handle 由本函数打开，只关闭一次。
    unsafe { CloseHandle(handle) };
    if len == 0 || len >= buffer.len() {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

/// `C:\` → `\Device\HarddiskVolumeN`（仅测试用：构造 `\\?\GLOBALROOT\...` 形式的卷路径）。
#[cfg(test)]
pub fn volume_device_path(root: &Path) -> Option<String> {
    let mut device: Vec<u16> = root.as_os_str().encode_wide().collect();
    while device.last() == Some(&(b'\\' as u16)) {
        device.pop();
    }
    if device.is_empty() {
        return None;
    }
    device.push(0);
    let mut buffer = vec![0u16; 512];
    // SAFETY: device 以 0 结尾；buffer 可写且长度一同传入。
    let len = unsafe { QueryDosDeviceW(device.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) }
        as usize;
    if len == 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&buffer[..len]);
    let text = text.trim_end_matches('\0');
    (!text.is_empty()).then(|| text.to_owned())
}

/// 名字是不是 `.` 或 `..`。
fn is_dot(units: &[u16]) -> bool {
    let dot = b'.' as u16;
    match units {
        [one] => *one == dot,
        [a, b] => *a == dot && *b == dot,
        _ => false,
    }
}

/// `UNICODE_STRING.Length` 是字节数且为 `u16`；超长名字必须报错，不能截断后去开另一个前缀。
fn relative_name_len(name: &[u16]) -> io::Result<u16> {
    name.len()
        .checked_mul(2)
        .and_then(|bytes| u16::try_from(bytes).ok())
        .ok_or_else(|| io::Error::from_raw_os_error(206)) // ERROR_FILENAME_EXCED_RANGE
}

/// `FILE_FULL_DIRECTORY_INFORMATION`（class 2）：名字紧跟结构之后（偏移 68）。
/// Windows 的定义按 4 字节对齐打包（文件名字段就在 68，而不是 8 字节对齐后的 72）。
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct FullDirInfo {
    next_entry_offset: u32,
    file_index: u32,
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    end_of_file: i64,
    allocation_size: i64,
    file_attributes: u32,
    file_name_length: u32,
    ea_size: u32,
}

const _: () = assert!(std::mem::size_of::<FullDirInfo>() == 68);

/// 重解析点是不是“名字代理”（symlink / junction / mount point）：只有这种才按链接处理。
/// OneDrive、WOF、ProjFS 等数据/占位重解析点照常当文件或目录。
pub fn is_link_tag(attrs: u32, tag: u32) -> bool {
    attrs & ATTR_REPARSE != 0 && tag & IO_REPARSE_TAG_NAME_SURROGATE != 0
}

/// OneDrive 等云占位符重解析 tag 家族（`IO_REPARSE_TAG_CLOUD*`，高 16 位 0x9000）。
pub fn is_cloud_tag(tag: u32) -> bool {
    (tag & 0xFFFF_0000) == 0x9000_0000
}

/// 一次拿到条目的属性与重解析 tag（不跟随链接）。非重解析点 tag 为 0。
pub fn attribute_tag(path: &Path) -> io::Result<(u32, u32)> {
    crate::stats::bump(crate::stats::OPEN_FULL);
    let name = wide(path);
    // SAFETY: name 以 0 结尾。只要属性 + 重解析 tag，不需要读写数据。
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            0,
        )
    };
    if handle == INVALID {
        return Err(io::Error::last_os_error());
    }
    let mut info = [0u32; 2];
    // SAFETY: handle 有效且在本函数内关闭；info 可写，长度 8 == FILE_ATTRIBUTE_TAG_INFO。
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FILE_ATTRIBUTE_TAG_INFO_CLASS,
            info.as_mut_ptr().cast(),
            std::mem::size_of::<[u32; 2]>() as u32,
        )
    };
    // SAFETY: handle 由本函数打开，只关闭一次。
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let attrs = info[0];
    let tag = if attrs & ATTR_REPARSE != 0 {
        info[1]
    } else {
        0
    };
    Ok((attrs, tag))
}

/// 一个已经打开的顶层条目：同一个句柄既用于判型（属性/重解析 tag），也可直接标记删除。
/// 用于没有交互询问的顶层文件/链接，避免“查属性开一次、删除再开一次”。
pub struct Entry {
    handle: isize,
    pub attrs: u32,
    pub tag: u32,
}

impl Entry {
    /// 打开 `path`（不跟随最终重解析点）。`delete` 为真时申请 DELETE 权限并可用于删除；
    /// 仅判型时可传 false（用于权限不足的降级路径）。
    pub fn open(path: &Path, delete: bool) -> io::Result<Self> {
        crate::stats::bump(crate::stats::OPEN_FULL);
        let name = wide(path);
        let access = FILE_READ_ATTRIBUTES | SYNCHRONIZE | if delete { DELETE } else { 0 };
        // SAFETY: name 以 0 结尾；share 全开；BACKUP_SEMANTICS 用于打开目录句柄，
        // OPEN_REPARSE_POINT 确保拿到的是链接本身。
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                0,
            )
        };
        if handle == INVALID {
            return Err(io::Error::last_os_error());
        }
        let mut info = [0u32; 2];
        // SAFETY: handle 有效；info 8 字节 == FILE_ATTRIBUTE_TAG_INFO。
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FILE_ATTRIBUTE_TAG_INFO_CLASS,
                info.as_mut_ptr().cast(),
                std::mem::size_of::<[u32; 2]>() as u32,
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: handle 由本函数打开，只关闭一次。
            unsafe { CloseHandle(handle) };
            return Err(error);
        }
        let attrs = info[0];
        let tag = if attrs & ATTR_REPARSE != 0 {
            info[1]
        } else {
            0
        };
        Ok(Self { handle, attrs, tag })
    }

    /// 标记删除并关闭最后一个引用（POSIX 语义 + 忽略只读）。
    pub fn delete(self) -> io::Result<()> {
        let mut status = IoStatusBlock::default();
        mark_delete(self.handle, &mut status)
        // self 在此之后 Drop，关闭句柄。
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        // SAFETY: handle 由本类型持有，只关闭一次。
        unsafe { CloseHandle(self.handle) };
    }
}

/// 一个打开的目录句柄，用来按名字删它里面的条目、列它、打开子目录。关闭时自动 `CloseHandle`。
pub struct Dir(isize);

impl Dir {
    /// 删掉这个目录里的一个普通文件或文件链接。只删链接本身，不碰它指向的东西。
    pub fn remove_file(&self, name: &[u16]) -> io::Result<()> {
        // FILE_OPEN_REPARSE_POINT：链接只删链接本身，不碰它指向的东西。
        let handle = Self::nt_open_relative(
            self.0,
            name,
            DELETE,
            FILE_NON_DIRECTORY_FILE | FILE_FLAG_OPEN_REPARSE_POINT,
        )?;
        let mut status = IoStatusBlock::default();
        let mut marked = mark_delete(handle, &mut status);
        if let Err(error) = &marked
            && (error.kind() == io::ErrorKind::PermissionDenied
                || matches!(error.raw_os_error(), Some(50 | 87)))
        {
            // 老文件系统（Ex 不支持 + 传统语义拒绝只读）在同一句柄上清只读再试，
            // 不再退回完整路径（避免祖先被换成链接时跟随）。
            match clear_readonly_handle(handle) {
                Ok(true) => {
                    status = IoStatusBlock::default();
                    marked = mark_delete(handle, &mut status);
                }
                Ok(false) => {}
                Err(clear_error) => marked = Err(clear_error),
            }
        }
        // SAFETY: handle 由本函数打开，只关闭一次。
        unsafe { CloseHandle(handle) };
        marked
    }

    /// 从 `root` 目录句柄下按“最后一段名字”开一个对象。
    fn nt_open_relative(root: isize, name: &[u16], access: u32, options: u32) -> io::Result<isize> {
        crate::stats::bump(crate::stats::OPEN_REL);
        let bytes = relative_name_len(name)?;
        let mut text = UnicodeString {
            length: bytes,
            maximum_length: bytes,
            // NtOpenFile 只读这个名字缓冲，不会写它。
            buffer: name.as_ptr() as *mut u16,
        };
        let mut attributes = ObjectAttributes {
            length: std::mem::size_of::<ObjectAttributes>() as u32,
            root_directory: root,
            object_name: &mut text,
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor: ptr::null(),
            security_quality_of_service: ptr::null(),
        };
        let mut status = IoStatusBlock::default();
        let mut handle: isize = 0;
        // SAFETY: 名字缓冲与两个结构在调用期间存活；handle 是合法出参。
        let opened = unsafe {
            NtOpenFile(
                &mut handle,
                access,
                &mut attributes,
                &mut status,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                options,
            )
        };
        if opened < 0 {
            Err(nt_error(opened))
        } else {
            Ok(handle)
        }
    }

    /// 打开子目录（`FILE_OPEN_REPARSE_POINT`：若已被换成链接，打开的是链接本身，
    /// 调用方用 [`Dir::is_name_surrogate`] 复核后按链接处理）。
    pub fn open_child_dir(&self, name: &[u16]) -> io::Result<Dir> {
        let handle = Self::nt_open_relative(
            self.0,
            name,
            DELETE | FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_DIRECTORY_FILE
                | FILE_SYNCHRONOUS_IO_NONALERT
                | FILE_FLAG_OPEN_REPARSE_POINT
                | FILE_OPEN_FOR_BACKUP_INTENT,
        )?;
        Ok(Dir(handle))
    }

    /// 只读打开子目录，仅用于枚举/统计大小（回收站统计不需要 DELETE 权限，
    /// 也不应让其他进程因缺少共享删除而冲突）。
    pub fn open_child_dir_readonly(&self, name: &[u16]) -> io::Result<Dir> {
        let handle = Self::nt_open_relative(
            self.0,
            name,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_FLAG_OPEN_REPARSE_POINT,
        )?;
        Ok(Dir(handle))
    }

    /// 这个句柄指向的是不是 name-surrogate 链接（junction / 目录 symlink）。
    pub fn is_name_surrogate(&self) -> io::Result<bool> {
        let mut info = [0u32; 2];
        // SAFETY: self.0 是有效目录句柄；info 可写，长度 8 == FILE_ATTRIBUTE_TAG_INFO。
        let ok = unsafe {
            GetFileInformationByHandleEx(
                self.0,
                FILE_ATTRIBUTE_TAG_INFO_CLASS,
                info.as_mut_ptr().cast(),
                std::mem::size_of::<[u32; 2]>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(is_link_tag(info[0], info[1]))
    }

    /// 删掉这个目录里的一个目录链接（junction / symlink）：只删链接本身。
    pub fn remove_dir_link(&self, name: &[u16]) -> io::Result<()> {
        let handle = Self::nt_open_relative(
            self.0,
            name,
            DELETE | SYNCHRONIZE,
            FILE_DIRECTORY_FILE
                | FILE_SYNCHRONOUS_IO_NONALERT
                | FILE_FLAG_OPEN_REPARSE_POINT
                | FILE_OPEN_FOR_BACKUP_INTENT,
        )?;
        let mut status = IoStatusBlock::default();
        let marked = mark_delete(handle, &mut status);
        // SAFETY: handle 由本函数打开，只关闭一次。
        unsafe { CloseHandle(handle) };
        marked
    }

    /// 删掉这个目录本身（调用方必须确保这是最后一个句柄）。
    pub fn delete(self) -> io::Result<()> {
        let mut status = IoStatusBlock::default();
        mark_delete(self.0, &mut status)
        // self 在此之后 Drop，关闭最后一个句柄，POSIX 语义下目录随即消失。
    }

    /// 列出这个目录里的条目（不跟随链接）。空目录返回空列表。
    ///
    /// 64 KiB 枚举缓冲按线程复用：每个目录都分配并清零一次是目录密集树的主要
    /// 用户态固定开销（数千目录就是数百 MiB 的清零写入）。
    pub fn list(&self) -> io::Result<Vec<Child>> {
        self.list_with_buffer()
    }

    fn list_with_buffer(&self) -> io::Result<Vec<Child>> {
        let mut out = Vec::new();
        self.for_each_entry(|kind, attrs, size, tag, units| {
            out.push(Child {
                name: Arc::from(units),
                attrs,
                size,
                kind,
                reparse_tag: tag,
            });
            true
        })?;
        Ok(out)
    }

    /// 逐条枚举原始信息但不物化 `Child`/名字：`visit` 返回 false 立即停止。
    /// 用于统计大小等只需要属性/大小的遍历，文件夹名字才按需复制。
    fn for_each_entry(
        &self,
        mut visit: impl FnMut(Kind, u32, u64, u32, &[u16]) -> bool,
    ) -> io::Result<()> {
        thread_local! {
            static LIST_BUFFER: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
        }
        LIST_BUFFER.with(|cell| {
            let mut buffer = cell.borrow_mut();
            if buffer.len() < 8192 {
                buffer.resize(8192, 0);
            }
            self.scan_entries(&mut buffer, &mut visit)
        })
    }

    fn scan_entries(&self, buffer: &mut [u64], visit: &mut EntryVisitor<'_>) -> io::Result<()> {
        let buffer_bytes = (buffer.len() * 8) as u32;
        let mut restart = 1u8;
        loop {
            crate::stats::bump(crate::stats::LIST_CALLS);
            let mut status = IoStatusBlock::default();
            // SAFETY: self.0 有效；buffer 可写且长度正确；restart 首轮 1，之后 0。
            let result = unsafe {
                NtQueryDirectoryFile(
                    self.0,
                    0,
                    ptr::null(),
                    ptr::null(),
                    &mut status,
                    buffer.as_mut_ptr().cast(),
                    buffer_bytes,
                    2,
                    0,
                    ptr::null_mut(),
                    restart,
                )
            };
            restart = 0;
            if result == STATUS_NO_MORE_FILES || result == STATUS_NO_SUCH_FILE {
                break;
            }
            if result < 0 && result != STATUS_BUFFER_OVERFLOW {
                return Err(nt_error(result));
            }
            let used = status.information;
            if used == 0 {
                break;
            }
            let base = buffer.as_ptr().cast::<u8>();
            let mut offset = 0usize;
            while offset + std::mem::size_of::<FullDirInfo>() <= used {
                // SAFETY: offset + 结构大小 <= used <= 缓冲区大小；read_unaligned 不要求对齐。
                let info = unsafe { ptr::read_unaligned(base.add(offset).cast::<FullDirInfo>()) };
                let name_len = (info.file_name_length / 2) as usize;
                let name_start = offset + std::mem::size_of::<FullDirInfo>();
                if name_start + name_len * 2 > used {
                    break;
                }
                // SAFETY: 名字在已写入的缓冲区内，按 u16 对齐（68 是 2 的倍数）。
                let units = unsafe {
                    std::slice::from_raw_parts(base.add(name_start).cast::<u16>(), name_len)
                };
                if !units.is_empty() && !is_dot(units) {
                    let attrs = info.file_attributes;
                    let is_dir = attrs & ATTR_DIRECTORY != 0;
                    let kind = match (is_link_tag(attrs, info.ea_size), is_dir) {
                        (true, true) => Kind::DirLink,
                        (_, true) => Kind::Dir,
                        _ => Kind::File,
                    };
                    let tag = if attrs & ATTR_REPARSE != 0 {
                        info.ea_size
                    } else {
                        0
                    };
                    if !visit(kind, attrs, info.end_of_file as u64, tag, units) {
                        return Ok(());
                    }
                }
                let step = info.next_entry_offset as usize;
                if step == 0 {
                    break;
                }
                offset += step;
            }
            // NtQueryDirectoryFile 返回 STATUS_SUCCESS 只表示这一批取到了条目，
            // 目录没读完时要继续调用，直到 STATUS_NO_MORE_FILES。
        }
        Ok(())
    }
}

#[repr(C)]
struct DispositionEx {
    flags: u32,
}

/// `FILE_BASIC_INFORMATION`（x64 40 字节：4 个 LARGE_INTEGER 时间 + ULONG 属性 + 4 字节填充）。
#[repr(C)]
#[derive(Default)]
struct FileBasicInfo {
    creation: i64,
    last_access: i64,
    last_write: i64,
    change: i64,
    attributes: u32,
    _padding: u32,
}

/// 通过已打开的句柄清掉只读属性；返回是否确实清掉了（原本不是只读则 false）。
/// 只用于相对删除失败后的原地重试，绝不重新解析完整路径。
fn clear_readonly_handle(handle: isize) -> io::Result<bool> {
    let mut status = IoStatusBlock::default();
    let mut info = FileBasicInfo::default();
    // SAFETY: handle 有效；info 可写且长度为结构大小。
    let queried = unsafe {
        NtQueryInformationFile(
            handle,
            &mut status,
            (&mut info as *mut FileBasicInfo).cast(),
            std::mem::size_of::<FileBasicInfo>() as u32,
            FILE_BASIC_INFORMATION,
        )
    };
    if queried < 0 {
        return Err(nt_error(queried));
    }
    if info.attributes & ATTR_READONLY == 0 {
        return Ok(false);
    }
    info.attributes &= !ATTR_READONLY;
    let mut status = IoStatusBlock::default();
    // SAFETY: handle 有效；info 在调用期间存活，长度就是结构大小。
    let updated = unsafe {
        NtSetInformationFile(
            handle,
            &mut status,
            (&mut info as *mut FileBasicInfo).cast(),
            std::mem::size_of::<FileBasicInfo>() as u32,
            FILE_BASIC_INFORMATION,
        )
    };
    if updated < 0 {
        Err(nt_error(updated))
    } else {
        Ok(true)
    }
}

/// 给打开的句柄设置删除标记：优先 `FileDispositionInformationEx`（POSIX 语义：名字立即消失，
/// 不会因别人还以 `FILE_SHARE_DELETE` 打开着而拖住父目录；并忽略只读属性，省掉清属性回退）。
/// 不支持 Ex 的老系统 / FAT / exFAT 退回 class 13 传统语义。
fn mark_delete(handle: isize, status: &mut IoStatusBlock) -> io::Result<()> {
    crate::stats::bump(crate::stats::SET_DISP);
    let mut ex = DispositionEx {
        flags: FILE_DISPOSITION_DELETE
            | FILE_DISPOSITION_POSIX_SEMANTICS
            | FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE,
    };
    // SAFETY: handle 刚打开且有效；status 是合法出参；ex 在调用期间存活，长度就是结构大小。
    let marked = unsafe {
        NtSetInformationFile(
            handle,
            status,
            (&mut ex as *mut DispositionEx).cast(),
            std::mem::size_of::<DispositionEx>() as u32,
            FILE_DISPOSITION_INFORMATION_EX,
        )
    };
    if marked >= 0 {
        return Ok(());
    }
    if matches!(
        marked as u32,
        STATUS_INVALID_INFO_CLASS | STATUS_INVALID_PARAMETER | STATUS_NOT_SUPPORTED
    ) {
        let mut delete = 1u8;
        // SAFETY: handle 有效；缓冲区是一个 BOOLEAN，长度 1。
        let legacy = unsafe {
            NtSetInformationFile(
                handle,
                status,
                (&mut delete as *mut u8).cast(),
                1,
                FILE_DISPOSITION_INFORMATION,
            )
        };
        if legacy >= 0 {
            return Ok(());
        }
        return Err(nt_error(legacy));
    }
    Err(nt_error(marked))
}

impl Drop for Dir {
    fn drop(&mut self) {
        // SAFETY: 句柄由本类型持有，只关闭一次。
        unsafe { CloseHandle(self.0) };
    }
}

/// 按完整路径打开目录（顶层 / 顺序引擎用）。优先要 `DELETE` 权，好让最后能直接 `delete()`；
/// 权限不足（ACCESS_DENIED）时退回只读遍历的句柄，删除目录时会以 Permission denied 上报。
pub fn open_dir_handle(path: &Path) -> io::Result<Dir> {
    crate::stats::bump(crate::stats::OPEN_FULL);
    let name = wide(path);
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    // SAFETY: name 以 0 结尾。
    let mut handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            DELETE | FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            share,
            ptr::null(),
            OPEN_EXISTING,
            flags,
            0,
        )
    };
    if handle == INVALID {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(5) {
            return Err(error);
        }
        // SAFETY: 同上，只是少了 DELETE 权；只读遍历仍可用，删目录会失败并上报。
        crate::stats::bump(crate::stats::OPEN_FULL);
        handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                share,
                ptr::null(),
                OPEN_EXISTING,
                flags,
                0,
            )
        };
        if handle == INVALID {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(Dir(handle))
}

/// 打开递归起点目录，并确认它不是竞态替换出来的链接（不跟随、不递归进去）。
pub fn open_top_dir(path: &Path) -> io::Result<Dir> {
    let dir = open_dir_handle(path)?;
    if dir.is_name_surrogate()? {
        return Err(io::Error::other("path is a link, refusing to descend"));
    }
    Ok(dir)
}

/// NTSTATUS → `io::Error`：换算成 Win32 错误码，和 `DeleteFileW` 报的是同一套。
fn nt_error(status: i32) -> io::Error {
    // SAFETY: 纯函数，任何 NTSTATUS 都能换算。
    let code = unsafe { RtlNtStatusToDosError(status) };
    if status == 0xC000_0056u32 as i32 || code == 303 {
        crate::stats::bump(crate::stats::DELETE_PENDING);
    }
    if status == STATUS_NO_SUCH_FILE || code == 2 || code == 3 {
        crate::stats::bump(crate::stats::NOT_FOUND);
    }
    io::Error::from_raw_os_error(code as i32)
}

/// 一个条目的属性；不跟随链接。
pub fn attributes(path: &Path) -> io::Result<u32> {
    let name = wide(path);
    // SAFETY: name 以 0 结尾。
    let attrs = unsafe { GetFileAttributesW(name.as_ptr()) };
    if attrs == NOT_FOUND_ATTRIBUTES {
        Err(io::Error::last_os_error())
    } else {
        Ok(attrs)
    }
}

type PendingDir = (Arc<Dir>, Option<Box<[u16]>>);
type EntryVisitor<'a> = dyn FnMut(Kind, u32, u64, u32, &[u16]) -> bool + 'a;

struct TreeSizeState {
    /// (父目录句柄, 子目录名)：弹出时才只读打开子目录，句柄数随深度/在途父目录受控。
    pending: Vec<PendingDir>,
    active: usize,
    waiters: usize,
}

struct TreeSizeShared {
    state: Mutex<TreeSizeState>,
    ready: Condvar,
    bytes: AtomicU64,
    files: AtomicU64,
    stop: AtomicBool,
    failed: AtomicBool,
    limit: Option<u64>,
}

/// 子树里文件的总字节数与个数（只看目录列表，不打开文件；不跟随链接）。
/// `limit` 给定时，累计字节一旦超过它就提前返回（回收站容量检查不必扫完整棵树）。
#[cfg(test)]
pub fn tree_size(dir: &Path, limit: Option<u64>) -> Option<(u64, u64)> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    tree_size_with_threads(dir, limit, threads)
}

/// 同 [`tree_size`]，可指定并行线程上限（`-j 1` 时完全单线程）。
pub fn tree_size_with_threads(
    dir: &Path,
    limit: Option<u64>,
    threads: usize,
) -> Option<(u64, u64)> {
    let root = Arc::new(open_dir_handle(dir).ok()?);
    let workers = threads.clamp(1, 32);
    if workers <= 1 {
        return tree_size_sequential(root, limit);
    }
    let shared = TreeSizeShared {
        state: Mutex::new(TreeSizeState {
            pending: vec![(Arc::clone(&root), None)],
            active: 0,
            waiters: 0,
        }),
        ready: Condvar::new(),
        bytes: AtomicU64::new(0),
        files: AtomicU64::new(0),
        stop: AtomicBool::new(false),
        failed: AtomicBool::new(false),
        limit,
    };
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let shared = &shared;
            scope.spawn(move || tree_size_worker(shared));
        }
    });
    if shared.failed.load(Ordering::Relaxed) || cancel_flag().load(Ordering::Relaxed) {
        return None;
    }
    Some((
        shared.bytes.load(Ordering::Relaxed),
        shared.files.load(Ordering::Relaxed),
    ))
}

fn tree_size_worker(shared: &TreeSizeShared) {
    loop {
        let (parent, name) = {
            let mut state = shared.state.lock().unwrap();
            loop {
                if shared.stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(item) = state.pending.pop() {
                    state.active += 1;
                    break item;
                }
                if state.active == 0 {
                    return;
                }
                state.waiters += 1;
                state = shared.ready.wait(state).unwrap();
                state.waiters -= 1;
            }
        };
        let current = match name {
            Some(name) => match parent.open_child_dir_readonly(&name) {
                Ok(dir) => Arc::new(dir),
                Err(_) => {
                    shared.failed.store(true, Ordering::Relaxed);
                    shared.stop.store(true, Ordering::Relaxed);
                    let mut state = shared.state.lock().unwrap();
                    state.active -= 1;
                    shared.ready.notify_all();
                    return;
                }
            },
            None => parent,
        };
        let mut children: Vec<Box<[u16]>> = Vec::new();
        let scanned = current.for_each_entry(|kind, attrs, size, _tag, units| {
            if shared.stop.load(Ordering::Relaxed) {
                return false;
            }
            if cancel_flag().load(Ordering::Relaxed) {
                shared.stop.store(true, Ordering::Relaxed);
                return false;
            }
            match kind {
                Kind::Dir => {
                    children.push(units.to_vec().into_boxed_slice());
                    true
                }
                Kind::DirLink => true,
                Kind::File => {
                    if attrs & ATTR_REPARSE == 0 {
                        shared.files.fetch_add(1, Ordering::Relaxed);
                        let total = shared
                            .bytes
                            .fetch_add(size, Ordering::Relaxed)
                            .saturating_add(size);
                        if shared.limit.is_some_and(|max| total > max) {
                            shared.stop.store(true, Ordering::Relaxed);
                            return false;
                        }
                    }
                    true
                }
            }
        });
        if scanned.is_err() {
            shared.failed.store(true, Ordering::Relaxed);
            shared.stop.store(true, Ordering::Relaxed);
        }
        let stopping = shared.stop.load(Ordering::Relaxed);
        let pushed = if stopping { 0 } else { children.len() };
        let mut state = shared.state.lock().unwrap();
        if !stopping {
            for name in children {
                state.pending.push((Arc::clone(&current), Some(name)));
            }
        }
        state.active -= 1;
        let done = state.active == 0 && state.pending.is_empty();
        if stopping || done {
            shared.ready.notify_all();
        } else if pushed > 0 && state.waiters > 0 {
            let wake = pushed.min(state.waiters);
            drop(state);
            for _ in 0..wake {
                shared.ready.notify_one();
            }
        }
    }
}

fn tree_size_sequential(root: Arc<Dir>, limit: Option<u64>) -> Option<(u64, u64)> {
    let mut bytes = 0u64;
    let mut files = 0u64;
    let mut pending: Vec<PendingDir> = vec![(root, None)];
    while let Some((parent, name)) = pending.pop() {
        if cancel_flag().load(Ordering::Relaxed) {
            return None;
        }
        let current = match name {
            Some(name) => Arc::new(parent.open_child_dir_readonly(&name).ok()?),
            None => parent,
        };
        let mut stopped = false;
        current
            .for_each_entry(|kind, attrs, size, _tag, units| {
                if cancel_flag().load(Ordering::Relaxed) {
                    stopped = true;
                    return false;
                }
                match kind {
                    Kind::Dir => {
                        pending.push((
                            Arc::clone(&current),
                            Some(units.to_vec().into_boxed_slice()),
                        ));
                        true
                    }
                    Kind::DirLink => true,
                    Kind::File => {
                        if attrs & ATTR_REPARSE == 0 {
                            bytes = bytes.saturating_add(size);
                            files += 1;
                            if limit.is_some_and(|max| bytes > max) {
                                stopped = true;
                                return false;
                            }
                        }
                        true
                    }
                }
            })
            .ok()?;
        if cancel_flag().load(Ordering::Relaxed) {
            return None;
        }
        if stopped {
            return Some((bytes, files));
        }
    }
    Some((bytes, files))
}

pub fn is_dir(attrs: u32) -> bool {
    attrs & ATTR_DIRECTORY != 0
}

/// 重命名，绝不覆盖目标，也绝不跨卷复制。
pub fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let from = wide(from);
    let to = wide(to);
    // SAFETY: 两个字符串都以 0 结尾，且在调用期间存活；flags 0 表示不替换已存在的目标。
    let ok = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn drive_type(root: &Path) -> u32 {
    let root = wide(root);
    // SAFETY: root 以 0 结尾。
    unsafe { GetDriveTypeW(root.as_ptr()) }
}

fn fixed(root: &Path) -> bool {
    drive_type(root) == DRIVE_FIXED
}

/// 路径是否位于高延迟远程卷：UNC（含 `\\?\UNC\`、`\\wsl.localhost\`）或映射的网络盘。
/// 这些卷上小目录也值得并行，`PARALLEL_MIN` 会随之调低。
pub fn is_remote_path(path: &Path) -> bool {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.len() >= 8
        && units[..4] == [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]
        && units[4..8]
            .iter()
            .zip(r"UNC\".encode_utf16())
            .all(|(a, b)| (*a as u8).eq_ignore_ascii_case(&(b as u8)))
    {
        return true;
    }
    // `\\server\share\...`（不含 `\\?\` 与 `\\.\` 命名空间）。
    if units.len() >= 2
        && units[0] == b'\\' as u16
        && units[1] == b'\\' as u16
        && !(units.len() >= 4
            && (units[2] == b'?' as u16 || units[2] == b'.' as u16)
            && units[3] == b'\\' as u16)
    {
        return true;
    }
    drive_root(path).is_some_and(|root| drive_type(&root) == DRIVE_REMOTE)
}

/// 本地固定卷且格式为 NTFS。
pub fn fixed_ntfs(root: &Path) -> bool {
    if !fixed(root) {
        return false;
    }
    let root = wide(root);
    let mut fs_name = [0u16; 32];
    // SAFETY: root 以 0 结尾；fs_name 是可写出参，长度一同传入。
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    ok != 0
        && String::from_utf16_lossy(&fs_name)
            .trim_end_matches('\0')
            .eq_ignore_ascii_case("NTFS")
}

/// `\\?\Volume{GUID}\`。
fn volume_name(root: &Path) -> Option<String> {
    let root = wide(root);
    let mut name = [0u16; 64];
    // SAFETY: root 以 0 结尾；name 是可写出参，长度一同传入。
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
    };
    (ok != 0).then(|| {
        String::from_utf16_lossy(&name)
            .trim_end_matches('\0')
            .to_owned()
    })
}

/// `path` 所在的卷挂载点路径（`GetVolumePathNameW`，如 `C://` 或 `C://mnt//`）。
/// 用于 `--preserve-root=all`：目录与它的父目录返回值不同 ⇒ 它是挂载点。
pub fn volume_path_name(path: &Path) -> Option<String> {
    let name = wide(path);
    let mut buffer = vec![0u16; 512];
    // SAFETY: name 以 0 结尾；buffer 可写且长度正确。
    let ok = unsafe { GetVolumePathNameW(name.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
    if ok == 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// `path` 所在卷的 GUID 名（用于 `--one-file-system` 记录起始卷）。
pub fn volume_name_of_root(path: &Path) -> Option<String> {
    let root = drive_root(path)?;
    volume_name(&root)
}

/// 目录挂载点 `link` 指向的卷 GUID 名（`\\?\Volume{...}\`）。
///
/// 直接读重解析数据（`FSCTL_GET_REPARSE_POINT`）：`GetVolumeNameForVolumeMountPointW`
/// 只认真正的卷挂载点，对普通目录 junction 一律返回 ERROR_INVALID_PARAMETER，
/// 无法区分同卷与跨卷链接。重解析数据里的 SubstituteName 是 `\??\C:\...` 或
/// `\??\Volume{...}\...`，据此解析目标卷；悬空 junction 也能读到。
fn mount_target_volume(link: &Path) -> Option<String> {
    // 优先保留 verbatim 形式（长路径/行尾点空格），再退回普通路径。
    let raw = link.to_string_lossy().into_owned();
    let plain_path = plain(link);
    let plain_text = plain_path.to_string_lossy().into_owned();
    let mut candidates: Vec<String> = Vec::new();
    if raw.starts_with(r"\\?\") {
        candidates.push(raw);
    }
    candidates.push(plain_text);
    for text in candidates {
        if let Some(volume) = reparse_mount_target_volume(&text) {
            return Some(volume);
        }
    }
    None
}

/// 打开 `text` 本身（不跟随重解析点），读它的挂载点重解析数据并解析目标卷。
fn reparse_mount_target_volume(text: &str) -> Option<String> {
    let name = wide_str(text);
    // SAFETY: name 以 0 结尾；BACKUP_SEMANTICS 用于打开目录句柄，OPEN_REPARSE_POINT 拿链接本身。
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            0,
        )
    };
    if handle == INVALID {
        return None;
    }
    // 16 KiB、8 字节对齐的输出缓冲（METHOD_BUFFERED 由系统拷贝，对齐只是保险）。
    let mut buffer = vec![0u64; 2048];
    let mut returned = 0u32;
    // SAFETY: handle 有效；输出缓冲长度以字节计（2048 * 8）。
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_GET_REPARSE_POINT,
            ptr::null(),
            0,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    // SAFETY: handle 由本函数打开，只关闭一次。
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return None;
    }
    // SAFETY: 成功时内核写入不超过缓冲容量，`returned` 是实际字节数。
    let bytes =
        unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), returned as usize) };
    mount_target_volume_from_reparse(bytes)
}

/// 从 `MOUNT_POINT` 重解析缓冲里取出 SubstituteName 并换算成目标卷 GUID 名。
///
/// 布局：8 字节头（tag + data length + reserved）、4 个 u16（sub/print 偏移与长度）、
/// 随后从偏移 16 开始是 PathBuffer（挂载点结构没有 Flags 字段）。
fn mount_target_volume_from_reparse(data: &[u8]) -> Option<String> {
    if data.len() < 16 {
        return None;
    }
    let tag = u32::from_le_bytes(data[0..4].try_into().ok()?);
    if tag != IO_REPARSE_TAG_MOUNT_POINT {
        return None;
    }
    let data_len = u16::from_le_bytes([data[4], data[5]]) as usize;
    let valid_end = 8usize.checked_add(data_len)?.min(data.len());
    let sub_off = u16::from_le_bytes([data[8], data[9]]) as usize;
    let sub_len = u16::from_le_bytes([data[10], data[11]]) as usize;
    const PATH_BUFFER: usize = 16;
    if sub_len == 0 || sub_len & 1 != 0 {
        return None;
    }
    let start = PATH_BUFFER.checked_add(sub_off)?;
    let end = start.checked_add(sub_len)?;
    if end > valid_end {
        return None;
    }
    let units: Vec<u16> = (start..end)
        .step_by(2)
        .map(|at| u16::from_le_bytes([data[at], data[at + 1]]))
        .collect();
    let substitute = String::from_utf16_lossy(&units);
    volume_of_mount_substitute(&substitute)
}

/// `\??\C:\x` / `\??\Volume{GUID}\x` 这样的替代名 → 目标卷 GUID 名。
fn volume_of_mount_substitute(name: &str) -> Option<String> {
    let trimmed = name
        .strip_prefix(r"\??\")
        .or_else(|| name.strip_prefix(r"\\?\"))
        .unwrap_or(name);
    if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Volume{"))
    {
        let close = trimmed.find('}')?;
        let mut root = format!(r"\\?\{}", &trimmed[..=close]);
        root.push('\\');
        return Some(root);
    }
    // `X:\...`：拿盘符根卷的 GUID 名做比较。
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let root = format!("{}:\\", bytes[0] as char);
        return volume_name(Path::new(&root));
    }
    None
}

/// `link` 是 MOUNT_POINT 且指向与起始卷不同的卷时返回 true（`--one-file-system` 跳过它）。
/// 目录 symlink 不在此列；起始卷或目标卷解析失败时按跨卷处理（fail-closed：宁可跳过并提示，
/// 也不在 `--one-file-system` 下静默删掉无法确认归属的挂载点）。
pub fn is_other_volume_mount(link: &Path, tag: u32, root_volume: Option<&str>) -> bool {
    if tag != IO_REPARSE_TAG_MOUNT_POINT {
        return false;
    }
    let Some(root) = root_volume else {
        // 起始卷取不到（如 UNC 根）：无法证明同卷，按跨卷跳过。
        return true;
    };
    match mount_target_volume(link) {
        Some(target) => !target.eq_ignore_ascii_case(root),
        None => true,
    }
}

/// 每个卷的寻道代价（`Some(true)`=机械盘，`Some(false)`=SSD，`None`=未知/读不到）。
/// 只问一次，硬件属性在进程内不变。
static SEEK_PENALTY_CACHE: Mutex<Vec<(String, Option<bool>)>> = Mutex::new(Vec::new());

fn parallel_allowed_from_penalty(penalty: Option<bool>) -> bool {
    penalty != Some(true)
}

/// 是否允许 helper 线程并发领取这个卷上的目录任务。
///
/// 只有**确认是旋转介质**（`seek_penalty == Some(true)`）才关闭目录级并行；
/// UNC/WSL/可移动/未知卷（`drive_root` 或卷信息取不到）都默认开启——
/// 这些卷瓶颈通常是往返延迟而不是寻道，正是并行最有用处。
pub fn dir_parallel_allowed(path: &Path) -> bool {
    let Some(root) = drive_root(path) else {
        return true;
    };
    let Some(volume) = volume_name(&root) else {
        return true;
    };
    // 一次加锁查缓存；未命中时就地探测并写入（每卷只探一次）。
    let mut cache = SEEK_PENALTY_CACHE.lock().unwrap();
    if let Some((_, penalty)) = cache.iter().find(|(name, _)| name == &volume) {
        return parallel_allowed_from_penalty(*penalty);
    }
    let penalty = seek_penalty(&volume);
    cache.push((volume, penalty));
    parallel_allowed_from_penalty(penalty)
}

/// 驱动报告的寻道代价；读不到（多盘卷、老驱动）返回 None。
fn seek_penalty(volume: &str) -> Option<bool> {
    let device = wide_str(volume.trim_end_matches('\\'));
    // SAFETY: device 以 0 结尾；只需要查询属性，0 访问权限。
    let handle = unsafe {
        CreateFileW(
            device.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            0,
        )
    };
    if handle == INVALID {
        return None;
    }
    // STORAGE_PROPERTY_QUERY: PropertyId = StorageDeviceSeekPenaltyProperty(7), QueryType = 0。
    let mut query = [0u8; 12];
    query[..4].copy_from_slice(&7u32.to_le_bytes());
    // STORAGE_DEVICE_SEEK_PENALTY_DESCRIPTOR: Version, Size, IncursSeekPenalty。
    let mut out = [0u8; 12];
    let mut returned = 0u32;
    // SAFETY: 两个缓冲区都在调用期间存活且长度正确。
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            query.as_ptr().cast(),
            query.len() as u32,
            out.as_mut_ptr().cast(),
            out.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    // SAFETY: handle 由本函数打开，只关闭一次。
    unsafe { CloseHandle(handle) };
    (ok != 0 && returned >= 9).then(|| out[8] == 0)
}

/// 当前用户的 SID 文本（`S-1-5-21-...`）。
pub fn user_sid() -> Option<String> {
    let mut token: isize = 0;
    let open_process_token = open_process_token()?;
    let get_token_information = get_token_information()?;
    // SAFETY: 伪句柄无需关闭；token 是合法出参。
    if unsafe { open_process_token(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    struct TokenHandle(isize);
    impl Drop for TokenHandle {
        fn drop(&mut self) {
            // SAFETY: token 由 OpenProcessToken 打开，只关闭一次。
            unsafe { CloseHandle(self.0) };
        }
    }
    let _token = TokenHandle(token);

    let mut len = 0u32;
    // 第一次只问长度，必定失败，忽略。
    // SAFETY: 空缓冲 + 0 长度只请求所需大小。
    unsafe { get_token_information(token, TOKEN_USER, ptr::null_mut(), 0, &mut len) };
    if len == 0 {
        return None;
    }
    // TOKEN_USER 首字段是 SID_AND_ATTRIBUTES 的指针：缓冲按 8 字节对齐，不能用 Vec<u8>。
    let mut buffer: Vec<u64> = vec![0; (len as usize).div_ceil(8).max(1)];
    let ok = loop {
        let mut needed = 0u32;
        let capacity = (buffer.len() * std::mem::size_of::<u64>()) as u32;
        // SAFETY: buffer 至少 needed_prev 字节且对齐，容量按字节传入。
        let ok = unsafe {
            get_token_information(
                token,
                TOKEN_USER,
                buffer.as_mut_ptr().cast(),
                capacity,
                &mut needed,
            )
        };
        if ok != 0 {
            break true;
        }
        if io::Error::last_os_error().raw_os_error() != Some(122) {
            break false;
        }
        // ERROR_INSUFFICIENT_BUFFER：token 在两次调用之间变大，按新长度重试（防不前进）。
        let units = (needed as usize).div_ceil(8).max(1);
        if units <= buffer.len() {
            break false;
        }
        buffer.resize(units, 0);
    };
    if !ok {
        return None;
    }
    // SAFETY: 成功后 buffer 以对齐的 TOKEN_USER 开头，其指针指向 buffer 内部。
    let sid = unsafe { *buffer.as_ptr().cast::<*mut core::ffi::c_void>() };
    // SAFETY: sid 是 token 里的有效 SID，且 buffer 在调用期间存活。
    unsafe { sid_text(sid) }
}

/// SID 的文本形式。
///
/// # Safety
/// `sid` 必须指向一个有效的 SID。
unsafe fn sid_text(sid: *mut core::ffi::c_void) -> Option<String> {
    if sid.is_null() {
        return None;
    }
    let mut text: *mut u16 = ptr::null_mut();
    let convert = convert_sid_to_string_sid_w()?;
    // SAFETY: sid 有效（函数契约）；text 是合法出参。
    if unsafe { convert(sid, &mut text) } == 0 {
        return None;
    }
    // SAFETY: 成功时 text 指向系统分配的、以 0 结尾的字符串。
    let out = unsafe { OsString::from_wide(std::slice::from_raw_parts(text, wide_len(text))) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: ConvertSidToStringSidW 用 LocalAlloc 分配，这里只释放一次。
    unsafe { LocalFree(text as isize) };
    Some(out)
}

/// 指针处 UTF-16 字符串的长度（不含结尾 0）。
///
/// # Safety
/// `text` 必须指向以 0 结尾的 UTF-16 字符串。
unsafe fn wide_len(text: *const u16) -> usize {
    let mut len = 0;
    // SAFETY: 调用方保证字符串以 0 结尾。
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    len
}

/// 打开 `path` 这个文件/文件夹的所有者 SID。
fn owner_of(file: &fs::File) -> Option<String> {
    let mut owner: *mut core::ffi::c_void = ptr::null_mut();
    let mut descriptor: *mut core::ffi::c_void = ptr::null_mut();
    let get_security_info = get_security_info()?;
    // SAFETY: 句柄以 READ_CONTROL 打开，且在调用期间存活；两个出参有效。
    let status = unsafe {
        get_security_info(
            file.as_raw_handle() as isize,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return None;
    }
    // SAFETY: owner 指向 descriptor 内部；descriptor 在读完 owner 之后才释放。
    let text = unsafe { sid_text(owner) };
    // SAFETY: descriptor 由 GetSecurityInfo 用 LocalAlloc 分配。
    unsafe { LocalFree(descriptor as isize) };
    text
}

/// 打开回收站文件夹，同时把它按住（不许改名/删除/被替换），并确认它真的是这个用户的：
/// 不是链接、就在该位置、所有者为用户 / SYSTEM / Administrators。
pub fn own_bin(root: &Path, sid: &str) -> Result<(PathBuf, fs::File), String> {
    let bin = root.join("$Recycle.Bin").join(sid);
    let hold = hold_folder(&bin).ok_or_else(|| {
        "回收站文件夹不存在或不可用（先在资源管理器里把任意文件删到回收站，让 Windows 建好它）"
            .to_owned()
    })?;
    let owner = owner_of(&hold).ok_or_else(|| "读不到回收站文件夹的所有者".to_owned())?;
    const SYSTEM: &str = "S-1-5-18";
    const ADMINISTRATORS: &str = "S-1-5-32-544";
    if owner != sid && owner != SYSTEM && owner != ADMINISTRATORS {
        return Err(format!("回收站文件夹不属于当前用户（所有者 {owner}）"));
    }
    Ok((bin, hold))
}

fn hold_folder(path: &Path) -> Option<fs::File> {
    let file = fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | READ_CONTROL)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let attrs = file.metadata().ok()?.file_attributes();
    let plain_dir = attrs & ATTR_DIRECTORY != 0 && attrs & ATTR_REPARSE == 0;
    if !plain_dir {
        return None;
    }
    // 问句柄自己落在卷上的哪个位置：上面任何一层是链接都会露出来。
    let mut buffer = vec![0u16; 1024];
    // SAFETY: 句柄在 file 借用期间有效；buffer 可写且长度一同传入。
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle() as isize,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            VOLUME_NAME_NONE,
        )
    } as usize;
    if len == 0 || len >= buffer.len() {
        return None;
    }
    let there = String::from_utf16_lossy(&buffer[..len]);
    let asked = path.to_string_lossy();
    let asked = asked.strip_prefix(r"\\?\").unwrap_or(&asked);
    let asked = asked.get(2..)?;
    (there.eq_ignore_ascii_case(asked)).then_some(file)
}

/// 回收站的 `MaxCapacity`（MB，缺省表示没设上限）与 `NukeOnDelete`（直接永久删除）。
pub fn bin_settings(root: &Path) -> (Option<u32>, bool) {
    let Some(name) = volume_name(root) else {
        return (None, false);
    };
    let (Some(start), Some(end)) = (name.find('{'), name.find('}')) else {
        return (None, false);
    };
    let key = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{}",
        &name[start..=end]
    );
    let max = dword(HKEY_CURRENT_USER, &key, "MaxCapacity");
    let nuke = dword(HKEY_CURRENT_USER, &key, "NukeOnDelete").unwrap_or(0) != 0;
    (max, nuke)
}

fn dword(hive: isize, key: &str, value: &str) -> Option<u32> {
    let key = wide_str(key);
    let value = wide_str(value);
    let mut data = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let reg_get_value = reg_get_value_w()?;
    // SAFETY: 读一个 DWORD 到 data；两个字符串都以 0 结尾。
    let ok = unsafe {
        reg_get_value(
            hive,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut len,
        )
    };
    (ok == 0).then_some(data)
}

/// 默认 WSL 发行版的名字：`HKCU\...\Lxss` 的 `DefaultDistribution` 是 GUID 子键名，
/// 子键里的 `DistributionName` 才是 `Ubuntu` 这样的名字。读不到返回 None。
pub fn default_wsl_distro() -> Option<String> {
    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let guid = string_value(HKEY_CURRENT_USER, LXSS, "DefaultDistribution")?;
    string_value(
        HKEY_CURRENT_USER,
        &format!(r"{LXSS}\{guid}"),
        "DistributionName",
    )
}

fn string_value(hive: isize, key: &str, value: &str) -> Option<String> {
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    let key = wide_str(key);
    let value = wide_str(value);
    let mut buffer = vec![0u16; 512];
    let mut len = (buffer.len() * 2) as u32;
    let reg_get_value = reg_get_value_w()?;
    // SAFETY: 两个字符串以 0 结尾；buffer 可写，长度按字节传入。
    let ok = unsafe {
        reg_get_value(
            hive,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if ok != 0 {
        return None;
    }
    let units = (len as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..units]);
    let text = text.trim_end_matches('\0');
    (!text.is_empty()).then(|| text.to_owned())
}

/// 组策略没有禁用回收站（`NoRecycleFiles`），也没有给它设上限（`RecycleBinSize`）。
/// 两者在用户和机器两个位置都读，任一位置设置即视为受限。
pub fn policy_allows() -> bool {
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .all(|hive| {
            let off = dword(hive, KEY, "NoRecycleFiles").is_some_and(|v| v != 0);
            let capped = dword(hive, KEY, "RecycleBinSize").is_some();
            !(off || capped)
        })
}

/// 删除时间，FILETIME（UTC，100 ns 自 1601 起）。
pub fn now_filetime() -> i64 {
    let mut time = FileTime::default();
    // SAFETY: time 是合法出参。
    unsafe { GetSystemTimeAsFileTime(&mut time) };
    (i64::from(time.high) << 32) | i64::from(time.low)
}

/// 告诉资源管理器 / 桌面：这个条目没了。
pub fn notify_removed(path: &Path, is_dir: bool) {
    let Some(notify) = sh_change_notify() else {
        return;
    };
    let path = wide(&plain(path));
    let event = if is_dir { SHCNE_RMDIR } else { SHCNE_DELETE };
    notify(event, SHCNF_PATHW, path.as_ptr().cast(), ptr::null());
}

/// 告诉资源管理器：这个目录的内容变了（目录本身还在）。
pub fn notify_updated(path: &Path) {
    let Some(notify) = sh_change_notify() else {
        return;
    };
    let path = wide(&plain(path));
    notify(
        SHCNE_UPDATEDIR,
        SHCNF_PATHW,
        path.as_ptr().cast(),
        ptr::null(),
    );
}

/// 让桌面的回收站图标按“非空”重画。这个函数只在 shell32 的导出表里（导入库没有），
/// 所以运行时取地址。
pub fn update_bin_icon() {
    let address = load_system_proc("shell32.dll", b"SHUpdateRecycleBinIcon\0");
    if address == 0 {
        return;
    }
    // SAFETY: 符号存在时其签名是 void(void)。
    let function: extern "system" fn() = unsafe { std::mem::transmute(address) };
    function();
}

/// 线程进入 Windows 的后台模式（最低 I/O、低 CPU/内存优先级）：大删除不抢占前台程序。
/// 本来就在后台模式里的线程不会被重复进入，也不会被内层 guard 提前退出。
/// 不是 `Send`：模式属于线程自己。
pub struct Background(bool, std::marker::PhantomData<*const ()>);

impl Background {
    pub fn begin() -> Self {
        // SAFETY: GetCurrentThread 返回当前线程的伪句柄，无需关闭。
        let thread = unsafe { GetCurrentThread() };
        // SAFETY: thread 是当前线程的伪句柄。
        let began = unsafe { SetThreadPriority(thread, THREAD_MODE_BACKGROUND_BEGIN) } != 0;
        Self(began, std::marker::PhantomData)
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: 在同一个线程上结束，guard 不会被送到别的线程。
            let thread = unsafe { GetCurrentThread() };
            // SAFETY: thread 是当前线程的伪句柄。
            unsafe { SetThreadPriority(thread, THREAD_MODE_BACKGROUND_END) };
        }
    }
}

/// 本进程累计消耗的 CPU 时间（内核 + 用户，100 ns 精度）。删除的代价有一半在
/// 内核/过滤驱动里，这个值能把“多加线程只是在排队”量出来。
pub fn process_cpu_time() -> std::time::Duration {
    let mut creation = FileTime::default();
    let mut exit = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    // SAFETY: 伪句柄；四个出参都是有效且可写的。
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return std::time::Duration::ZERO;
    }
    let ticks = |time: &FileTime| (u64::from(time.high) << 32) | u64::from(time.low);
    // FILETIME 的单位是 100 ns。
    std::time::Duration::from_nanos(
        ticks(&kernel)
            .saturating_add(ticks(&user))
            .saturating_mul(100),
    )
}

/// Ctrl+C 的标志：处理函数只置位，遍历在下一个条目之前收手，已经删掉的留在原处。
static CANCEL: AtomicBool = AtomicBool::new(false);

pub fn cancel_flag() -> &'static AtomicBool {
    &CANCEL
}

pub fn install_cancel_handler() {
    unsafe extern "system" fn handler(_event: u32) -> i32 {
        CANCEL.store(true, Ordering::Relaxed);
        1
    }
    // SAFETY: handler 是符合签名的函数指针，并注册为本进程的控制台处理函数。
    unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_tags_are_recognized_by_the_name_surrogate_bit() {
        // junction / 目录 symlink 是名字代理；OneDrive 云占位符与 WOF 不是。
        assert!(is_link_tag(ATTR_REPARSE, 0xA000_0003)); // MOUNT_POINT
        assert!(is_link_tag(ATTR_REPARSE, 0xA000_000C)); // SYMLINK
        assert!(!is_link_tag(ATTR_REPARSE, 0x9000_001A)); // CLOUD
        assert!(!is_link_tag(ATTR_REPARSE, 0x9000_001C)); // CLOUD*
        assert!(!is_link_tag(ATTR_REPARSE, 0x8000_0017)); // WOF
        assert!(!is_link_tag(0, 0xA000_0003));
        assert!(!is_link_tag(ATTR_REPARSE, 0)); // 普通重解析点 tag 0
    }

    #[test]
    fn only_mount_point_tags_need_a_volume_check() {
        // 目录 symlink 永不跨卷；非 MOUNT_POINT tag 不做卷比较。
        assert!(!is_other_volume_mount(
            Path::new(r"C://nonexistent-rrm-link"),
            0xA000_000C,
            Some(r"\\?\Volume{00000000-0000-0000-0000-000000000000}")
        ));
        // MOUNT_POINT 但读不到重解析数据（路径不存在/无权限）：fail-closed，按跨卷跳过。
        assert!(is_other_volume_mount(
            Path::new(r"C://nonexistent-rrm-link"),
            IO_REPARSE_TAG_MOUNT_POINT,
            Some(r"\\?\Volume{00000000-0000-0000-0000-000000000000}")
        ));
        // 起始卷未知（如 UNC 根取不到卷名）：无法比较，按跨卷 fail-closed 跳过。
        assert!(is_other_volume_mount(
            Path::new(r"C://nonexistent-rrm-link"),
            IO_REPARSE_TAG_MOUNT_POINT,
            None
        ));
    }

    #[test]
    fn remote_paths_are_recognized() {
        assert!(is_remote_path(Path::new(r"\\?\UNC\server\share\dir")));
        assert!(is_remote_path(Path::new(r"\\?\unc\server\share\dir")));
        assert!(is_remote_path(Path::new(r"\\server\share\dir")));
        assert!(is_remote_path(Path::new(r"\\wsl.localhost\Ubuntu\home")));
        assert!(!is_remote_path(Path::new(r"C:\Windows")));
        assert!(!is_remote_path(Path::new(r"\\?\C:\Windows")));
        assert!(!is_remote_path(Path::new(
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\dir"
        )));
    }

    fn mount_point_buffer(substitute: &str) -> Vec<u8> {
        let units: Vec<u16> = substitute.encode_utf16().collect();
        let sub_len = (units.len() * 2) as u16;
        let mut data = Vec::new();
        data.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        data.extend_from_slice(&(8u16 + sub_len).to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        // MountPointReparseBuffer：4 个 u16，PathBuffer 从偏移 16 开始（没有 Flags）。
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&sub_len.to_le_bytes());
        data.extend_from_slice(&sub_len.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        for unit in &units {
            data.extend_from_slice(&unit.to_le_bytes());
        }
        data
    }

    #[test]
    fn mount_point_reparse_buffer_yields_target_volume() {
        let guid = r"Volume{01234567-89ab-cdef-0123-456789abcdef}";
        let buffer = mount_point_buffer(&format!(r"\??\{guid}\dir\sub"));
        let target = mount_target_volume_from_reparse(&buffer).expect("volume target");
        assert!(
            target.eq_ignore_ascii_case(&format!(r"\\?\{guid}\")),
            "{target}"
        );
        // 盘符形式的替代名解析到该盘卷 GUID。
        let buffer = mount_point_buffer(r"\??\C:\some\dir");
        let target = mount_target_volume_from_reparse(&buffer).expect("drive target");
        assert!(
            target.starts_with(r"\\?\Volume{"),
            "unexpected volume name: {target}"
        );
        // 非 MOUNT_POINT tag 或截断缓冲不产生结果。
        let mut wrong_tag = mount_point_buffer(r"\??\C:\x");
        wrong_tag[0..4].copy_from_slice(&0xA000_000Cu32.to_le_bytes());
        assert!(mount_target_volume_from_reparse(&wrong_tag).is_none());
        assert!(mount_target_volume_from_reparse(&buffer[..12]).is_none());
    }

    #[test]
    fn mount_target_volume_reads_a_same_volume_junction() {
        let base = std::env::temp_dir().join(format!("rrm-win-mount-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let target = base.join("target");
        let link = base.join("link");
        fs::create_dir_all(&target).unwrap();
        let made = std::process::Command::new("cmd")
            .args([
                "/c",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false);
        if made {
            let found = mount_target_volume(&link).expect("junction reparse target");
            let want = volume_name_of_root(&link).expect("volume name");
            assert!(found.eq_ignore_ascii_case(&want), "{found} != {want}");
            let _ = fs::remove_dir(&link);
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cloud_tags_are_recognized() {
        assert!(is_cloud_tag(0x9000_001A));
        assert!(is_cloud_tag(0x9000_101A));
        assert!(is_cloud_tag(0x9000_F01A));
        assert!(!is_cloud_tag(0x8000_0017)); // WOF
        assert!(!is_cloud_tag(0xA000_0003)); // MOUNT_POINT
        assert!(!is_cloud_tag(0));
    }

    #[test]
    fn attribute_tag_of_a_plain_file_reports_no_reparse_tag() {
        let file = std::env::temp_dir().join(format!("rrm-win-tag-{}.txt", std::process::id()));
        fs::write(&file, b"x").unwrap();
        let result = attribute_tag(&file);
        let _ = fs::remove_file(&file);
        let (attrs, tag) = result.expect("attribute_tag");
        assert_eq!(tag, 0, "plain file must have tag 0");
        assert!(!is_link_tag(attrs, tag));
        assert!(!is_cloud_tag(tag));
    }

    #[test]
    fn a_large_directory_listing_returns_every_entry() {
        let dir = std::env::temp_dir().join(format!("rrm-win-list-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let n = 700;
        for i in 0..n {
            fs::create_dir(dir.join(format!("entry_{i:05}_long_name"))).unwrap();
        }
        let handle = open_dir_handle(&dir).unwrap();
        let entries = handle.list().unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), n, "large dir listing truncated");
    }

    #[test]
    fn tree_size_stops_once_the_limit_is_exceeded() {
        let dir = std::env::temp_dir().join(format!("rrm-win-size-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..20 {
            fs::write(dir.join(format!("f{i:02}.txt")), b"abcd").unwrap();
        }
        let (all_bytes, all_files) = tree_size(&dir, None).unwrap();
        assert_eq!((all_bytes, all_files), (80, 20));
        let (early_bytes, early_files) = tree_size(&dir, Some(10)).unwrap();
        assert!(early_bytes > 10, "bytes={early_bytes}");
        assert!(early_files < 20, "应提前返回: files={early_files}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_tree_size_matches_single_threaded_and_respects_limit() {
        let dir = std::env::temp_dir().join(format!("rrm-win-psize-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for d in 0..32 {
            let sub = dir.join(format!("d{d:02}"));
            fs::create_dir_all(&sub).unwrap();
            for f in 0..5 {
                fs::write(sub.join(format!("f{f}.bin")), [0u8; 3]).unwrap();
            }
        }
        let expected = (32u64 * 5 * 3, 32u64 * 5);
        let single = tree_size_with_threads(&dir, None, 1).unwrap();
        let parallel = tree_size_with_threads(&dir, None, 8).unwrap();
        assert_eq!(single, expected);
        assert_eq!(parallel, expected);
        let (limited_bytes, limited_files) = tree_size_with_threads(&dir, Some(18), 8).unwrap();
        assert!(limited_bytes > 18, "{limited_bytes}");
        assert!(limited_files < expected.1, "{limited_files}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tree_size_survives_a_subdirectory_acl_without_delete_rights() {
        if std::env::var_os("RRM_TEST_ACL").is_none() {
            return; // 门控：需要 icacls 修改 ACL
        }
        let base = std::env::temp_dir().join(format!("rrm-win-acl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let sub = base.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("a.txt"), b"abcd").unwrap();
        let user = std::env::var("USERNAME").unwrap_or_default();
        let deny = std::process::Command::new("icacls")
            .arg(&sub)
            .args(["/deny", &format!("{user}:(DE)")])
            .output();
        let Ok(deny) = deny else {
            let _ = fs::remove_dir_all(&base);
            return;
        };
        if !deny.status.success() || user.is_empty() {
            let _ = fs::remove_dir_all(&base);
            return;
        }
        let parent = open_dir_handle(&base).unwrap();
        let name: Vec<u16> = "sub".encode_utf16().collect();
        let readonly_ok = parent.open_child_dir_readonly(&name).is_ok();
        let size = tree_size_with_threads(&sub, None, 4);
        let _ = std::process::Command::new("icacls")
            .arg(&sub)
            .args(["/remove:d", &user])
            .output();
        let _ = fs::remove_dir_all(&base);
        assert!(readonly_ok, "只读打开不应要求 DELETE 权限");
        assert_eq!(size, Some((4, 1)), "tree_size 不应因缺少 DELETE 权限失败");
    }

    #[test]
    fn a_plain_directory_is_not_a_name_surrogate() {
        let dir = std::env::temp_dir().join(format!("rrm-win-dir-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let handle = open_dir_handle(&dir);
        let _ = fs::remove_dir(&dir);
        let handle = handle.expect("open temp dir");
        assert!(!handle.is_name_surrogate().expect("query tag"));
    }

    #[test]
    fn relative_name_length_never_truncates_in_release() {
        assert_eq!(relative_name_len(&[0u16; 255]).unwrap(), 510);
        let err = relative_name_len(&vec![b'a' as u16; 32768]).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(206));
    }

    #[test]
    fn directory_parallel_is_disabled_only_for_confirmed_rotational_disks() {
        assert!(!parallel_allowed_from_penalty(Some(true)));
        assert!(parallel_allowed_from_penalty(Some(false)));
        assert!(parallel_allowed_from_penalty(None));
    }
}
