//! 目录事件监听：macOS `FSEvents` 裸 FFI。
//!
//! 只监听一个源目录，事件只标脏目录，不合并、不计时——防抖 5 秒与「整任务脏」的处置在上层。
//! 不用第三方 crate：`FSEvents` 是 CoreServices 框架里的 C API，按既有 `#[link]` 方式直接调。
//!
//! 三条判据来自目录监听的架构契约：
//! - 建立失败返回 `Err`，不降级成轮询；
//! - 缓冲区丢失（`UserDropped`/`KernelDropped`/`MustScanSubDirs`）报 `Overflow`；
//! - 根目录被移走或删除（`RootChanged`）报 `Closed` 并锁死，之后一直报 `Closed`。
//!
//! 回调跑在系统派发队列上，跨 FFI 边界只做一次 `send`，不解析也不展开。上下文指向堆上的
//! 发送端，`Drop` 里先停流再释放，保证回调不再碰已释放内存。

use mooring_core::DirPoll;

/// 把 FSEvents 的事件标志翻成三态。
///
/// 根目录没了优先于缓冲区丢失：前者是永久状态（之后不会再有任何事件），必须报 `Closed`
/// 让上层停用；后者只是漏了增量，上层标整任务脏后照样继续监听。
pub fn classify_flags(flags: u32, path: &std::path::Path) -> DirPoll {
    if flags & EVENT_FLAG_ROOT_CHANGED != 0 {
        return DirPoll::Closed;
    }
    if flags
        & (EVENT_FLAG_MUST_SCAN_SUBDIRS | EVENT_FLAG_USER_DROPPED | EVENT_FLAG_KERNEL_DROPPED)
        != 0
    {
        return DirPoll::Overflow;
    }
    DirPoll::Dirty(path.to_path_buf())
}

/// `kFSEventStreamCreateFlagWatchRoot`：根目录被删除/移走时给通知。
pub const CREATE_FLAG_WATCH_ROOT: u32 = 0x0000_0004;
/// `kFSEventStreamCreateFlagNoDefer`：延迟窗口内没新事件就立即投递。
pub const CREATE_FLAG_NO_DEFER: u32 = 0x0000_0002;

