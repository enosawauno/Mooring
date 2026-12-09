//! 后台子进程的控制台开关。
//!
//! 应用是 GUI 子系统，但 `powershell.exe`、`reg.exe` 这类控制台程序被 spawn 时仍会
//! 新建一个控制台窗口；每次探测都闪一下，用户会以为程序在反复弹窗。`CREATE_NO_WINDOW`
//! 只影响这个子进程，不改变它继承的环境与标准管道。

use std::process::Command;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 让这个子进程不建控制台窗口。非 Windows 上为空操作。
pub fn quiet(_command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        _command.creation_flags(CREATE_NO_WINDOW);
    }
}
