//! 选附件：调系统自己的文件选择器，返回真实路径。
//!
//! 不用前端的上传控件：网页里选中的文件拿不到路径，只能把整份字节塞进 IPC，
//! 大截图会把界面卡住。系统选择器给出路径，复制文件这一步交给 Rust。

use std::process::Command;

/// 返回用户选中的路径；取消时为空。
pub fn pick() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        let script = r#"set theFiles to choose file with prompt "选择反馈附件" with multiple selections allowed
set out to ""
repeat with f in theFiles
  set out to out & (POSIX path of f) & linefeed
end repeat
return out"#;
        match Command::new("osascript").args(["-e", script]).output() {
            Ok(out) if out.status.success() => parse_list(&String::from_utf8_lossy(&out.stdout)),
            _ => Vec::new(),
        }
    }
    #[cfg(windows)]
    {
        let script = r#"Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.OpenFileDialog
$d.Multiselect = $true
$d.Title = '选择反馈附件'
$d.Filter = '支持的附件|*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.txt;*.log;*.md;*.json;*.csv;*.zip;*.7z;*.rar;*.pdf|所有文件|*.*'
if ($d.ShowDialog() -eq 'OK') { $d.FileNames -join "`n" }"#;
        let mut powershell = Command::new("powershell");
        // 取附件是文件选择框，powershell 自己的控制台不该跟着出来。
        crate::console::quiet(&mut powershell);
        match powershell
            .args(["-NoProfile", "-STA", "-Command", script])
            .output()
        {
            Ok(out) if out.status.success() => parse_list(&String::from_utf8_lossy(&out.stdout)),
            _ => Vec::new(),
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Vec::new()
    }
}

fn parse_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::parse_list;

    #[test]
    fn a_cancelled_picker_yields_nothing() {
        assert!(parse_list("").is_empty());
        assert!(parse_list("   \n\n").is_empty());
    }

    #[test]
    fn one_path_per_line_is_kept_in_order() {
        let items = parse_list("/tmp/a.png\n/tmp/b.log\n");
        assert_eq!(items, vec!["/tmp/a.png", "/tmp/b.log"]);
    }
}
