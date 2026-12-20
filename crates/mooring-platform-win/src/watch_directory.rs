//! 目录事件监听：Windows `ReadDirectoryChangesW` 裸 FFI。
//!
//! 一任务一条监听，只盯源目录及其子树；事件只报发生变更的那一级目录，不合并、不计时。
//! 防抖与「整任务脏」的处置在上层。
//!
//! 三条判据与 macOS 端一致：
//! - 打开目录失败返回 `Err`，不降级成轮询；
//! - 缓冲区装不下（`bytes_returned == 0` 或 `ERROR_NOTIFY_ENUM_DIR`）报 `Overflow`；
//! - 监听句柄失效或目录消失（读失败且不是溢出）报 `Closed` 并锁死。
//!
//! 阻塞读在独立线程里，必须用**重叠 I/O**：同步的 `ReadDirectoryChangesW` 挂起后
//! `CancelIoEx` 取消不掉，`Drop` 会永远等 join。句柄带 `FILE_FLAG_OVERLAPPED`、
//! 每次读带一个事件，取消时 `CancelIoEx` 让这次读以 `ERROR_OPERATION_ABORTED` 收尾。
//! 首次读在 `watch_directory` 返回前就已投递：线程发回 ready 之后才返回，保证调用方
//! 紧接着改文件不会落在监听的空窗里。

use mooring_core::DirPoll;

/// 变更事件里动作编号。重命名拆成旧名与改名后两条，上层按删除+新增处理。
pub const ACTION_ADDED: u32 = 1;
pub const ACTION_REMOVED: u32 = 2;
pub const ACTION_MODIFIED: u32 = 3;
pub const ACTION_RENAMED_OLD_NAME: u32 = 4;
pub const ACTION_RENAMED_NEW_NAME: u32 = 5;

