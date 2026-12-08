//! 事件源降级：没有事件源时必须是 `Closed`，不能是 `Idle`。
//!
//! 这个区别不是文字游戏：`Idle` 的语义是「再等等」，调用方会一直等下去；
//! `Closed` 才会让它退化成纯轮询。把没有事件源报成 `Idle`，等于让线程永久挂在那里，
//! 而界面看不出任何异常。

use std::time::Duration;

use mooring_core::{EventPoll, EventSource, Platform};
use mooring_platform_mac::{watch::NoEvents, MacPlatform};

#[test]
fn a_source_without_events_never_reports_idle() {
    let source = NoEvents;
    for _ in 0..3 {
        assert!(
            matches!(source.poll(Duration::from_millis(1)), EventPoll::Closed),
            "没有事件源时报 Idle 会让调用方一直等下去"
        );
    }
}

#[test]
fn the_platform_hands_out_a_closed_source_rather_than_none() {
    let platform = MacPlatform;
    assert!(
        matches!(
            platform.watch().poll(Duration::from_millis(1)),
            EventPoll::Closed
        ),
        "拿不到事件要给 Closed 的源，不能假装能收到事件"
    );
}
