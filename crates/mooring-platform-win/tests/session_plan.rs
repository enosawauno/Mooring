//! 「一台服务器一套身份」的判定。
//!
//! 这里锁的是顺序：先看有没有同账号会话（复用），再看是不是本机身份（可断），
//! 最后才落到「新建」。判定错了的代价分别是：多一条重复会话（1219 回来）、
//! 断掉别人正在用的服务器会话、或者把一个本来能复用的卷判成冲突。

use mooring_platform_win::session::{plan, Plan};

fn row(server: &str, user: &str) -> (String, String) {
    (server.to_string(), user.to_string())
}

const HOST: &str = "192.0.2.10";
const ALIAS: &str = "NAS-59F";
const USER: &str = "enosawa";
const COMPUTER: &str = "DESKTOP-TEST";

#[test]
fn no_connection_means_build_one_on_the_configured_name() {
    assert_eq!(
        plan(HOST, Some(ALIAS), &[], USER, COMPUTER),
        Plan::Establish(HOST.to_string())
    );
}

#[test]
fn a_session_on_the_configured_name_is_reused() {
    assert_eq!(
        plan(HOST, Some(ALIAS), &[row(HOST, "NAS\\enosawa")], USER, COMPUTER),
        Plan::Reuse(HOST.to_string())
    );
}

/// 会话只建在机器名上时，后续就该继续用机器名：换回 IP 等于再开一条身份。
#[test]
fn a_session_on_the_alias_is_reused_under_the_alias() {
    assert_eq!(
        plan(HOST, Some(ALIAS), &[row(ALIAS, "enosawa")], USER, COMPUTER),
        Plan::Reuse(ALIAS.to_string())
    );
}

#[test]
fn the_configured_name_wins_when_both_names_have_our_session() {
    assert_eq!(
        plan(
            HOST,
            Some(ALIAS),
            &[row(ALIAS, "enosawa"), row(HOST, "enosawa@nas")],
            USER,
            COMPUTER
        ),
        Plan::Reuse(HOST.to_string())
    );
}

#[test]
fn the_local_identity_is_the_only_one_we_may_drop() {
    assert_eq!(
        plan(
            HOST,
            Some(ALIAS),
            &[row(HOST, "DESKTOP-TEST\\Analyst")],
            USER,
            COMPUTER
        ),
        Plan::DropLocal(HOST.to_string())
    );
}

#[test]
fn another_server_account_is_left_to_the_user() {
    assert_eq!(
        plan(HOST, Some(ALIAS), &[row(HOST, "someone-else")], USER, COMPUTER),
        Plan::Conflict("someone-else".to_string())
    );
}

#[test]
fn a_same_account_session_beats_an_unknown_one() {
    // 连接表里同时有一条同账号、一条读不到账号的：复用同账号那条，不去猜另一条。
    assert_eq!(
        plan(
            HOST,
            Some(ALIAS),
            &[row(HOST, ""), row(HOST, "enosawa")],
            USER,
            COMPUTER
        ),
        Plan::Reuse(HOST.to_string())
    );
}

#[test]
fn connections_to_another_server_are_ignored() {
    assert_eq!(
        plan(
            HOST,
            Some(ALIAS),
            &[row("192.0.2.99", "enosawa")],
            USER,
            COMPUTER
        ),
        Plan::Establish(HOST.to_string())
    );
}

#[test]
fn a_connection_without_an_account_is_not_evidence_of_ours() {
    assert_eq!(
        plan(HOST, None, &[row(HOST, "")], USER, COMPUTER),
        Plan::Establish(HOST.to_string())
    );
}
