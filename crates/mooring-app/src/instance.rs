//! 一个进程只许有一个。
//!
//! 两个实例会各自跑一套引擎，并且**互相覆盖同一份意图表**——用户在 A 窗口点了「解缆」，
//! B 窗口下一次落盘就把它抹掉。这不是理论风险：托盘应用双击两次就能复现。
//!
//! 用系统锁而不是 PID 文件：进程被杀时锁由内核释放，不会留下要人工清理的残骸。

#[cfg(unix)]
mod platform {
    use std::fs::File;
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
        // 文件内容没有意义，只借它的 inode 挂锁。
        let file = File::create(path).ok()?;
        let locked = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0;
        if locked {
            Some(Guard { _file: file })
        } else {
            None
        }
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
        fn CloseHandle(handle: HANDLE) -> i32;
    }

    const ERROR_ALREADY_EXISTS: u32 = 183;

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
        let name: Vec<u16> = OsStr::new("Local\\MooringInstance")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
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

pub use platform::{acquire, Guard};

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
}
