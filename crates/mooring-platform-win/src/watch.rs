//! 事件源：网络接口变化。
//!
//! 用系统的接口变更通知（`NotifyIpInterfaceChange`），不自己解析适配器表。理由是这套判据
//! 只需要回答一个问题——「网络可能变了，要不要马上重探一次」——而不是「变成什么样了」。
//! 回调里连 `Row` 都不读：读它要按位解析一长串带联合体的结构体，一处置错就静默给出错误的
//! 地址；而多探一次只花一个会话，漏一次却要等满整个巡检周期。
//!
//! 三条边界：
//!
//! 注册失败就如实报 `Closed`（调用方据此退化为纯轮询），不假装「暂时没事」——那会让上层
//! 永远等下去。
//!
//! 回调跑在系统线程上，绝不能让它展开：里面只做一次 `send`，失败就丢掉。
//!
//! 上下文指向一个堆上的发送端，取消注册之后才释放：系统保证 `CancelMibChangeNotify2`
//! 返回后不再回调，反过来的顺序会让回调踩到已释放的内存。

#[cfg(not(windows))]
pub use portable::InterfaceWatcher;

/// 桌面以外的平台不存在这套接口。保留同名类型，让上层两端同形。
///
/// 整块放在模块里而不是逐个 `cfg`：两个 `use` 在 Windows 上会被裁掉，散在文件顶部就会
/// 变成「未使用的导入」，而这条告警在两端编译时才看得见。
#[cfg(not(windows))]
mod portable {
    use std::time::Duration;

    use mooring_core::{EventPoll, EventSource};

    /// 没有事件源，第一次 `poll` 就如实报关闭。
    pub struct InterfaceWatcher {
        _private: (),
    }

    impl InterfaceWatcher {
        pub fn new() -> Self {
            InterfaceWatcher { _private: () }
        }
    }

    impl Default for InterfaceWatcher {
        fn default() -> Self {
            Self::new()
        }
    }

    impl EventSource for InterfaceWatcher {
        fn poll(&self, _wait: Duration) -> EventPoll {
            EventPoll::Closed
        }
    }
}

#[cfg(windows)]
pub use windows_impl::InterfaceWatcher;

#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
    use std::time::Duration;

    use mooring_core::{EventPoll, EventSource, WatchEvent};

    /// 所有地址族。只关心 IPv4 会漏掉 VPN 分配的 v6 地址变化。
    const AF_UNSPEC: u16 = 0;

    /// 回调签名里的后两个参数一律不用：`Row` 的内容与通知类型都不影响「该重探了」这个结论。
    type ChangeCallback = unsafe extern "system" fn(*mut c_void, *const c_void, i32);

    #[link(name = "iphlpapi")]
    extern "system" {
        fn NotifyIpInterfaceChange(
            family: u16,
            callback: ChangeCallback,
            context: *mut c_void,
            initial_notification: u8,
            handle: *mut *mut c_void,
        ) -> u32;
        fn CancelMibChangeNotify2(handle: *mut c_void) -> u32;
    }

    /// 系统线程上的回调。
    ///
    /// 只投递一个「变了」，不做判定也不解析参数。跨 FFI 边界绝对不能展开，
    /// 所以这里除了 `send` 什么都不做。
    unsafe extern "system" fn on_change(context: *mut c_void, _row: *const c_void, _kind: i32) {
        if context.is_null() {
            return;
        }
        let sender = &*(context as *const Sender<()>);
        let _ = sender.send(());
    }

    /// 靠系统的接口变更通知报「网络变了」。
    pub struct InterfaceWatcher {
        handle: *mut c_void,
        context: *mut Sender<()>,
        rx: Receiver<()>,
        /// 注册失败之后固定报关闭，不再反复尝试一条走不通的路。
        closed: bool,
    }

    // 两个裸指针只在这个类型自己手里用：一个是不透明句柄，一个是自建的发送端。
    unsafe impl Send for InterfaceWatcher {}

    impl InterfaceWatcher {
        pub fn new() -> Self {
            let (tx, rx) = channel();
            let context = Box::into_raw(Box::new(tx));
            let mut handle: *mut c_void = ptr::null_mut();
            let rc = unsafe {
                NotifyIpInterfaceChange(AF_UNSPEC, on_change, context as *mut c_void, 0, &mut handle)
            };
            if rc != 0 {
                // 注册没成，上下文没人会用，当场收回。
                unsafe { drop(Box::from_raw(context)) };
                return InterfaceWatcher {
                    handle: ptr::null_mut(),
                    context: ptr::null_mut(),
                    rx,
                    closed: true,
                };
            }
            InterfaceWatcher {
                handle,
                context,
                rx,
                closed: false,
            }
        }
    }

    impl Default for InterfaceWatcher {
        fn default() -> Self {
            Self::new()
        }
    }

    impl EventSource for InterfaceWatcher {
        fn poll(&self, wait: Duration) -> EventPoll {
            if self.closed {
                return EventPoll::Closed;
            }
            match self.rx.recv_timeout(wait) {
                Ok(()) => EventPoll::Event(WatchEvent::NetworkChanged),
                Err(RecvTimeoutError::Timeout) => EventPoll::Idle,
                // 发送端不该比这里活得久；真断开了说明注册已经不在了，如实报关闭。
                Err(RecvTimeoutError::Disconnected) => EventPoll::Closed,
            }
        }
    }

    impl Drop for InterfaceWatcher {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe { CancelMibChangeNotify2(self.handle) };
                self.handle = ptr::null_mut();
            }
            if !self.context.is_null() {
                // 取消返回之后不会再回调，此时收回上下文才是安全的。
                unsafe { drop(Box::from_raw(self.context)) };
                self.context = ptr::null_mut();
            }
        }
    }
}
