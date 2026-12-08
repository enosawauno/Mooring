//! 事件源。
//!
//! 契约要求三种结果分开：`Event` / `Idle` / `Closed`。`Closed` 的含义是「这个平台没有
//! 事件源，调用方必须退化为纯轮询」，而不是「暂时没有事件」——混成一个，前者会让调用方
//! 永久等下去，后者会静默关掉事件驱动而没人发现。
//!
//! macOS 上还没接 `NWPathMonitor` 与唤醒通知，所以这里如实返回一个永远关闭的源。
//! 记一条待办：接的时候要连「唤醒瞬间网卡还没就绪」一起处理，事件只能当提示，不能当证据。

use std::time::Duration;

use mooring_core::{EventPoll, EventSource};

/// 没有事件源时用的空实现。
pub struct NoEvents;

impl EventSource for NoEvents {
    fn poll(&self, _wait: Duration) -> EventPoll {
        EventPoll::Closed
    }
}
