//! 「这个挂载点上是不是目标那个共享」的判据。

use std::path::{Path, PathBuf};

use mooring_core::platform::{mount_present_for, MountEntry};

fn entry(mountpoint: &str, source: &str) -> MountEntry {
    MountEntry {
        mountpoint: PathBuf::from(mountpoint),
        source: source.to_string(),
        fs_type: "smb".to_string(),
        capacity: None,
    }
}

#[test]
fn a_letter_holding_another_share_is_not_this_share() {
    let table = vec![entry("W:", r"\\192.0.2.10\Test")];
    assert!(!mount_present_for(
        &table,
        "192.0.2.10",
        "personal_folder",
        Path::new("W:")
    ));
}

#[test]
fn the_same_share_at_the_same_letter_counts() {
    let table = vec![entry("W:", r"\\192.0.2.10\Personal_Folder")];
    assert!(mount_present_for(
        &table,
        "192.0.2.10",
        "personal_folder",
        Path::new("W:")
    ));
}

#[test]
fn an_empty_letter_is_not_present() {
    let table = vec![entry("X:", r"\\192.0.2.10\personal_folder")];
    assert!(!mount_present_for(
        &table,
        "192.0.2.10",
        "personal_folder",
        Path::new("W:")
    ));
}

#[test]
fn an_unreadable_source_keeps_the_old_answer() {
    // 解不出远端时按「在」算：宁可维持现状，也不要判成没挂去重挂一遍。
    let table = vec![entry("W:", "not-a-remote")];
    assert!(mount_present_for(
        &table,
        "192.0.2.10",
        "personal_folder",
        Path::new("W:")
    ));
}
