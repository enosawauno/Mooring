//! 弹系统保存对话框，把一段文本写到用户挑的位置。
//!
//! 与 `feedback/picker.rs` 同一套做法：macOS 走 osascript，Windows 走 PowerShell。
//! 前端拿不到真实路径，也不该由网页决定写到哪里——恢复码是要给人抄走的，
//! 保存位置必须是用户自己看着选的。
//!
//! 内容由 Rust 写，路径由系统对话框给：中间不经过前端，也就不存在
//! 「界面拼了个路径，进程往别处写」这种口子。

use std::process::Command;

/// 弹保存对话框并写入。返回实际写入的路径；用户取消时返回 `None`。
pub fn save_text(suggested: &str, body: &str) -> Result<Option<String>, String> {
    let Some(path) = ask_path(suggested)? else {
        return Ok(None);
    };
    std::fs::write(&path, body).map_err(|err| format!("写不了 {path}：{err}"))?;
    Ok(Some(path))
}

/// 只负责问路径。取消与失败都返回 `None`：用户点了取消是最常见的情形，
/// 而把「对话框没弹出来」报成错误，会让人以为保存成功或失败得很奇怪。
fn ask_path(suggested: &str) -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        // 文件名里可能有中文与空格，交给 AppleScript 的字符串字面量，不拼 shell。
        let script = format!(
            "try\nset f to choose file name with prompt \"保存恢复码\" default name \"{}\"\nreturn POSIX path of f\non error number -128\nreturn \"\"\nend try",
            escape_applescript(suggested)
        );
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .map_err(|err| format!("叫不出保存对话框：{err}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        Ok(parse_path(&String::from_utf8_lossy(&out.stdout)))
    }
    #[cfg(windows)]
    {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms\n$d = New-Object System.Windows.Forms.SaveFileDialog\n$d.Title = '保存恢复码'\n$d.FileName = '{}'\n$d.Filter = '文本文件|*.txt|所有文件|*.*'\nif ($d.ShowDialog() -eq 'OK') {{ $d.FileName }}",
            escape_powershell(suggested)
        );
        let mut powershell = Command::new("powershell");
        // 保存对话框是给用户看的，powershell 的控制台不该同时闪一下。
        crate::console::quiet(&mut powershell);
        let out = powershell
            .args(["-NoProfile", "-STA", "-Command", &script])
            .output()
            .map_err(|err| format!("叫不出保存对话框：{err}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        Ok(parse_path(&String::from_utf8_lossy(&out.stdout)))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = suggested;
        Ok(None)
    }
}

/// AppleScript 字符串里只有 `\` 与 `"` 需要转义；引号不转义会让整条脚本语法错。
///
/// 只有访达那条问路分支用得到它；Windows 走 PowerShell，留着会变成死代码。
#[cfg(target_os = "macos")]
fn escape_applescript(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// PowerShell 单引号字符串里，单引号要写成两个。
#[cfg(windows)]
fn escape_powershell(text: &str) -> String {
    text.replace('\'', "''")
}

/// 对话框的输出只有一行路径；空行或不存在的路径都当取消。
fn parse_path(text: &str) -> Option<String> {
    let path = text.trim();
    if path.is_empty() {
        return None;
    }
    Some(path.to_string())
}

#[cfg(test)]
mod tests {
    use super::parse_path;
    #[cfg(target_os = "macos")]
    use super::escape_applescript;

    #[test]
    fn a_cancelled_dialog_yields_no_path() {
        assert_eq!(parse_path(""), None);
        assert_eq!(parse_path("  \n"), None);
    }

    #[test]
    fn a_chosen_path_keeps_its_spaces() {
        assert_eq!(
            parse_path("/Users/me/Desktop/Mooring 恢复码.txt\n").as_deref(),
            Some("/Users/me/Desktop/Mooring 恢复码.txt")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_quote_in_the_suggested_name_does_not_break_the_script() {
        assert_eq!(escape_applescript("a\"b"), "a\\\"b");
        assert_eq!(escape_applescript("a\\b"), "a\\\\b");
    }
}
