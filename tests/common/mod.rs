//! 集成测试的公共设施：每个用例一个独立的临时沙盒，以及调用 rrm 的小工具。

#![allow(dead_code)]

use std::ffi::OsStr;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

pub struct Sandbox {
    pub root: PathBuf,
}

impl Sandbox {
    pub fn new(tag: &str) -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("rrm-test-{}-{unique}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative.replace('/', "\\"))
    }

    pub fn file(&self, relative: &str, body: &str) -> PathBuf {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, body).unwrap();
        path
    }

    pub fn dir(&self, relative: &str) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub fn read_only(&self, path: &Path) {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions).unwrap();
    }

    /// 绝对路径的 Git Bash 写法（`/c/dir/x`）。
    pub fn msys(&self, path: &Path) -> String {
        let text = path.to_string_lossy();
        let bytes = text.as_bytes();
        format!(
            "/{}{}",
            (bytes[0] as char).to_ascii_lowercase(),
            text[2..].replace('\\', "/")
        )
    }

    /// 绝对路径的 WSL 挂载写法（`/mnt/c/dir/x`）。
    pub fn wsl(&self, path: &Path) -> String {
        let msys = self.msys(path);
        format!("/mnt{msys}")
    }

    pub fn exists(&self, relative: &str) -> bool {
        fs::symlink_metadata(self.path(relative)).is_ok()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = clear_and_remove(&self.root);
    }
}

fn clear_and_remove(path: &Path) -> std::io::Result<()> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.permissions().readonly() {
        let mut permissions = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
    if meta.is_dir() && !meta.file_type().is_symlink() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                let _ = clear_and_remove(&entry.path());
            }
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[derive(Debug)]
pub struct Output {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == 0
    }

    pub fn stderr_has(&self, needle: &str) -> bool {
        self.stderr.contains(needle)
    }

    pub fn stdout_has(&self, needle: &str) -> bool {
        self.stdout.contains(needle)
    }
}

/// 运行 rrm；`input` 为 None 时 stdin 是空的（EOF），否则先写进去再等它退出。
pub fn run<S: AsRef<OsStr>>(args: &[S], input: Option<&str>) -> Output {
    run_in(None, args, input)
}

/// 同上，但可以指定工作目录（测相对路径）。
pub fn run_in<S: AsRef<OsStr>>(cwd: Option<&Path>, args: &[S], input: Option<&str>) -> Output {
    run_in_env(cwd, args, input, &[])
}

/// 带额外环境变量运行（例如 `RRM_LANG=zh`）。
pub fn run_env<S: AsRef<OsStr>>(args: &[S], env: &[(&str, &str)]) -> Output {
    run_in_env(None, args, None, env)
}

/// 同上，可同时指定工作目录、stdin 与环境变量。
pub fn run_in_env<S: AsRef<OsStr>>(
    cwd: Option<&Path>,
    args: &[S],
    input: Option<&str>,
    env: &[(&str, &str)],
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rrm"));
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    for (key, value) in env {
        command.env(key, value);
    }
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = match input {
        Some(text) => {
            command.stdin(Stdio::piped());
            let mut child = command.spawn().expect("spawn rrm");
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(text.as_bytes())
                .expect("write stdin");
            child.wait_with_output().expect("wait rrm")
        }
        None => {
            command.stdin(Stdio::null());
            command.output().expect("run rrm")
        }
    };
    Output {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// 运行任意程序（差分测试用）。
pub fn run_program<S: AsRef<OsStr>>(program: &Path, args: &[S], input: Option<&str>) -> Output {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = match input {
        Some(text) => {
            command.stdin(Stdio::piped());
            let mut child = command.spawn().expect("spawn");
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(text.as_bytes())
                .expect("write stdin");
            child.wait_with_output().expect("wait")
        }
        None => {
            command.stdin(Stdio::null());
            command.output().expect("run")
        }
    };
    Output {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// 带超时的运行：卡死时杀掉子进程并让测试失败，而不是挂住整个测试套件。
pub fn run_with_timeout<S: AsRef<OsStr>>(args: &[S], secs: u64) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rrm"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rrm");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        match child.try_wait().expect("try_wait") {
            Some(_) => break,
            None if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("rrm 在 {secs} s 内没有结束（疑似死锁）");
            }
            None => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    }
    let output = child.wait_with_output().expect("wait rrm");
    Output {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// 创建 junction（不需要开发者模式）。失败时返回 Err，由调用方决定是否跳过。
pub fn junction(link: &Path, target: &Path) -> Result<(), String> {
    let output = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

/// 目录是否为空（只看真实条目，不跟随链接）。
pub fn is_empty_dir(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut it| it.next().is_none())
        .unwrap_or(false)
}
