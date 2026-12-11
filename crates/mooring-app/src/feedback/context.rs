//! 反馈随包的诊断信息：程序、平台、目标状态、时间线尾部。
//!
//! 采集只发生在用户点开反馈页或提交时，不在探测热路径上：读一次时间线、
//! 起两个短命令取系统版本，代价可以忽略，但不能每秒都做。
//!
//! 脱敏在打包前完成：家目录、账户名、主机名、状态目录一律换成占位符。
//! SMB 服务器地址与共享名保留——它们是诊断必需的信息，掩掉就查不出是哪台 NAS。

use std::path::{Path, PathBuf};
use std::process::Command;

use super::package::now_iso;

/// 一次采集得到的上下文。字段都是纯文本，方便直接拼进诊断摘要。
pub struct Context {
    pub app_version: String,
    pub platform: String,
    pub arch: String,
    pub os_version: String,
    pub home: String,
    pub username: String,
    pub hostname: String,
    pub state_dir: String,
    pub targets_total: usize,
    pub targets_enabled: usize,
    pub targets_disabled: usize,
    pub interval_secs: u64,
    pub target_lines: Vec<String>,
    pub timeline_tail: String,
}

impl Context {
    /// 采集环境信息。目标相关的字段由调用方填：那部分只有宿主知道。
    pub fn capture(state_dir: &Path) -> Context {
        Context {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            platform: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            os_version: os_version(),
            home: home_dir(),
            username: first_env(&["USER", "USERNAME"]),
            hostname: hostname(),
            state_dir: state_dir.display().to_string(),
            targets_total: 0,
            targets_enabled: 0,
            targets_disabled: 0,
            interval_secs: 15,
            target_lines: Vec::new(),
            timeline_tail: read_timeline(state_dir),
        }
    }

    /// 把一处文本里的本机标识换成占位符。顺序从长到短，避免家目录先被换掉。
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for (needle, mark) in [
            (self.state_dir.as_str(), "<state>"),
            (self.home.as_str(), "<home>"),
            (self.hostname.as_str(), "<host>"),
            (self.username.as_str(), "<user>"),
        ] {
            if needle.trim().len() >= 3 {
                out = out.replace(needle, mark);
            }
        }
        out
    }

    /// 诊断摘要。勾了「附带诊断」才写进包，也才随上传发出。
    pub fn system_info(&self) -> String {
        let mut lines = vec![
            "Mooring 反馈诊断".to_string(),
            format!("生成时间: {}", now_iso()),
            format!("程序版本: {}", self.app_version),
            format!("系统: {} {}", self.platform, self.os_version),
            format!("架构: {}", self.arch),
            format!(
                "目标: {} 个（启用 {}，停用 {}），探测间隔 {} 秒",
                self.targets_total, self.targets_enabled, self.targets_disabled, self.interval_secs
            ),
        ];
        if self.target_lines.is_empty() {
            lines.push("还没有共享".to_string());
        } else {
            lines.extend(self.target_lines.iter().cloned());
        }
        let text = self.redact(&lines.join("\n"));
        // 接收端对元数据有上限；目标很多时截断，保留头部（版本与系统）与最早的几条。
        if text.chars().count() > 8_000 {
            text.chars().take(8_000).collect()
        } else {
            text
        }
    }

    /// 要随包带上的日志。这里只有时间线尾部：本程序不写单独的日志文件。
    pub fn logs(&self) -> Vec<(String, String)> {
        if self.timeline_tail.trim().is_empty() {
            Vec::new()
        } else {
            vec![("timeline.tail.log".to_string(), self.timeline_tail.clone())]
        }
    }

    /// 提交前的预览：元数据与日志尾部各一段。
    pub fn preview(&self, include_logs: bool) -> (String, String) {
        let metadata = if include_logs {
            self.system_info()
        } else {
            "未勾选「附带诊断日志」，不会读取或附带诊断信息。".to_string()
        };
        let logs = if include_logs {
            if self.timeline_tail.trim().is_empty() {
                "没有找到时间线记录。".to_string()
            } else {
                self.redact(&tail_lines(&self.timeline_tail, 40))
            }
        } else {
            "未勾选「附带诊断日志」，不会读取或附带日志。".to_string()
        };
        (metadata, logs)
    }
}

