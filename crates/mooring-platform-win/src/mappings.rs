//! 映射表：读 Windows 已建立的 SMB 映射。
//!
//! 走 `Get-SmbMapping` 的结构化输出，**不解析 `net use` 的文本**：后者是本地化的，
//! 中文系统上表头是「状态 / 本地 / 远程」，长路径还会折行；同一份解析代码换台机器就失效。
//! `Get-SmbMapping` 返回的是对象字段，语言无关。
//!
//! 这里只回答「这台机器上有哪些映射」。`Status` 字段一并读出来但不参与这里的判定——实测
//! 在断连时它确实会变成 `Unavailable`，但无法证明它是**自己**发现的，很可能是在别的操作
//! 超时之后才被标脏。要判「还通不通」去问连接表（`connect::is_connected`），那个回答是
//! 当下的，不依赖这个会滞后的字段。
//!
//! PowerShell 默认按控制台代码页写管道，中文共享名会乱码，所以脚本第一句把输出改成 UTF-8。

use std::path::PathBuf;
use std::process::Command;

use mooring_core::MountEntry;

/// 绝对路径：PATH 里出现同名程序就会换掉判据。
const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";

/// 取映射表的脚本。
///
/// 一行一条，字段用 `|` 分隔：本地路径、远程路径、状态。`|` 不会出现在盘符与 UNC 路径里，
/// 比空格安全——共享名可以含空格，按空格切会把 `macOS External` 切碎。
const SCRIPT: &str = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; \
     $ProgressPreference='SilentlyContinue'; \
     (Get-SmbMapping).ForEach({ $_.LocalPath + '|' + $_.RemotePath + '|' + $_.Status })";

/// 读映射表。读不到返回 `None`。
///
/// `None` 与「空表」必须分开：读不到时返回空表，调用方会以为「全都掉了」并发起一轮重挂。
pub fn read() -> Option<Vec<MountEntry>> {
    let mut command = Command::new(POWERSHELL);
    command.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]);
    crate::process::quiet(&mut command);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(parse(&String::from_utf8_lossy(&output.stdout)))
}

/// 把脚本输出解析成挂载条目。
///
/// 字段不足的行直接跳过：那可能是 PowerShell 的杂项输出，不是映射。宁可少一条，
/// 也不要造一条路径为空的假条目——空路径会让「这个挂载还在吗」永远判假。
pub fn parse(text: &str) -> Vec<MountEntry> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_end_matches(['\r', '\n']);
            let mut fields = line.split('|');
            let local = fields.next()?.trim();
            let remote = fields.next()?.trim();
            let _status = fields.next()?.trim();
            if local.is_empty() || remote.is_empty() {
                return None;
            }
            Some(MountEntry {
                mountpoint: PathBuf::from(local),
                source: remote.to_string(),
                // `Get-SmbMapping` 只列 SMB 映射，类型没有别的可能。
                fs_type: "smb".to_string(),
                // 这端还没读容量：`GetDiskFreeSpaceEx` 在死映射上会不会阻塞没测过，
                // 不能拿猜的往上填。如实报「没有」，界面就不画环。
                capacity: None,
            })
        })
        .collect()
}