/// 解析 `ReadDirectoryChangesW` 填好的缓冲区。
///
/// 每条记录是 12 字节头 + UTF-16 文件名，下一条的偏移在 `NextEntryOffset` 里，
/// 为 0 表示最后一条。只把变更所在的父目录报成脏目录——契约要的是「某目录变更」，
/// 不是逐文件清单。
pub fn parse_notify_buffer(buffer: &[u8], root: &std::path::Path) -> Vec<DirPoll> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset + 12 <= buffer.len() {
        let next = u32::from_ne_bytes([
            buffer[offset],
            buffer[offset + 1],
            buffer[offset + 2],
            buffer[offset + 3],
        ]) as usize;
        let action = u32::from_ne_bytes([
            buffer[offset + 4],
            buffer[offset + 5],
            buffer[offset + 6],
            buffer[offset + 7],
        ]);
        let name_len = u32::from_ne_bytes([
            buffer[offset + 8],
            buffer[offset + 9],
            buffer[offset + 10],
            buffer[offset + 11],
        ]) as usize;
        let avail = buffer.len().saturating_sub(offset + 12);
        let take = name_len.min(avail);
        let name_bytes = &buffer[offset + 12..offset + 12 + take];
        let units: Vec<u16> = name_bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let name = String::from_utf16_lossy(&units);

        let dirty = if name.is_empty() {
            root.to_path_buf()
        } else {
            match root.join(&name).parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
                _ => root.to_path_buf(),
            }
        };
        // 动作只决定「要不要报」：增删改与重命名都要触发同步，重命名拆成旧名与新名两条。
        let worthwhile = matches!(
            action,
            ACTION_ADDED
                | ACTION_REMOVED
                | ACTION_MODIFIED
                | ACTION_RENAMED_OLD_NAME
                | ACTION_RENAMED_NEW_NAME
        );
        if worthwhile && !out.contains(&DirPoll::Dirty(dirty.clone())) {
            out.push(DirPoll::Dirty(dirty));
        }

        if next == 0 || next < 12 {
            break;
        }
        offset += next;
    }
    out
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::Duration;

    use mooring_core::{DirEventSource, DirPoll, WatchError};

    const FILE_LIST_DIRECTORY: u32 = 0x0001;
    const FILE_SHARE_READ: u32 = 0x0001;
    const FILE_SHARE_WRITE: u32 = 0x0002;
    const FILE_SHARE_DELETE: u32 = 0x0004;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;

    const FILE_NOTIFY_CHANGE_FILE_NAME: u32 = 0x0000_0001;
    const FILE_NOTIFY_CHANGE_DIR_NAME: u32 = 0x0000_0002;
    const FILE_NOTIFY_CHANGE_ATTRIBUTES: u32 = 0x0000_0004;
    const FILE_NOTIFY_CHANGE_SIZE: u32 = 0x0000_0008;
    const FILE_NOTIFY_CHANGE_LAST_WRITE: u32 = 0x0000_0010;
    const FILE_NOTIFY_CHANGE_CREATION: u32 = 0x0000_0040;
    /// 文件名、目录名、属性、大小、修改时间、创建时间全看。
    const NOTIFY_FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE
        | FILE_NOTIFY_CHANGE_CREATION;

    /// 缓冲区放不下这次变更：系统把结果标成「目录内枚举已过期」。
    const ERROR_NOTIFY_ENUM_DIR: u32 = 1022;
    /// 重叠读已投递、结果还没就绪。
    const ERROR_IO_PENDING: u32 = 997;
    const INFINITE: u32 = 0xFFFF_FFFF;
    /// `OVERLAPPED.Internal` 上的 NTSTATUS 待完成标记。
    const STATUS_PENDING: usize = 259;

    /// 一次最多装 64 KiB 的变更记录；装不下由系统给出溢出信号。
    const BUFFER_BYTES: usize = 64 * 1024;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *const c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: *mut c_void,
        ) -> *mut c_void;
        fn CreateEventW(
            security_attributes: *const c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn ResetEvent(event: *mut c_void) -> i32;
        fn WaitForSingleObject(object: *mut c_void, milliseconds: u32) -> u32;
        fn GetOverlappedResult(
            file: *mut c_void,
            overlapped: *mut Overlapped,
            bytes_transferred: *mut u32,
            wait: i32,
        ) -> i32;
        fn ReadDirectoryChangesW(
            directory: *mut c_void,
            buffer: *mut c_void,
            buffer_length: u32,
            watch_subtree: i32,
            notify_filter: u32,
            bytes_returned: *mut u32,
            overlapped: *mut Overlapped,
            completion_routine: *mut c_void,
        ) -> i32;
        fn CancelIoEx(file: *mut c_void, overlapped: *mut Overlapped) -> i32;
        fn CloseHandle(object: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    fn invalid_handle() -> *mut c_void {
        usize::MAX as *mut c_void
    }

    /// `ReadDirectoryChangesW` 目录监听源。
    pub struct WinDirectoryWatcher {
        handle: *mut c_void,
        event: *mut c_void,
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
        rx: Receiver<DirPoll>,
        closed: AtomicBool,
    }

    // 句柄只在本类型手里用：线程里另存了一份地址，`Drop` 先置停止标记并取消读再关。
    unsafe impl Send for WinDirectoryWatcher {}

    impl WinDirectoryWatcher {
        fn close(&self, poll: DirPoll) -> DirPoll {
            self.closed.store(true, Ordering::SeqCst);
            poll
        }
    }

    impl DirEventSource for WinDirectoryWatcher {
        fn poll(&self, wait: Duration) -> DirPoll {
            if self.closed.load(Ordering::SeqCst) {
                return DirPoll::Closed;
            }
            match self.rx.recv_timeout(wait) {
                Ok(DirPoll::Closed) => self.close(DirPoll::Closed),
                Ok(poll) => poll,
                Err(RecvTimeoutError::Timeout) => DirPoll::Idle,
                Err(RecvTimeoutError::Disconnected) => self.close(DirPoll::Closed),
            }
        }
    }

    impl Drop for WinDirectoryWatcher {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if !self.handle.is_null() {
                // 重叠读挂起时只有 CancelIoEx 能让 `ReadDirectoryChangesW` 以
                // ERROR_OPERATION_ABORTED 收尾；不取消 join 会永远等下去。
                unsafe { CancelIoEx(self.handle, ptr::null_mut()) };
            }
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
            if !self.event.is_null() {
                unsafe { CloseHandle(self.event) };
                self.event = ptr::null_mut();
            }
            if !self.handle.is_null() {
                unsafe { CloseHandle(self.handle) };
                self.handle = ptr::null_mut();
            }
        }
    }

    /// 监听一个已经存在的目录。打开失败返回 `Err`，不降级成轮询。
    pub fn watch_directory(path: &Path) -> Result<Box<dyn DirEventSource>, WatchError> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            )
        };
        if handle == invalid_handle() || handle.is_null() {
            return Err(WatchError(format!(
                "打不开目录：{}",
                path.display()
            )));
        }
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            unsafe { CloseHandle(handle) };
            return Err(WatchError("建不了重叠读事件".to_string()));
        }

        let (tx, rx) = channel::<DirPoll>();
        let (ready_tx, ready_rx) = channel::<()>();
        let root = path.to_path_buf();
        let handle_addr = handle as usize;
        let event_addr = event as usize;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_in_thread = Arc::clone(&stop);
        let join = std::thread::spawn(move || {
            let dir_handle = handle_addr as *mut c_void;
            let event = event_addr as *mut c_void;
            let mut buffer = vec![0u8; BUFFER_BYTES];
            let mut ready = Some(ready_tx);
            loop {
                if stop_in_thread.load(Ordering::SeqCst) {
                    return;
                }
                unsafe { ResetEvent(event) };
                let mut overlapped = Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: event,
                };
                let mut returned = 0u32;
                let ok = unsafe {
                    ReadDirectoryChangesW(
                        dir_handle,
                        buffer.as_mut_ptr() as *mut c_void,
                        buffer.len() as u32,
                        1,
                        NOTIFY_FILTER,
                        &mut returned,
                        &mut overlapped,
                        ptr::null_mut(),
                    )
                };
                // 首次读已经投递（或立刻失败），这时才放调用方继续。
                if let Some(ready) = ready.take() {
                    let _ = ready.send(());
                }

                // 重叠读投递成功时系统返回 TRUE 且把 `Internal` 置为 STATUS_PENDING——
                // 实测在 Windows 上就是这个形状，不能把 TRUE 当成「已经读到数据」。
                let pending = ok != 0 && overlapped.internal == STATUS_PENDING;
                if ok == 0 {
                    let err = unsafe { GetLastError() };
                    if err != ERROR_IO_PENDING {
                        if stop_in_thread.load(Ordering::SeqCst) {
                            return;
                        }
                        if err == ERROR_NOTIFY_ENUM_DIR {
                            if tx.send(DirPoll::Overflow).is_err() {
                                return;
                            }
                            continue;
                        }
                        let _ = tx.send(DirPoll::Closed);
                        return;
                    }
                }

                let got: u32;
                if ok != 0 && !pending {
                    got = returned;
                } else {
                    unsafe { WaitForSingleObject(event, INFINITE) };
                    let mut result_bytes = 0u32;
                    let done = unsafe {
                        GetOverlappedResult(dir_handle, &mut overlapped, &mut result_bytes, 0)
                    };
                    if done == 0 {
                        let err = unsafe { GetLastError() };
                        if stop_in_thread.load(Ordering::SeqCst) {
                            return;
                        }
                        if err == ERROR_NOTIFY_ENUM_DIR {
                            if tx.send(DirPoll::Overflow).is_err() {
                                return;
                            }
                            continue;
                        }
                        // 目录消失、句柄失效或权限没了：监听不再有效，如实报关闭。
                        let _ = tx.send(DirPoll::Closed);
                        return;
                    }
                    got = result_bytes;
                }

                if got == 0 {
                    if tx.send(DirPoll::Overflow).is_err() {
                        return;
                    }
                    continue;
                }
                for poll in super::parse_notify_buffer(&buffer[..got as usize], &root) {
                    if tx.send(poll).is_err() {
                        return;
                    }
                }
            }
        });

        // 等首次读投递完成；建监听失败时线程会立刻退出，这里也如实报错。
        if ready_rx.recv_timeout(Duration::from_secs(5)).is_err() {
            stop.store(true, Ordering::SeqCst);
            unsafe { CancelIoEx(handle, ptr::null_mut()) };
            let _ = join.join();
            unsafe {
                CloseHandle(event);
                CloseHandle(handle);
            }
            return Err(WatchError("目录监听没有启动".to_string()));
        }

        Ok(Box::new(WinDirectoryWatcher {
            handle,
            event,
            stop,
            join: Some(join),
            rx,
            closed: AtomicBool::new(false),
        }))
    }
}

#[cfg(windows)]
pub use windows_impl::{watch_directory, WinDirectoryWatcher};

/// 非 Windows 构建（例如为另一端做静态检查）没有这套接口，如实报错。
#[cfg(not(windows))]
pub fn watch_directory(
    path: &std::path::Path,
) -> Result<Box<dyn mooring_core::DirEventSource>, mooring_core::WatchError> {
    let _ = path;
    Err(mooring_core::WatchError(
        "ReadDirectoryChangesW 只在 Windows 上可用".to_string(),
    ))
}