pub const EVENT_FLAG_MUST_SCAN_SUBDIRS: u32 = 0x0000_0001;
pub const EVENT_FLAG_USER_DROPPED: u32 = 0x0000_0002;
pub const EVENT_FLAG_KERNEL_DROPPED: u32 = 0x0000_0004;
pub const EVENT_FLAG_ROOT_CHANGED: u32 = 0x0000_0020;

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
    use std::time::Duration;

    use mooring_core::{DirEventSource, DirPoll, WatchError};

    use super::{
        CREATE_FLAG_NO_DEFER, CREATE_FLAG_WATCH_ROOT, EVENT_FLAG_KERNEL_DROPPED,
        EVENT_FLAG_MUST_SCAN_SUBDIRS, EVENT_FLAG_ROOT_CHANGED, EVENT_FLAG_USER_DROPPED,
    };

    type CFAllocatorRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFIndex = isize;
    type DispatchQueue = *mut c_void;
    type FSEventStreamRef = *mut c_void;

    #[repr(C)]
    struct FSEventStreamContext {
        version: CFIndex,
        info: *mut c_void,
        retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
        release: Option<unsafe extern "C" fn(*const c_void)>,
        copy_description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    }

    type FSEventStreamCallback = unsafe extern "C" fn(
        stream_ref: *const c_void,
        client_callback_info: *mut c_void,
        num_events: usize,
        event_paths: *mut c_void,
        event_flags: *const u32,
        event_ids: *const u64,
    );

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithFileSystemRepresentation(
            allocator: CFAllocatorRef,
            buffer: *const c_char,
        ) -> CFStringRef;
        fn CFArrayCreate(
            allocator: CFAllocatorRef,
            values: *const *const c_void,
            num_values: CFIndex,
            callbacks: *const c_void,
        ) -> CFArrayRef;
        fn CFRelease(cf: *const c_void);
        static kCFTypeArrayCallBacks: u8;
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn FSEventStreamCreate(
            allocator: CFAllocatorRef,
            callback: FSEventStreamCallback,
            context: *mut FSEventStreamContext,
            paths_to_watch: CFArrayRef,
            since_when: u64,
            latency: f64,
            flags: u32,
        ) -> FSEventStreamRef;
        fn FSEventStreamSetDispatchQueue(stream: FSEventStreamRef, queue: DispatchQueue);
        fn FSEventStreamStart(stream: FSEventStreamRef) -> u8;
        fn FSEventStreamStop(stream: FSEventStreamRef);
        fn FSEventStreamInvalidate(stream: FSEventStreamRef);
        fn FSEventStreamRelease(stream: FSEventStreamRef);
    }

    #[link(name = "System")]
    extern "C" {
        fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> DispatchQueue;
        fn dispatch_sync_f(
            queue: DispatchQueue,
            context: *mut c_void,
            work: unsafe extern "C" fn(*mut c_void),
        );
        fn dispatch_release(object: *mut c_void);
    }

    unsafe extern "C" fn drain_marker(_: *mut c_void) {}

    /// 从当前时刻开始收事件，不补历史。
    const SINCE_NOW: u64 = 0xFFFF_FFFF_FFFF_FFFF;
    /// 系统的批量延迟：小一点保证响应，真正的 5 秒防抖在上层。
    const LATENCY_SECONDS: f64 = 0.05;

    unsafe extern "C" fn on_events(
        _stream: *const c_void,
        info: *mut c_void,
        num_events: usize,
        event_paths: *mut c_void,
        event_flags: *const u32,
        _event_ids: *const u64,
    ) {
        if info.is_null() || num_events == 0 || event_paths.is_null() || event_flags.is_null() {
            return;
        }
        let sender = &*(info as *const Sender<DirPoll>);
        let paths = event_paths as *const *const c_char;
        for index in 0..num_events {
            let flags = *event_flags.add(index);
            if flags & EVENT_FLAG_ROOT_CHANGED != 0 {
                let _ = sender.send(DirPoll::Closed);
                continue;
            }
            if flags
                & (EVENT_FLAG_MUST_SCAN_SUBDIRS
                    | EVENT_FLAG_USER_DROPPED
                    | EVENT_FLAG_KERNEL_DROPPED)
                != 0
            {
                let _ = sender.send(DirPoll::Overflow);
                continue;
            }
            let raw = *paths.add(index);
            if raw.is_null() {
                continue;
            }
            let bytes = CStr::from_ptr(raw).to_bytes();
            let path = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
            let _ = sender.send(DirPoll::Dirty(path));
        }
    }

    /// `FSEvents` 目录监听源。
    pub struct FsDirectoryWatcher {
        stream: FSEventStreamRef,
        queue: DispatchQueue,
        context: *mut Sender<DirPoll>,
        rx: Receiver<DirPoll>,
        closed: AtomicBool,
    }

    // 两个裸指针只在本类型内使用：一个是不透明流句柄，一个是自建的发送端。
    unsafe impl Send for FsDirectoryWatcher {}

    impl FsDirectoryWatcher {
        fn close(&self, poll: DirPoll) -> DirPoll {
            self.closed.store(true, Ordering::SeqCst);
            poll
        }
    }

    impl DirEventSource for FsDirectoryWatcher {
        fn poll(&self, wait: Duration) -> DirPoll {
            if self.closed.load(Ordering::SeqCst) {
                return DirPoll::Closed;
            }
            match self.rx.recv_timeout(wait) {
                Ok(DirPoll::Closed) => self.close(DirPoll::Closed),
                Ok(poll) => poll,
                Err(RecvTimeoutError::Timeout) => DirPoll::Idle,
                // 发送端不该比这里活得久；真断了说明监听已经不在了。
                Err(RecvTimeoutError::Disconnected) => self.close(DirPoll::Closed),
            }
        }
    }

    impl Drop for FsDirectoryWatcher {
        fn drop(&mut self) {
            if !self.stream.is_null() {
                unsafe {
                    FSEventStreamStop(self.stream);
                    FSEventStreamInvalidate(self.stream);
                    FSEventStreamRelease(self.stream);
                }
                self.stream = ptr::null_mut();
            }
            if !self.queue.is_null() {
                // Invalidate 之后不会再有新回调入队，但队列里可能还压着已经在途的块。
                // 先同步排空，再释放队列与上下文，否则回调踩到已释放的发送端会崩。
                unsafe {
                    dispatch_sync_f(self.queue, ptr::null_mut(), drain_marker);
                    dispatch_release(self.queue);
                }
                self.queue = ptr::null_mut();
            }
            if !self.context.is_null() {
                unsafe { drop(Box::from_raw(self.context)) };
                self.context = ptr::null_mut();
            }
        }
    }

    /// 监听一个已经存在的目录。目录不存在或启动失败都返回 `Err`，不降级成轮询。
    pub fn watch_directory(path: &Path) -> Result<Box<dyn DirEventSource>, WatchError> {
        if !path.is_dir() {
            return Err(WatchError(format!(
                "不是目录或不存在：{}",
                path.display()
            )));
        }
        // 非 UTF-8 路径字节原样传给系统，不经过 `String`。
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| WatchError("路径里含 NUL 字节".to_string()))?;
        unsafe {
            let cf_path = CFStringCreateWithFileSystemRepresentation(ptr::null(), c_path.as_ptr());
            if cf_path.is_null() {
                return Err(WatchError(format!("转不了路径：{}", path.display())));
            }
            let values = [cf_path];
            let array = CFArrayCreate(
                ptr::null(),
                values.as_ptr() as *const *const c_void,
                1,
                &kCFTypeArrayCallBacks as *const u8 as *const c_void,
            );
            CFRelease(cf_path);
            if array.is_null() {
                return Err(WatchError("建不了监听路径表".to_string()));
            }

            let (tx, rx) = channel();
            let context_ptr = Box::into_raw(Box::new(tx));
            let mut context = FSEventStreamContext {
                version: 0,
                info: context_ptr as *mut c_void,
                retain: None,
                release: None,
                copy_description: None,
            };
            let stream = FSEventStreamCreate(
                ptr::null(),
                on_events,
                &mut context,
                array,
                SINCE_NOW,
                LATENCY_SECONDS,
                CREATE_FLAG_WATCH_ROOT | CREATE_FLAG_NO_DEFER,
            );
            CFRelease(array);
            if stream.is_null() {
                drop(Box::from_raw(context_ptr));
                return Err(WatchError("FSEvents 流创建失败".to_string()));
            }

            let label = CString::new("mooring.sync.watch")
                .map_err(|_| WatchError("队列名含 NUL".to_string()))?;
            let queue = dispatch_queue_create(label.as_ptr(), ptr::null());
            if queue.is_null() {
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
                drop(Box::from_raw(context_ptr));
                return Err(WatchError("建不了派发队列".to_string()));
            }
            FSEventStreamSetDispatchQueue(stream, queue);
            if FSEventStreamStart(stream) == 0 {
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
                dispatch_release(queue);
                drop(Box::from_raw(context_ptr));
                return Err(WatchError("FSEvents 启动失败".to_string()));
            }
            Ok(Box::new(FsDirectoryWatcher {
                stream,
                queue,
                context: context_ptr,
                rx,
                closed: AtomicBool::new(false),
            }))
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos_impl::{watch_directory, FsDirectoryWatcher};

/// 非 macOS 构建（例如为另一端做静态检查）没有 FSEvents，如实报错。
#[cfg(not(target_os = "macos"))]
pub fn watch_directory(path: &std::path::Path) -> Result<Box<dyn mooring_core::DirEventSource>, mooring_core::WatchError> {
    let _ = path;
    Err(mooring_core::WatchError("FSEvents 只在 macOS 上可用".to_string()))
}
