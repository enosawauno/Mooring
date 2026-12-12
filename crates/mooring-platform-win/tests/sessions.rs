//! 会话查询的解析与账号比较。真正调 `Get-SmbConnection` 的部分只在 Windows 上跑。

use mooring_platform_win::sessions::{is_local_identity, parse, quote, same_account, users};

/// 实机用例：先 `net use \\127.0.0.1\TestRange` 造一条连接，再跑这条。
/// 复用分支全靠这一步读出占用账号；读不出来，1219 就永远只能停在冲突卡片。
#[test]
#[ignore = "要连本机 SMB 服务，手动执行"]
fn the_occupying_account_is_readable() {
    let names = users("127.0.0.1");
    println!("{names:?}");
    assert!(!names.is_empty(), "本机有连接时必须能读出账号");
}

/// 实机用例：先 `net use \\127.0.0.1\TestRange` 造连接，再跑这条。
///
/// 只断言「报告了被断开的连接」：`Get-SmbConnection` 是机器级视图，而 `net use /delete`
/// 只作用于当前登录会话——换一个会话跑（例如经 SSH 调起）时，断开别人的连接会报 2250。
/// 真正的落地要同一会话里用 `net use` 复核。
#[test]
#[ignore = "要连本机 SMB 服务，手动执行"]
fn disconnecting_reports_the_cleared_connections() {
    let before = users("127.0.0.1");
    assert!(!before.is_empty(), "跑之前要先有一条连接");
    let cleared = mooring_platform_win::sessions::disconnect("127.0.0.1").expect("断开不该失败");
    println!("cleared: {cleared:?}");
    assert!(!cleared.is_empty(), "至少要报告一条被断开的连接");
}

#[test]
fn only_complete_session_lines_survive() {
    let rows = parse(
        "192.0.2.10|share-a|EXAMPLE\\local\n\
         坏行\n\
         192.0.2.10|share-b|user\n",
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].share, "share-a");
    assert_eq!(rows[0].user, "EXAMPLE\\local");
    assert_eq!(rows[1].user, "user");
}

#[test]
fn a_quote_in_the_host_cannot_break_the_script() {
    assert_eq!(quote("nas'x"), "nas''x");
}

#[test]
fn the_same_account_in_three_spellings_is_one_account() {
    assert!(same_account("NAS\\enosawa", "enosawa"));
    assert!(same_account("enosawa@nas", "enosawa"));
    assert!(same_account("ENOSAWA", "enosawa"));
}

#[test]
fn a_different_account_is_not_the_same_account() {
    assert!(!same_account("NAS\\enosawa", "enosawa2"));
    assert!(!same_account("NAS\\guest", "enosawa"));
}

#[test]
fn an_empty_name_matches_nothing() {
    assert!(!same_account("", ""));
    assert!(!same_account("NAS\\", "enosawa"));
}

#[test]
fn a_session_under_the_machine_name_is_the_local_account() {
    assert!(is_local_identity("DESKTOP-TEST\\Analyst", "DESKTOP-TEST"));
    assert!(is_local_identity("desktop-test\\Analyst", "DESKTOP-TEST"));
}

#[test]
fn a_server_account_is_not_a_local_identity() {
    assert!(!is_local_identity("NAS\\enosawa", "DESKTOP-TEST"));
    assert!(!is_local_identity("Analyst", "DESKTOP-TEST"));
    assert!(!is_local_identity("DESKTOP-TEST\\Analyst", ""), "机器名未知时不能乱断");
}
