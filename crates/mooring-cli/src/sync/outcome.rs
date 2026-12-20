//! 退出码表与认证失败模式表（rclone 1.76.x 实测）。
//!
//! 仅 `RetryError`（5）可重试；认证失败不看退出码，靠 JSON 错误事件的 level + msg 片段命中。

use crate::config::SyncBackend;
use crate::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncExit {
    Success,
    UncategorizedError,
    UsageError,
    DirNotFound,
    FileNotFound,
    RetryError,
    NoRetryError,
    FatalError,
    TransferExceeded,
    NoFilesTransferred,
    DurationExceeded,
    Unknown(i32),
}

impl SyncExit {
    pub fn from_code(code: i32) -> Self {
        match code {
            0 => SyncExit::Success,
            1 => SyncExit::UncategorizedError,
            2 => SyncExit::UsageError,
            3 => SyncExit::DirNotFound,
            4 => SyncExit::FileNotFound,
            5 => SyncExit::RetryError,
            6 => SyncExit::NoRetryError,
            7 => SyncExit::FatalError,
            8 => SyncExit::TransferExceeded,
            9 => SyncExit::NoFilesTransferred,
            10 => SyncExit::DurationExceeded,
            other => SyncExit::Unknown(other),
        }
    }

    pub fn code(self) -> i32 {
        match self {
            SyncExit::Success => 0,
            SyncExit::UncategorizedError => 1,
            SyncExit::UsageError => 2,
            SyncExit::DirNotFound => 3,
            SyncExit::FileNotFound => 4,
            SyncExit::RetryError => 5,
            SyncExit::NoRetryError => 6,
            SyncExit::FatalError => 7,
            SyncExit::TransferExceeded => 8,
            SyncExit::NoFilesTransferred => 9,
            SyncExit::DurationExceeded => 10,
            SyncExit::Unknown(code) => code,
        }
    }

    pub fn is_retryable(self) -> bool {
        matches!(self, SyncExit::RetryError)
    }

    pub fn name(self) -> &'static str {
        match self {
            SyncExit::Success => "Success",
            SyncExit::UncategorizedError => "UncategorizedError",
            SyncExit::UsageError => "UsageError",
            SyncExit::DirNotFound => "DirNotFound",
            SyncExit::FileNotFound => "FileNotFound",
            SyncExit::RetryError => "RetryError",
            SyncExit::NoRetryError => "NoRetryError",
            SyncExit::FatalError => "FatalError",
            SyncExit::TransferExceeded => "TransferExceeded",
            SyncExit::NoFilesTransferred => "NoFilesTransferred",
            SyncExit::DurationExceeded => "DurationExceeded",
            SyncExit::Unknown(_) => "Unknown",
        }
    }
}

/// 每后端的实测认证失败片段：`(后端, JSON level, msg 片段)`。
const AUTH_PATTERNS: &[(SyncBackend, &str, &str)] = &[
    (
        SyncBackend::Smb,
        "critical",
        "couldn't connect SMB: response error: The attempted logon is invalid. This is either due to a bad username or authentication information.",
    ),
    (
        SyncBackend::Sftp,
        "critical",
        "couldn't connect SSH: ssh: handshake failed: ssh: unable to authenticate, attempted methods [none password], no supported methods remain",
    ),
    (
        SyncBackend::Webdav,
        "error",
        "error listing: couldn't list files: Not Authorized: 401 Unauthorized",
    ),
];

/// 认证失败必须同时命中后端对应的 level 与 msg 片段：SMB/SFTP 是 critical，WebDAV 是 error。
pub fn is_auth_failure(backend: SyncBackend, level: &str, msg: &str) -> bool {
    AUTH_PATTERNS.iter().any(|(pattern_backend, pattern_level, fragment)| {
        *pattern_backend == backend
            && level.eq_ignore_ascii_case(pattern_level)
            && msg.contains(fragment)
    })
}

/// 从一行 `--use-json-log` 输出里识别认证失败事件；非 JSON 或字段缺失一律不算。
pub fn is_auth_failure_line(backend: SyncBackend, line: &str) -> bool {
    let Ok(value) = json::parse(line) else {
        return false;
    };
    let (Some(level), Some(msg)) = (
        value.get("level").and_then(|item| item.as_str()),
        value.get("msg").and_then(|item| item.as_str()),
    ) else {
        return false;
    };
    is_auth_failure(backend, level, msg)
}
