//! 改挂载点时的拆卸判定。
//!
//! 真正的卸载要过平台层（Windows 走 WNetCancelConnection2、macOS 走 umount -f），
//! 测试里造不出「旧盘符还挂着」的现场，所以这里只锁判断本身：改了什么才该拆、
//! 什么情况下什么都不做。拆错一条的代价是用户正在用的盘符断掉，所以反向用例
//! 比正向用例更重要。

use super::mount_to_release;

#[test]
fn a_changed_mountpoint_releases_the_old_one() {
    assert_eq!(
        mount_to_release(Some("Z:"), "Y:"),
        Some("Z:".to_string()),
        "换了盘符就得把旧的拆掉，否则一台服务器占两个盘"
    );
}

#[test]
fn an_unchanged_mountpoint_is_left_alone() {
    assert_eq!(
        mount_to_release(Some("Y:"), "Y:"),
        None,
        "只改了账号或间隔时不能碰挂载"
    );
}

#[test]
fn a_target_that_never_mounted_has_nothing_to_release() {
    assert_eq!(mount_to_release(None, "Y:"), None);
    assert_eq!(
        mount_to_release(Some(""), "Y:"),
        None,
        "空路径不能喂给卸载：那不是一条挂载"
    );
}
