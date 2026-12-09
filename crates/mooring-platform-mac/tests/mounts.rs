//! 挂载表：定长字段的边界，以及「在不在」的比较口径。
//!
//! 不造假的挂载表：这里直接读本机真实的那张，因为它只读缓存、不看网络，跑起来没有副作用。
//! 但要防的不是「读不到」，是**读到了但读错位**——结构体布局一旦与系统头文件对不上，
//! 挂载路径会变成一串垃圾，而函数照样返回成功。所以断言都落在内容形状上。

#[cfg(unix)]
use std::fs;
use std::path::Path;

use mooring_core::MountEntry;
use mooring_platform_mac::mounts::{cstr, mount_present};
#[cfg(target_os = "macos")]
use mooring_platform_mac::mounts::read;

fn entry(mountpoint: &str) -> MountEntry {
    MountEntry {
        mountpoint: mountpoint.into(),
        source: "//user@host/share".into(),
        fs_type: "smbfs".into(),
        capacity: None,
    }
}

#[test]
fn cstr_stops_at_the_first_nul() {
    assert_eq!(cstr(b"/Volumes/media\0rest"), "/Volumes/media");
}

#[test]
fn cstr_keeps_the_whole_array_when_there_is_no_nul() {
    // 名字占满整个定长数组时内核不会补 NUL，此时整段都是内容。
    assert_eq!(cstr(b"/Volumes/media"), "/Volumes/media");
}

#[test]
fn cstr_tolerates_empty_and_broken_utf8() {
    assert_eq!(cstr(b""), "");
    // 内核不保证这一段是合法 UTF-8，坏字节不能把整张表带崩。
    assert!(cstr(&[0xff, 0xfe, b'/', 0]).contains('/'));
}

#[test]
fn mount_present_ignores_a_trailing_separator() {
    let mounts = vec![entry("/Volumes/media")];
    // 带不带结尾斜杠是同一个位置；按字符串比会判成没挂载，然后重复挂一次。
    assert!(mount_present(&mounts, Path::new("/Volumes/media")));
    assert!(mount_present(&mounts, Path::new("/Volumes/media/")));
}

#[test]
fn mount_present_is_false_for_other_paths_and_empty_table() {
    let mounts = vec![entry("/Volumes/media")];
    assert!(!mount_present(&mounts, Path::new("/Volumes/media/sub")));
    assert!(!mount_present(&mounts, Path::new("/Volumes/data")));
    assert!(!mount_present(&[], Path::new("/Volumes/media")));
}

/// 内核报真实路径，配置里写的常是符号链接那一条。
///
/// 这不是假设出来的情形：本机的 `/var` 就是 `/private/var` 的软链，挂载点写在 `/var/…` 下时，
/// 表里出现的是 `/private/var/…`，按字符串比会判成「没挂载」，接着重复挂一次。
#[cfg(unix)]
#[test]
fn mount_present_follows_a_symlinked_parent() {
    let root = std::env::temp_dir().join(format!("mooring-mounts-link-{}", std::process::id()));
    let real = root.join("real");
    let link = root.join("link");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&real).expect("建目录");
    std::os::unix::fs::symlink(&real, &link).expect("建软链");

    // 表里那条按内核的写法给：真实路径。
    let canonical = fs::canonicalize(&real).expect("解真实路径");
    let mounts = vec![MountEntry {
        mountpoint: canonical.join("share"),
        source: "//user@host/share".into(),
        fs_type: "smbfs".into(),
        capacity: None,
    }];

    assert!(
        mount_present(&mounts, &link.join("share")),
        "经软链写出来的挂载点要能对上表里的真实路径"
    );

    let _ = fs::remove_file(&link);
    let _ = fs::remove_dir_all(&root);
}

/// 读本机挂载表：条数、路径形状、文件系统类型都要成立。
///
/// 这一条真正的目标是布局漂移。若 `StatFs` 的字段偏移与系统头文件对不上，
/// 路径会读成空串或乱码，而函数依然返回 `Some`——靠「是不是 None」测不出来。
#[cfg(target_os = "macos")]
#[test]
fn reads_the_real_table_with_sane_paths() {
    let mounts = read().expect("本机挂载表应当读得出来");
    assert!(!mounts.is_empty(), "至少根文件系统在表里");

    for item in &mounts {
        let path = item.mountpoint.to_string_lossy();
        assert!(
            path.starts_with('/'),
            "挂载点必须是绝对路径，读到的是 {path:?}"
        );
        assert!(
            !item.fs_type.is_empty() && item.fs_type.is_ascii(),
            "文件系统类型读成了 {:?}",
            item.fs_type
        );
    }

    assert!(
        mounts
            .iter()
            .any(|item| item.mountpoint == Path::new("/") && item.fs_type == "apfs"),
        "根文件系统应当是 apfs"
    );

    // SMB 挂载的来源形如 `//user@host/share`。这条专门验 `f_mntfromname` 的偏移：
    // 共享名里可能带百分号编码与空格，偏移错一位就会读成半截或乱码。
    for item in mounts.iter().filter(|item| item.fs_type == "smbfs") {
        assert!(
            item.source.starts_with("//"),
            "smbfs 的来源应当是 //主机/共享，读到的是 {:?}",
            item.source
        );
    }
}
