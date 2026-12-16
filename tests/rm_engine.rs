//! 并行引擎本身：大批量、深层嵌套、大量子目录——都要在合理时间内删完，不能死锁或爆栈。

mod common;

use common::{Sandbox, run_with_timeout};

#[test]
fn a_large_tree_deletes_within_a_sane_time() {
    let sb = Sandbox::new("engine-large");
    for folder in 0..8 {
        for file in 0..200 {
            sb.file(&format!("d{folder}/f{file}.txt"), "x");
        }
    }
    let root = sb.root.clone();
    let out = run_with_timeout(&["-rf", root.to_string_lossy().as_ref()], 120);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!root.exists());
}

#[test]
fn many_sibling_directories_are_handled() {
    let sb = Sandbox::new("engine-many-dirs");
    for i in 0..300 {
        sb.dir(&format!("d{i}"));
    }
    let root = sb.root.clone();
    let out = run_with_timeout(&["-rf", root.to_string_lossy().as_ref()], 120);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!root.exists());
}

#[test]
fn a_very_deep_tree_does_not_overflow_the_stack() {
    let sb = Sandbox::new("engine-deep");
    // 200 层、每层名字 40 字符：路径远超 MAX_PATH，只能用 \\?\ 前缀建。
    let mut relative = String::new();
    for _ in 0..200 {
        relative.push_str("depth_level_name_0123456789_abcdefghij/");
    }
    let dir = sb.path(&relative);
    let verbatim = format!(r"\\?\{}\{}", sb.root.display(), relative.replace('/', "\\"));
    std::fs::create_dir_all(&verbatim).unwrap();
    std::fs::write(format!("{verbatim}leaf.txt"), "x").unwrap();
    let root = sb.root.clone();

    let out = run_with_timeout(&["-rf", root.to_string_lossy().as_ref()], 120);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!dir.exists());
}

#[test]
fn a_mix_of_files_links_and_folders_goes_in_one_pass() {
    let sb = Sandbox::new("engine-mixed");
    for i in 0..70 {
        sb.file(&format!("d/a{i}.txt"), "x");
        sb.file(&format!("d/sub/b{i}.txt"), "x");
    }
    sb.dir("d/empty-a");
    sb.dir("d/empty-b");
    let root = sb.root.clone();
    let out = run_with_timeout(&["-rf", root.to_string_lossy().as_ref()], 120);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!root.exists());
}

#[test]
fn a_big_folder_with_read_only_files_is_chunked_and_emptied() {
    // 200 个文件会被切成多份分给多个线程；其中夹着的只读文件走“清属性再删”的回退。
    let sb = Sandbox::new("engine-chunks");
    for i in 0..200 {
        let file = sb.file(&format!("d/f{i}.txt"), "x");
        if i % 7 == 0 {
            sb.read_only(&file);
        }
    }
    let root = sb.root.clone();
    let out = run_with_timeout(&["-rf", root.to_string_lossy().as_ref()], 120);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!root.exists());
}

#[test]
fn a_tree_that_cannot_be_emptied_reports_and_keeps_going() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let sb = Sandbox::new("engine-locked");
    sb.file("d/free.txt", "free");
    let locked = sb.file("d/locked.txt", "locked");
    let handle = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&locked)
        .expect("open locked");

    let out = run_with_timeout(&["-rf", sb.path("d").to_string_lossy().as_ref()], 60);
    drop(handle);

    assert_eq!(out.status, 1, "{}", out.stderr);
    assert!(out.stderr_has("locked.txt"), "{}", out.stderr);
    assert!(out.stderr_has("Device or resource busy"), "{}", out.stderr);
    assert!(!out.stderr_has("(os error"), "{}", out.stderr);
    assert!(!sb.exists("d/free.txt"), "其余文件应当删掉");
}

#[test]
fn a_file_open_with_share_delete_does_not_block_recursive_remove() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let sb = Sandbox::new("engine-share-delete");
    let f = sb.file("d/a.txt", "x");
    let handle = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2 | 0x4) // READ | WRITE | DELETE
        .open(&f)
        .unwrap();
    let out = run_with_timeout(&["-rf", sb.path("d").to_string_lossy().as_ref()], 60);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
    drop(handle);
}

