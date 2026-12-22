//! 同步服务的纯函数：状态文案、界面视图构造、配置草稿到任务的转换与时区秒数。
//! 从 service.rs 拆出以压回单文件规模；都是无 I/O 的映射，调用方不变。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use mooring_cli::{SyncBackend, SyncConfig, SyncMode, SyncRules, SyncTask, SyncTrigger, TreeEntry};

use super::super::conflict::{self, ConflictChoice, ConflictPolicy};
use super::super::persist::SyncProgress;
use super::super::record::now_ms;
use super::super::runner::RunStatus;
use super::super::sftp_keys;
use super::super::webdav_cert;

use crate::dto::{
    SyncDirEntryView, SyncFailureView, SyncHistoryRow, SyncProgressView,
    SyncTaskDraft, SyncTaskView, SyncTreeView,
};

pub(crate) fn run_status_text(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Success => "success",
        RunStatus::Previewed => "previewed",
        RunStatus::AuthRejected => "snagged",
        RunStatus::Failed => "failed",
        RunStatus::SkippedUnreachable => "skipped",
    }
}

pub(crate) fn task_view(task: &SyncTask, state_dir: &Path, progress: Option<&SyncProgress>) -> SyncTaskView {
    let host_keys_ready = task.backend != SyncBackend::Sftp
        || sftp_keys::stored_host_keys(state_dir, task).is_some();
    let webdav_cert_ready = task.backend != SyncBackend::Webdav
        || !webdav_cert::trusted_fingerprints(state_dir).is_empty();
    let progress = progress.map(|item| SyncProgressView {
        state: item.state.clone(),
        message: item.message.clone(),
        at_ms: item.at_ms,
        bytes: item.bytes,
        total_bytes: item.total_bytes,
        speed: item.speed,
        speed_samples: item.speed_samples.clone(),
        elapsed_ms: item.elapsed_ms,
        transfers: item.transfers,
        total_transfers: item.total_transfers,
        errors: item.errors,
        eta_secs: item.eta_secs,
        failures: item
            .failures
            .iter()
            .map(|failure| SyncFailureView {
                path: failure.path.clone(),
                reason: failure.reason.clone(),
                at_ms: failure.at_ms,
            })
            .collect(),
    });
    let realtime_unavailable = progress.as_ref().and_then(|item| {
        if item.state == "realtime_unavailable" {
            Some(item.message.clone())
        } else {
            None
        }
    });
    SyncTaskView {
        id: task.id.clone(),
        name: task.name.clone(),
        source: task.source.display().to_string(),
        backend: task.backend.as_str().to_string(),
        host: task.host.clone(),
        port: task.port,
        path: task.path.clone(),
        credential_host: task.credential_host.clone(),
        trigger: task.trigger.as_str().to_string(),
        interval: task.interval,
        tree: task
            .tree
            .iter()
            .map(|entry| SyncTreeView {
                path: entry.path.clone(),
                included: entry.included,
                dir: entry.dir,
            })
            .collect(),
        include: task.rules.include.clone(),
        exclude: task.rules.exclude.clone(),
        transfers: task.transfers,
        mode: task.mode.as_str().to_string(),
        host_keys_ready,
        webdav_cert_ready,
        progress,
        realtime_unavailable,
    }
}

pub(crate) fn backend_from_str(value: &str) -> Result<SyncBackend, String> {
    match value.trim() {
        "smb" => Ok(SyncBackend::Smb),
        "webdav" => Ok(SyncBackend::Webdav),
        "sftp" => Ok(SyncBackend::Sftp),
        other => Err(format!("不支持的协议 `{other}`")),
    }
}

/// 首次预览只有目标存在同名文件且尚未保存策略时才需要询问；目标只有独有文件或已被规则排除时不问。
pub(crate) fn preview_choice_required(
    diff: &conflict::PreviewDiff,
    stored: Option<ConflictPolicy>,
    has_real_history: bool,
) -> bool {
    diff.same_name > 0 && stored.is_none() && !has_real_history
}

