//! 事件源的冒烟测试。
//!
//! 真机改网络不在测试范围里：那会打断正在用的连接，而且没法稳定重现。这里只验两件能验的
//! 事——注册能不能成、`poll` 会不会按给定的等待上限回来。注册失败时实现会固定报 `Closed`，
//! 所以「不是 `Closed`」就等于「系统接受了这次注册」。

#[cfg(windows)]
#[test]
fn registration_succeeds_and_poll_returns_within_the_wait() {
    use std::time::{Duration, Instant};

    use mooring_core::{EventPoll, EventSource};
    use mooring_platform_win::watch::InterfaceWatcher;

    let source = InterfaceWatcher::new();
    let started = Instant::now();
    let polled = source.poll(Duration::from_millis(200));
    let waited = started.elapsed();

    assert_ne!(
        polled,
        EventPoll::Closed,
        "注册失败会让这个实现报关闭；那样上层就只能退化为纯轮询"
    );
    assert!(
        waited < Duration::from_secs(5),
        "poll 必须按等待上限回来，否则关闭时会把整个进程拖住，实际 {waited:?}"
    );
}
