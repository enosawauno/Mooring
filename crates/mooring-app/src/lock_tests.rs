//! 锁的会话状态：一次运行只从「锁着」走到「开着」。
//!
//! 这条规则是跨窗口的——主窗口解锁之后，菜单栏面板是另一个前端上下文，不该再被问
//! 一遍密码。写错的表现是面板永远停在输密码那一屏，人只会说「还是锁着的」，
//! 不会想到去查一个原子标志，所以单独立一个测试文件看着它。

use super::Session;

#[test]
fn a_session_stops_asking_once_it_is_open() {
    let session = Session::new();
    assert!(!session.is_open(), "还没解过，启动时要问密码");
    assert!(
        session.open(),
        "第一次解开要报告状态变化，好让这次变化广播出去"
    );
    assert!(
        session.is_open(),
        "同一个进程里解过一次，另一个界面不该再被问"
    );
    // 第二次报告为假：调用方据此决定不重复广播，免得已经进界面的窗口再重绘一遍。
    assert!(!session.open(), "已经开着，再报一次就不是变化了");
}
