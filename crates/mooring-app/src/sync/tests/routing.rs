use mooring_cli::SyncBackend;

use super::routing::choose_port;

#[test]
fn webdav_default_falls_back_to_443_when_5006_is_unreachable() {
    let reachable_none = |_: u16| false;
    let only_443 = |port: u16| port == 443;
    let both = |_: u16| true;

    assert_eq!(
        choose_port(SyncBackend::Webdav, 5006, &only_443),
        443,
        "5006 不通且 443 可达时回退到 443"
    );
    assert_eq!(
        choose_port(SyncBackend::Webdav, 5006, &both),
        5006,
        "5006 可达时保持默认端口"
    );
    assert_eq!(
        choose_port(SyncBackend::Webdav, 5006, &reachable_none),
        5006,
        "两个端口都不可达时保留原端口让错误指向用户填的值"
    );
}

#[test]
fn other_protocols_and_custom_ports_are_not_rewritten() {
    let only_443 = |port: u16| port == 443;
    assert_eq!(choose_port(SyncBackend::Webdav, 8443, &only_443), 8443);
    assert_eq!(choose_port(SyncBackend::Smb, 445, &only_443), 445);
    assert_eq!(choose_port(SyncBackend::Sftp, 21, &only_443), 21);
}