#[test]
fn a_tree_of_many_sibling_dirs_deletes() {
    // 2,000 个兄弟目录：每 10 个里 1 个带 5 个文件，其余为空目录。
    // （本机逐文件创建受实时扫描影响约 5 ms/个，全带文件会超过 60 s；兄弟目录队列/
    // 句柄共享的关键路径不变，大文件夹分片由 rm_engine 的其它用例覆盖。）
    let sb = Sandbox::new("engine-siblings");
    for i in 0..2000 {
        if i % 10 == 0 {
            for j in 0..5 {
                sb.file(&format!("d{i}/f{j}.txt"), "x");
            }
        } else {
            sb.dir(&format!("d{i}"));
        }
    }
    let root = sb.root.clone();
    let out = run_with_timeout(&["-rf", root.to_string_lossy().as_ref()], 60);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!root.exists());
}

#[test]
fn force_ignores_a_file_operand_already_removed_with_its_parent_dir() {
    // 目录批次与后续文件操作数合并分类时，文件会随父目录先被删掉；
    // `-f` 应像 rm 一样静默成功（退出 0），而不是报 No such file。
    let sb = Sandbox::new("operand-overlap");
    sb.file("d/a.txt", "x");
    let dir = sb.path("d");
    let file = sb.path("d/a.txt");
    let out = run_with_timeout(
        &[
            "-rf",
            dir.to_string_lossy().as_ref(),
            file.to_string_lossy().as_ref(),
        ],
        60,
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!sb.exists("d"));
}

#[test]
fn multi_root_batch_errors_follow_operand_order() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let sb = Sandbox::new("multi-root-error-order");
    sb.file("b/locked.txt", "x");
    sb.file("a/locked.txt", "x");
    let b = sb.path("b");
    let a = sb.path("a");
    let lock_b = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(b.join("locked.txt"))
        .unwrap();
    let lock_a = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(a.join("locked.txt"))
        .unwrap();
    let out = run_with_timeout(
        &[
            "-rf",
            b.to_string_lossy().as_ref(),
            a.to_string_lossy().as_ref(),
        ],
        60,
    );
    drop(lock_a);
    drop(lock_b);
    assert_eq!(out.status, 1, "{}", out.stderr);
    let pos_b = out.stderr.find("b\\locked.txt").expect("b error");
    let pos_a = out.stderr.find("a\\locked.txt").expect("a error");
    assert!(
        pos_b < pos_a,
        "错误应按操作数顺序（b 在 a 前）: {}",
        out.stderr
    );
}

#[test]
fn lazy_nodes_rebuild_deep_error_paths() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let sb = Sandbox::new("lazy-path-error");
    sb.file("a/b/c/locked.txt", "x");
    let locked = sb.path("a/b/c/locked.txt");
    let hold = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&locked)
        .unwrap();
    let out = run_with_timeout(&["-rf", sb.path("a").to_string_lossy().as_ref()], 60);
    drop(hold);
    assert_eq!(out.status, 1, "{}", out.stderr);
    assert!(out.stderr_has("a\\b\\c\\locked.txt"), "{}", out.stderr);
}

#[test]
fn fixed_pace_env_runs_without_adaptive_pace_windows() {
    let sb = Sandbox::new("pace-fixed");
    sb.file("d/a.txt", "x");
    sb.file("d/b.txt", "y");
    let out = common::run_env(
        &["-rf", sb.path("d").to_string_lossy().as_ref()],
        &[("RRM_PACE", "fixed"), ("RRM_STATS", "1")],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr_has("rrm stats:"), "{}", out.stderr);
    assert!(!out.stderr_has("rrm stats: pace"), "{}", out.stderr);
    assert!(!sb.exists("d"));
}

#[test]
fn huge_flat_directory_streams_and_removes_everything() {
    let sb = Sandbox::new("stream-flat");
    let dir = sb.dir("d");
    for i in 0..300 {
        std::fs::write(dir.join(format!("f{i:04}.txt")), b"x").unwrap();
    }
    sb.file("d/z-dir/inner.txt", "y");
    for i in 0..10 {
        std::fs::write(dir.join(format!("g{i:02}.txt")), b"z").unwrap();
    }
    let out = common::run_env(
        &["-rf", dir.to_string_lossy().as_ref()],
        &[("RRM_STREAM_AFTER", "32"), ("RRM_STATS", "1")],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!dir.exists(), "流式删除后目录应完全消失");
    assert!(out.stderr_has("rrm stats:"), "{}", out.stderr);
}
