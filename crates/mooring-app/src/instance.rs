//! 一个进程只许有一个。
//!
//! 两个实例会各自跑一套引擎，并且**互相覆盖同一份意图表**——用户在 A 窗口点了「解缆」，
//! B 窗口下一次落盘就把它抹掉。这不是理论风险：托盘应用双击两次就能复现。
//!
//! 用系统锁而不是 PID 文件：进程被杀时锁由内核释放，不会留下要人工清理的残骸。

#[cfg(unix)]
mod platform {
    use std::fs::File;
    use std::io::Write;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }

    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;

    /// 持有它就代表「我是唯一实例」。释放靠进程退出。
    pub struct Guard {
        _file: File,
    }

    pub fn acquire(path: &Path) -> Option<Guard> {
        /* 不截断地打开：File::create 会先把文件清空，而被拒绝的那个实例同样会走到这一步——
           于是一个没抢到锁的进程能把正在跑的那位的 pid 抹掉，诊断线索当场消失。
           文件内容是「谁占着」，只有拿到锁的人才有资格改写它。 */
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .ok()?;
        let locked = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0;
        if !locked {
            return None;
        }
        // 写不进去不影响互斥（互斥靠 flock），只影响报错时能不能说出是谁在跑。
        let _ = file.set_len(0);
        let _ = file.write_all(std::process::id().to_string().as_bytes());
        let _ = file.flush();
        Some(Guard { _file: file })
    }

    /// 锁文件里记的进程号。拿不到锁的一方靠它告诉用户「谁在跑」。
    pub fn owner(path: &Path) -> Option<u32> {
        std::fs::read_to_string(path).ok()?.trim().parse().ok()
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use std::os::windows::raw::HANDLE;

    extern "system" {
        fn CreateMutexW(attributes: *mut core::ffi::c_void, owner: i32, name: *const u16) -> HANDLE;
        fn GetLastError() -> u32;
        fn SetLastError(code: u32);
        fn CloseHandle(handle: HANDLE) -> i32;
    }

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const MUTEX_NAME: &str = "Local\\MooringInstance";
    const LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(1000);
    const LOCK_STEP: std::time::Duration = std::time::Duration::from_millis(50);

    pub struct Guard {
        handle: HANDLE,
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // 必须显式关：句柄不像文件描述符那样随对象析构自动释放，不关就等于进程
            // 活多久锁就占多久——退出后重开会被自己上一次的锁挡在门外。
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }

    pub fn acquire(_path: &Path) -> Option<Guard> {
        acquire_wait(MUTEX_NAME, LOCK_WAIT)
    }

    /// Windows 用命名互斥体，没有可读的归属方：只回答「不知道」。
    pub fn owner(_path: &Path) -> Option<u32> {
        None
    }

    /// 旧实例退出时，内核释放锁与它真正结束之间有一小段窗口。
    /// 正在重启时立刻判「已存在」会把一次正常重启误报成「已经在运行」。
    pub fn acquire_wait(name: &str, timeout: std::time::Duration) -> Option<Guard> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(guard) = acquire_named(name) {
                return Some(guard);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(LOCK_STEP);
        }
    }

    pub fn acquire_named(name: &str) -> Option<Guard> {
        let name: Vec<u16> = OsStr::new(name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // 只把「这一次 CreateMutexW 报的名字已存在」当成另一实例。
        // 上一次 Win32 调用留下的错误码不能混进来。
        unsafe { SetLastError(0) };
        let handle = unsafe { CreateMutexW(ptr::null_mut(), 0, name.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        // 名字已存在说明另一个实例正拿着它。**这一次打开的句柄要关掉再走**：
        // 不关的话，每拒绝一次就多一个活着的句柄，名字永远摘不掉，退出之后重开
        // 会被自己上一次的拒绝挡在门外。
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        Some(Guard { handle })
    }
}

pub use platform::{acquire, owner, Guard};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_instance_is_refused() {
        let dir = std::env::temp_dir().join(format!("mooring-instance-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        let path = dir.join("instance.lock");

        let first = acquire(&path);
        assert!(first.is_some(), "第一个实例应当拿到锁");
        assert!(acquire(&path).is_none(), "第二个实例应当被拒绝");
        drop(first);

        // 反复拿放：锁必须随 Guard 释放。Windows 上句柄不显式关就不会释放，
        // 这条在那边表现为「退出之后重开，被自己上一次的锁挡在门外」。
        for round in 1..=2 {
            let again = acquire(&path);
            assert!(again.is_some(), "第 {round} 轮：上一个释放后应当能再拿到");
            assert!(acquire(&path).is_none(), "第 {round} 轮：仍然只许一个");
            drop(again);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_lock_released_during_startup_is_picked_up() {
        let name = format!("Local\\MooringInstanceTestRetry-{}", std::process::id());
        let (ready, acquired) = std::sync::mpsc::channel();
        let held = name.clone();
        let holder = std::thread::spawn(move || {
            let guard = platform::acquire_named(&held).expect("持有者应拿到锁");
            ready.send(()).expect("通知不到主线程");
            std::thread::sleep(std::time::Duration::from_millis(250));
            drop(guard);
        });

        acquired.recv().expect("持有者没拿到锁");
        let second = platform::acquire_wait(&name, std::time::Duration::from_millis(1200));
        assert!(second.is_some(), "旧实例释放锁后，重启应当能接上");
        holder.join().expect("持有者线程没结束");
    }
}

/// 锁文件里要写下持有者，否则「已经在运行」这句话说不清是谁在跑，
/// 用户只能自己去翻进程列表。
/// 只有 unix 端把 pid 写进锁文件：Windows 用命名互斥体，没有可读的归属方。
#[cfg(unix)]
#[test]
fn the_lock_file_names_its_owner() {
    let dir = std::env::temp_dir().join(format!("mooring-owner-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    let path = dir.join("instance.lock");

    let guard = acquire(&path).expect("第一个实例应当拿到锁");
    assert_eq!(
        owner(&path),
        Some(std::process::id()),
        "锁定后文件里应当是本进程的 pid"
    );

    // 第二个实例拿不到锁，也就不会覆盖这一个数字：它读到的是「谁在跑」。
    assert!(acquire(&path).is_none(), "锁还在手上时第二个必须被拒");
    assert_eq!(owner(&path), Some(std::process::id()));

    drop(guard);
    assert!(acquire(&path).is_some(), "释放之后应当能再拿到");
}
