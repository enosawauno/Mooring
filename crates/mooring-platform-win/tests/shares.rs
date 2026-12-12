//! 扫描共享前所有能离线判定的结论：路径拼接、主机归属、共享类型过滤、返回码分类。

use mooring_platform_win::shares::{
    belongs_to, cancel_connections_to, classify, classify_enumerate, connection_remotes, ipc_path,
    list, listable, visible_names, ShareError, SCAN_TIMEOUT,
};

#[test]
fn ipc_path_cleans_the_host() {
    assert_eq!(ipc_path(" nas.lan "), "\\\\nas.lan\\IPC$");
    assert_eq!(ipc_path("\\\\nas.lan\\"), "\\\\nas.lan\\IPC$");
}

#[test]
fn a_similar_host_name_does_not_match() {
    assert!(belongs_to("\\\\nas.lan\\media", "nas.lan"));
    assert!(
        !belongs_to("\\\\nas.lan2\\media", "nas.lan"),
        "前缀相同的主机是另一台服务器，不能当成同一条会话"
    );
    assert!(belongs_to("\\\\NAS.LAN\\IPC$", "nas.lan"), "UNC 不区分大小写");
    assert!(!belongs_to("", "nas.lan"));
}

#[test]
fn only_plain_disk_shares_are_listed() {
    let rows = vec![
        ("media".to_string(), 0),
        ("C$".to_string(), 0x8000_0000),
        ("ADMIN$".to_string(), 0x8000_0000),
        ("IPC$".to_string(), 3),
        ("Printer1".to_string(), 1),
        ("扫描 共享".to_string(), 0),
    ];
    assert_eq!(visible_names(&rows), vec!["media", "扫描 共享"]);
}

#[test]
fn special_and_temporary_shares_are_hidden() {
    assert!(listable(0));
    assert!(!listable(0x8000_0000), "隐藏共享不该出现在选择列表里");
    assert!(
        !listable(0x4000_0000),
        "系统临时共享与隐藏共享一样不该出现在选择列表里"
    );
    assert!(!listable(3), "IPC 不是可挂载的共享");
}

#[test]
fn names_are_deduped_ignoring_case() {
    let rows = vec![
        ("Media".to_string(), 0),
        ("media".to_string(), 0),
        ("".to_string(), 0),
    ];
    assert_eq!(visible_names(&rows), vec!["Media"]);
}

#[test]
fn a_credential_conflict_is_not_a_wrong_password() {
    assert_eq!(classify(1219), ShareError::Conflict);
    assert_eq!(classify(1326), ShareError::AuthRejected);
    assert_eq!(classify(86), ShareError::AuthRejected);
    assert_eq!(classify(1327), ShareError::AuthRejected);
}

#[test]
fn permission_denied_is_not_reported_as_auth_failure() {
    assert_eq!(classify(5), ShareError::Denied);
    assert_eq!(classify(5).message(), "账号已登录，但没有列出共享的权限");
}

#[test]
fn denial_over_an_existing_session_reads_as_a_conflict() {
    // 已有一条别的会话时，客户端不会再开第二条，回来的是 5。那不是「没权限列共享」，
    // 是「这台服务器上已经有一套身份」——处置方式完全不同。
    assert_eq!(classify_enumerate(5, true), ShareError::Conflict);
    assert_eq!(classify_enumerate(5, false), ShareError::Denied);
    assert_eq!(
        classify_enumerate(1326, true),
        ShareError::AuthRejected,
        "认证失败不能因为存在旧会话就被改判成冲突"
    );
}

#[test]
fn an_unreachable_host_is_not_a_bad_password() {
    for code in [51, 53, 64, 67, 1231, 1232, 1722, 50] {
        assert_eq!(classify(code), ShareError::HostDown, "返回码 {code}");
    }
}

#[test]
fn unknown_codes_stay_unknown() {
    assert_eq!(classify(1234), ShareError::Other);
}

/// 实机用例：本机一定有一条到自己的会话，走的是「原本就有连接」那条分支；
/// 回环地址没有现成会话，走的是「建一条、用完拆掉」那条。两边都要能出结果。
#[test]
#[ignore = "要连本机 SMB 服务，手动执行"]
fn scanning_the_local_machine_uses_the_current_identity() {
    for host in ["localhost", "127.0.0.1"] {
        let names = list(host, "", "", SCAN_TIMEOUT).unwrap_or_else(|err| {
            panic!("扫描 {host} 失败：{err:?}");
        });
        println!("{host}: {names:?}");
        assert!(
            names.iter().all(|name| !name.ends_with('$')),
            "隐藏共享不该出现在选择列表里：{names:?}"
        );
    }
}

/// 实机用例：先 `net use \\127.0.0.1\TestRange` 造连接，再跑这条。
/// 自动断开走的是进程内取消，删完还要复核——报告成功但连接还在是最坏的结果。
#[test]
#[ignore = "要连本机 SMB 服务，手动执行"]
fn cancelling_clears_this_sessions_connections() {
    let before = connection_remotes("127.0.0.1").expect("应能读出连接表");
    assert!(!before.is_empty(), "跑之前要先有一条连接");
    assert!(cancel_connections_to("127.0.0.1"), "取消后复核必须为空");
    assert!(connection_remotes("127.0.0.1")
        .unwrap_or_default()
        .is_empty());
}

/// 超时必须是个有限值：界面按它显示「扫描中」，`Duration::MAX` 会让界面永远转下去。
#[test]
fn the_scan_budget_is_bounded() {
    assert!(SCAN_TIMEOUT.as_secs() >= 1 && SCAN_TIMEOUT.as_secs() <= 10);
}