fn os_version() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("sw_vers").arg("-productVersion").output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !text.is_empty() {
                    return text;
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let mut ver = Command::new("cmd");
        crate::console::quiet(&mut ver);
        if let Ok(out) = ver.args(["/c", "ver"]).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !text.is_empty() {
                    return text;
                }
            }
        }
    }
    std::env::consts::OS.to_string()
}

fn home_dir() -> String {
    first_env(&["HOME", "USERPROFILE"])
}

fn hostname() -> String {
    let from_env = first_env(&["HOSTNAME", "COMPUTERNAME"]);
    if !from_env.is_empty() {
        return from_env;
    }
    let mut host = Command::new("hostname");
    crate::console::quiet(&mut host);
    host.output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_default()
}

fn first_env(names: &[&str]) -> String {
    for name in names {
        if let Ok(value) = std::env::var(name) {
            if !value.trim().is_empty() {
                return value;
            }
        }
    }
    String::new()
}

/// 读时间线尾部。整份文件通常很小，读坏了就当没有，绝不因此挡住提交。
fn read_timeline(state_dir: &Path) -> String {
    let path: PathBuf = state_dir.join("timeline.jsonl");
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let tail = tail_lines(&text, 200);
    // 再按字节封顶，避免一个异常大的文件把包撑爆。
    if tail.len() > 32 * 1024 {
        let start = tail.len() - 32 * 1024;
        let start = tail
            .char_indices()
            .map(|(i, _)| i)
            .find(|i| *i >= start)
            .unwrap_or(0);
        return format!("...（仅保留最后一段）...\n{}", &tail[start..]);
    }
    tail
}

fn tail_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(count);
    lines[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> Context {
        let dir = std::env::temp_dir();
        Context {
            app_version: "0.0.0".into(),
            platform: "macos".into(),
            arch: "aarch64".into(),
            os_version: "15.0".into(),
            home: "/Users/example".into(),
            username: "example".into(),
            hostname: "example-host".into(),
            state_dir: dir.display().to_string(),
            targets_total: 2,
            targets_enabled: 1,
            targets_disabled: 1,
            interval_secs: 15,
            target_lines: vec!["nas.lan media -> /Volumes/media · moored · 失败 0 · 探测 9".into()],
            timeline_tail: "{\"at\":1}\n{\"at\":2}".into(),
        }
    }

    #[test]
    fn redaction_replaces_identities_but_keeps_the_share_address() {
        let ctx = context();
        let text = ctx.redact("/Users/example/Library/example on example-host via nas.lan/media");
        assert!(text.contains("<home>"), "{text}");
        assert!(text.contains("<user>"), "{text}");
        assert!(text.contains("<host>"), "{text}");
        assert!(text.contains("nas.lan/media"), "共享地址不该被掩掉：{text}");
        assert!(!text.contains("/Users/example"), "{text}");
    }

    #[test]
    fn diagnostics_name_the_version_and_the_targets() {
        let info = context().system_info();
        assert!(info.contains("0.0.0"), "{info}");
        assert!(info.contains("启用 1"), "{info}");
        assert!(info.contains("nas.lan"), "{info}");
    }

    #[test]
    fn preview_honours_the_log_switch() {
        let ctx = context();
        let (meta_off, logs_off) = ctx.preview(false);
        assert!(meta_off.contains("未勾选"), "{meta_off}");
        assert!(logs_off.contains("未勾选"), "{logs_off}");
        let (meta_on, logs_on) = ctx.preview(true);
        assert!(meta_on.contains("Mooring 反馈诊断"), "{meta_on}");
        assert!(logs_on.contains("\"at\""), "{logs_on}");
    }

    #[test]
    fn tail_lines_keeps_only_the_last_ones() {
        assert_eq!(tail_lines("a\nb\nc", 2), "b\nc");
        assert_eq!(tail_lines("a", 5), "a");
        assert_eq!(tail_lines("", 5), "");
    }
}
