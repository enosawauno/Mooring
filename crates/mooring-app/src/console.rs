//! 子进程的控制台窗口。
//!
//! 界面进程是 GUI 子系统，但 `curl`、`cmd /c ver`、`reg`、`powershell` 都是控制台程序。
//! Windows 给它们分配控制台时，会在屏幕上开一个黑框——用户看到的是「点提交反馈，
//! 蹦出一个 CMD 窗口」，实际那是 curl 在跑。加上 `CREATE_NO_WINDOW` 之后子进程照常
//! 执行、照常拿到 stdout/stderr，只是不再有可见窗口。
//!
//! 不能用 `STARTF_USESHOWWINDOW + SW_HIDE` 代替：那只隐藏窗口，控制台仍然会被分配，
//! 短暂的闪烁还在。

use std::process::Command;

/// `CREATE_NO_WINDOW`：为控制台程序创建进程时不要开控制台。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 给一个命令加上「不要开控制台窗口」。
///
/// 返回同一个命令的可变借用，方便链式调用；非 Windows 上是空操作。
pub fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

// 子进程输出通道必须被测试文件锁住：压窗口不能连带压掉 stdout。
#[cfg(test)]
#[path = "console_tests.rs"]
mod tests;