/// 把持久化策略翻成执行方式；预演不叠加覆盖行为，统计另由两侧对比给出。
pub(crate) fn conflict_choice_for(policy: ConflictPolicy, dry_run: bool) -> ConflictChoice {
    if dry_run {
        return ConflictChoice::Compare;
    }
    match policy {
        ConflictPolicy::Compare => ConflictChoice::Compare,
        ConflictPolicy::Ignore => ConflictChoice::IgnoreExisting,
        ConflictPolicy::Cutoff { cutoff_ms } => ConflictChoice::Cutoff { cutoff_ms },
    }
}

/// 把持久化策略翻成界面要回显的字段：`ignore` 等不给截止时间，`cutoff` 同时带毫秒时间。
pub(crate) fn stored_policy_fields(stored: Option<ConflictPolicy>) -> (Option<String>, Option<u64>) {
    (
        stored.map(|item| item.mode_name().to_string()),
        stored.and_then(|item| item.cutoff_ms()),
    )
}

pub(crate) fn trigger_from_str(value: &str) -> Result<SyncTrigger, String> {
    match value.trim() {
        "" | "manual" => Ok(SyncTrigger::Manual),
        "interval" => Ok(SyncTrigger::Interval),
        "realtime" => Ok(SyncTrigger::Realtime),
        other => Err(format!("不支持的触发方式 `{other}`")),
    }
}

pub(crate) fn task_from_draft(draft: &SyncTaskDraft) -> Result<SyncTask, String> {
    let backend = backend_from_str(&draft.backend)?;
    let trigger = trigger_from_str(&draft.trigger)?;
    let host = draft.host.trim().to_string();
    if host.is_empty() {
        return Err("主机不能为空".to_string());
    }
    let id = if draft.id.trim().is_empty() {
        format!("sync-{:x}", now_ms())
    } else {
        draft.id.trim().to_string()
    };
    let port = match draft.port.unwrap_or(0) {
        0 => backend.default_port(),
        value => value,
    };
    let credential_host = if draft.credential_host.trim().is_empty() {
        host.clone()
    } else {
        draft.credential_host.trim().to_string()
    };
    let interval = if trigger == SyncTrigger::Interval {
        Some(draft.interval.unwrap_or(0))
    } else {
        None
    };
    let tree: Vec<TreeEntry> = draft
        .tree
        .iter()
        .filter(|entry| !entry.path.trim().is_empty())
        .map(|entry| TreeEntry {
            path: entry.path.trim().to_string(),
            included: entry.included,
            dir: entry.dir.unwrap_or(true),
        })
        .collect();
    Ok(SyncTask {
        id,
        name: draft.name.trim().to_string(),
        source: PathBuf::from(draft.source.trim()),
        backend,
        host,
        port,
        path: draft.path.trim().to_string(),
        credential_host,
        trigger,
        interval,
        tree,
        rules: SyncRules {
            include: draft
                .include
                .iter()
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect(),
            exclude: draft
                .exclude
                .iter()
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect(),
        },
        transfers: draft.transfers.unwrap_or(4),
        mode: SyncMode::Copy,
    })
}

pub(crate) fn utc_seconds_of_day() -> u32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    (secs % 86_400) as u32
}

/// 本机时区当日秒数：1:00–8:00 不限速的窗口按本机时间算，不是 UTC。
pub(crate) fn local_seconds_of_day() -> u32 {
    #[cfg(unix)]
    {
        if let Ok(output) = Command::new("date").arg("+%H %M %S").output() {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                let parts: Vec<u32> = text
                    .split_whitespace()
                    .filter_map(|part| part.parse().ok())
                    .collect();
                if parts.len() == 3 {
                    return parts[0] * 3600 + parts[1] * 60 + parts[2];
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("powershell");
        command.args([
            "-NoProfile",
            "-Command",
            "$d=Get-Date; \"$($d.Hour) $($d.Minute) $($d.Second)\"",
        ]);
        mooring_platform_win::process::quiet(&mut command);
        if let Ok(output) = command.output() {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                let parts: Vec<u32> = text
                    .split_whitespace()
                    .filter_map(|part| part.parse().ok())
                    .collect();
                if parts.len() == 3 {
                    return parts[0] * 3600 + parts[1] * 60 + parts[2];
                }
            }
        }
    }
    utc_seconds_of_day()
}
