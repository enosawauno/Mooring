use std::path::PathBuf;

use crate::sync::launch::{binary_name, find_cached_rclone_under};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mooring-rclone-cache-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

#[test]
fn dev_cache_finds_platform_binary_under_target_rclone() {
    let root = scratch("find");
    let dir = root
        .join("1.76.1")
        .join("darwin-arm64")
        .join("rclone-v1.76.1-osx-arm64");
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join(binary_name());
    std::fs::write(&binary, b"").unwrap();

    assert_eq!(
        find_cached_rclone_under(&root, "darwin-arm64"),
        Some(binary.clone())
    );
    assert_eq!(
        find_cached_rclone_under(&root, "windows-amd64"),
        None,
        "平台目录不对不能误拿另一端的二进制"
    );

    std::fs::remove_file(&binary).unwrap();
    assert_eq!(find_cached_rclone_under(&root, "darwin-arm64"), None);
    let _ = std::fs::remove_dir_all(&root);
}
