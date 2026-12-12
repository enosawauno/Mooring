//! 自动分配挂载点的判据：先问挂载表，再看目录。
//!
//! 判错两边的代价不对称：把空目录当成占用，用户被悄悄改到 `<名字>-1`，按原路径读文件的
//! 程序立刻报错；把已经挂着卷的目录当成空的，会往一个不可写的路径上挂。
//! 顺序也不能反：目录可能压着一个死挂载，读它会一直等在内核里。

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use mooring_core::MountEntry;

use super::pick_mountpoint;

fn scratch(tag: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mooring-mountpoint-{tag}-{stamp}"));
    fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

fn mounted_at(path: &std::path::Path) -> MountEntry {
    MountEntry {
        mountpoint: path.to_path_buf(),
        source: "//nas.example/share".to_string(),
        fs_type: "smbfs".to_string(),
        capacity: None,
    }
}

#[test]
fn a_missing_mount_table_refuses_before_touching_the_directory() {
    let dir = scratch("no-table");
    let outcome = pick_mountpoint(&dir, None);
    assert!(outcome.is_err(), "读不到挂载表就不知道这里有没有挂着卷，必须拒绝");
    assert!(dir.exists(), "拒绝的时候什么都不能动");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_path_in_the_mount_table_is_taken_even_when_it_looks_empty() {
    let dir = scratch("in-table");
    // 挂载表里写的是真实路径（`/private/var/…`），临时目录名里的 `/var` 是它的软链。
    let entries = [mounted_at(&fs::canonicalize(&dir).expect("解析不出真实路径"))];
    assert!(
        pick_mountpoint(&dir, Some(&entries)).is_err(),
        "挂载表说这里已经有卷，目录再空也不能再挂"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_directory_off_the_mount_table_is_usable() {
    let dir = scratch("empty");
    let chosen = pick_mountpoint(&dir, Some(&[])).expect("空壳目录必须能复用");
    assert_eq!(chosen, dir.display().to_string(), "给的就是这个路径，不改名");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_path_off_the_mount_table_is_usable() {
    let dir = scratch("missing");
    let target = dir.join("not-created-yet");
    assert!(
        pick_mountpoint(&target, Some(&[])).is_ok(),
        "还不存在的目录要算空着：挂载本来就会建它"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_directory_with_content_off_the_mount_table_is_taken() {
    let dir = scratch("taken");
    fs::write(dir.join("local-file.txt"), b"keep me").expect("写得进去");
    assert!(
        pick_mountpoint(&dir, Some(&[])).is_err(),
        "有内容的目录不能碰，里面可能是用户自己的文件"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// 默认根的名字同时出现在界面提示里：只改一边，用户照着提示填就会填到旧位置。
#[test]
fn the_automatic_root_sits_under_the_home_directory() {
    let root = super::default_root();
    assert!(root.is_absolute(), "默认根必须是绝对路径，相对路径会被当成当前目录");
    assert_eq!(
        root.file_name().and_then(|name| name.to_str()),
        Some(super::DEFAULT_ROOT),
        "默认根的最后一段就是写在名字里的那个"
    );
    assert_eq!(
        root.parent(),
        std::env::var_os("HOME").map(PathBuf::from).as_deref(),
        "有 HOME 时默认根就在家目录下"
    );
}
