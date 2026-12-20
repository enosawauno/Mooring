//! 选电脑端同步目录：调系统自己的文件夹选择器，返回真实路径。
//!
//! 与 `feedback/picker.rs`、`save_file.rs` 同一套做法：macOS 走 osascript 的
//! `choose folder`，Windows 走 PowerShell 的 FolderBrowserDialog。前端只拿到
//! 最终路径字符串，目录扫描仍由 Rust 在命令里做。

use std::path::Path;
use std::process::Command;

/// 弹文件夹选择框。返回选中的目录；用户取消时返回 `None`。
pub fn pick_folder(initial: Option<&str>) -> Result<Option<String>, String> {
    let start = initial
        .map(str::trim)
        .filter(|path| !path.is_empty() && Path::new(path).is_dir());
    #[cfg(target_os = "macos")]
    {
        let choose = match start {
            Some(path) => format!(
                "set chosen to choose folder with prompt \"选择电脑端同步目录\" default location (POSIX file \"{}\")",
                escape_applescript(path)
            ),
            None => "set chosen to choose folder with prompt \"选择电脑端同步目录\"".to_string(),
        };
        let script = format!(
            "try\n{choose}\nreturn POSIX path of chosen\non error number -128\nreturn \"\"\nend try"
        );
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .map_err(|err| format!("叫不出文件夹选择框：{err}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        return Ok(parse_mac_path(&text));
    }
    #[cfg(windows)]
    {
        let initial_line = match start {
            Some(path) => format!("\n$d.SelectedPath = '{}'", escape_powershell(path)),
            None => String::new(),
        };
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms\n$d = New-Object System.Windows.Forms.FolderBrowserDialog\n$d.Description = '选择电脑端同步目录'{initial_line}\nif ($d.ShowDialog() -eq 'OK') {{ $d.SelectedPath }}"
        );
        let mut powershell = Command::new("powershell");
        // 文件夹选择框是给用户看的，powershell 自己的控制台不该跟着闪出来。
        crate::console::quiet(&mut powershell);
        let out = powershell
            .args(["-NoProfile", "-STA", "-Command", &script])
            .output()
            .map_err(|err| format!("叫不出文件夹选择框：{err}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        return Ok(parse_path(&text));
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = start;
        Ok(None)
    }
}

fn parse_path(text: &str) -> Option<String> {
    let path = text.trim();
    if path.is_empty() {
        None
    } else {
        Some(path.to_string())
    }
}

/// macOS 的 `POSIX path of` 会给目录末尾带 `/`；根目录单独保留。
#[cfg(any(target_os = "macos", test))]
fn parse_mac_path(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_slash = trimmed.trim_end_matches('/');
    if without_slash.is_empty() {
        Some("/".to_string())
    } else {
        Some(without_slash.to_string())
    }
}

/// AppleScript 字符串里只有 `\` 与 `"` 需要转义。
#[cfg(any(target_os = "macos", test))]
fn escape_applescript(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// PowerShell 单引号字符串里，单引号要写成两个。
#[cfg(any(windows, test))]
fn escape_powershell(text: &str) -> String {
    text.replace('\'', "''")
}

#[cfg(test)]
#[path = "folder_picker_tests.rs"]
mod tests;
