//! 改共享名后能否接管旧连接的判定。

use mooring_platform_win::connect::same_host_other_share;

#[test]
fn the_same_server_with_another_share_can_be_taken_over() {
    assert!(same_host_other_share(
        r"\\192.0.2.10\Test",
        "192.0.2.10",
        "personal_folder",
        None
    ));
    // 大小写不同仍是同一个共享，不算「另一个」。
    assert!(!same_host_other_share(
        r"\\192.0.2.10\Personal_Folder",
        "192.0.2.10",
        "personal_folder",
        None
    ));
}

/// 服务器换了名字写法，仍是同一台：配置写 IP、盘符上连着机器名。
#[test]
fn the_servers_other_name_is_the_same_server() {
    assert!(same_host_other_share(
        r"\\NAS-59F\Test",
        "192.0.2.10",
        "personal_folder",
        Some("NAS-59F")
    ));
}

#[test]
fn another_server_is_left_alone() {
    assert!(!same_host_other_share(
        r"\\192.0.2.11\Test",
        "192.0.2.10",
        "personal_folder",
        None
    ));
}

#[test]
fn an_unreadable_remote_is_left_alone() {
    assert!(!same_host_other_share("not-a-remote", "192.0.2.10", "x", None));
    assert!(!same_host_other_share("", "192.0.2.10", "x", None));
}
