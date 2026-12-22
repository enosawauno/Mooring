//! 宿主与同步服务之间的薄接线：构造服务、把界面命令转交给它。
//! 拆出来只为让 host.rs 不再长过规模白名单。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mooring_core::Platform;

use super::platform::platform_with;
use super::{Host, VaultRef};
use crate::dto::{
    SyncCredentialHintView, SyncDetailView, SyncDirEntryView, SyncHostKeyView,
    SyncRunReportView, SyncSaveResult, SyncSnapshotView, SyncTaskDraft,
};
use crate::sync::service::{CredentialLookup, SyncService};
use crate::sync::trigger::WatchFn;

/// 构造同步服务：凭据查表包住 Vault，目录监听走平台层；此时不读凭据、不启动引擎。
pub(super) fn build_service(
    config_path: &Path,
    state_dir: &Path,
    vault: &Arc<VaultRef>,
) -> Arc<SyncService> {
    let platform = Arc::new(platform_with(Arc::clone(vault)));
    let watcher_platform = Arc::clone(&platform);
    let watch: WatchFn = Arc::new(move |path| watcher_platform.watch_directory(path));
    let vault_for_sync = Arc::clone(vault);
    let creds: CredentialLookup = Arc::new(move |host: &str| {
        let vault = vault_for_sync.get()?;
        vault
            .get(host)
            .ok()
            .flatten()
            .map(|secret| (secret.user, secret.password))
    });
    SyncService::new(config_path.to_path_buf(), state_dir.to_path_buf(), creds, watch)
}

#[cfg(test)]
pub(super) fn test_service(dir: PathBuf) -> Arc<SyncService> {
    let watch: WatchFn = Arc::new(|_| {
        Err(mooring_core::WatchError("测试不启动监听".to_string()))
    });
    let creds: CredentialLookup = Arc::new(|_| None);
    SyncService::new(dir.join("mooring.json"), dir, creds, watch)
}

impl Host {
    /// 两个小方法借住在这里：宿主本身已经贴着规模白名单上限。
    pub fn recheck(&self) {
        if let Some(engine) = crate::host_util::lock(&self.live).engine.as_ref() {
            engine.recheck_all();
        }
    }

    pub(super) fn now(&self) -> mooring_core::Tick {
        mooring_core::Tick::from_millis(self.started.elapsed().as_millis() as u64)
    }

    pub fn set_sync_resources(&self, dir: Option<PathBuf>) {
        self.sync.set_resources(dir);
    }

    pub fn start_sync_worker(&self) {
        self.sync.start_worker();
    }

    pub fn sync_snapshot(&self) -> SyncSnapshotView {
        self.sync.snapshot()
    }

    pub fn sync_detail(&self, task_id: &str) -> SyncDetailView {
        self.sync.detail(task_id)
    }

    pub fn sync_save(&self, draft: &SyncTaskDraft) -> Result<SyncSaveResult, String> {
        apply_sync_credentials(self, draft)?;
        self.sync.save_task(draft)
    }

    /// 同步表单历史输入：主机、端口建议与各协议最近一次执行成功的端口。
    pub fn sync_form_history(&self) -> crate::dto::SyncFormHistoryView {
        self.sync.form_history()
    }

    /// 预览结果里的按规则排除文件数（独立请求，不阻塞预览返回）。
    pub fn sync_preview_excluded(&self, task_id: &str) -> Result<u64, String> {
        self.sync.preview_excluded_files(task_id)
    }

    /// 预览关闭/暂不执行：放行该任务的自动触发。
    pub fn sync_preview_dismiss(&self, task_id: &str) {
        self.sync.dismiss_preview(task_id);
    }

    /// 同步表单回填：只给用户名与是否已有密码，不把明文密码带回界面。
    pub fn sync_credential_hint(&self, host: &str) -> Option<SyncCredentialHintView> {
        let vault = self.vault.get()?;
        let secret = vault.get(host).ok().flatten()?;
        Some(SyncCredentialHintView {
            user: secret.user,
            has_password: !secret.password.is_empty(),
        })
    }

    pub fn sync_remove(&self, task_id: &str) -> Result<(), String> {
        self.sync.remove_task(task_id)
    }

    pub fn sync_reorder(&self, ids: &[String]) -> Result<(), String> {
        self.sync.reorder_tasks(ids)
    }

    pub fn sync_browse_remote(
        &self,
        draft: &crate::dto::SyncRemoteBrowseDraft,
    ) -> Result<crate::dto::SyncRemoteDirsView, String> {
        self.sync.browse_remote(draft)
    }

    pub fn sync_check_connection(
        &self,
        draft: &crate::dto::SyncRemoteBrowseDraft,
    ) -> Result<(), String> {
        self.sync.check_connection(draft)
    }

    pub fn sync_scan_webdav_cert(
        &self,
        host: &str,
        port: u16,
    ) -> Result<crate::dto::SyncWebdavCertView, String> {
        self.sync.scan_webdav_cert(host, port)
    }

    pub fn sync_confirm_webdav_cert(&self, host: &str, port: u16, pem: &str) -> Result<(), String> {
        self.sync.confirm_webdav_cert(host, port, pem)
    }

    pub fn sync_trigger(
        &self,
        task_id: &str,
        preview_only: bool,
    ) -> Result<SyncRunReportView, String> {
        self.sync.trigger(task_id, preview_only)
    }

    pub fn sync_confirm(
        &self,
        task_id: &str,
        policy: Option<&str>,
        cutoff_ms: Option<u64>,
    ) -> Result<SyncRunReportView, String> {
        self.sync.confirm(task_id, policy, cutoff_ms)
    }

    pub fn sync_recheck(&self, task_id: &str) -> Result<crate::sync::precheck::CasePlan, String> {
        self.sync.recheck_conflicts(task_id)
    }

    pub fn sync_scan_host_keys(&self, task_id: &str) -> Result<Vec<SyncHostKeyView>, String> {
        self.sync.scan_host_keys(task_id)
    }

    pub fn sync_confirm_host_keys(&self, task_id: &str, lines: &[String]) -> Result<(), String> {
        self.sync.confirm_host_keys(task_id, lines)
    }

    pub fn sync_browse_dir(
        &self,
        source: &str,
        rel: &str,
    ) -> Result<Vec<SyncDirEntryView>, String> {
        self.sync.browse_dir(source, rel)
    }
}

/// 保存同步任务前先把界面填的账号密码落到凭据库（不写进配置文件）。
///
/// 密码留空表示沿用这台主机已保存的密码；只改了用户名时对齐凭据里的用户名，
/// 与挂载连接的编辑行为一致。没有已存密码又没填密码时直接拒绝。
fn apply_sync_credentials(host: &Host, draft: &SyncTaskDraft) -> Result<(), String> {
    let credential_host = if draft.credential_host.trim().is_empty() {
        draft.host.trim()
    } else {
        draft.credential_host.trim()
    };
    if credential_host.is_empty() {
        return Err("主机不能为空".to_string());
    }
    let username = draft.username.trim();
    if username.is_empty() {
        return Err("请填写用户名".to_string());
    }
    let has_stored = host
        .vault
        .get()
        .and_then(|vault| vault.get(credential_host).ok().flatten())
        .map(|secret| !secret.password.is_empty())
        .unwrap_or(false);
    if !draft.password.is_empty() {
        host.save_password(credential_host, username, &draft.password)?;
    } else if has_stored {
        host.align_credential_user(credential_host, username)?;
    } else {
        return Err("这台服务器还没有保存密码，请填写密码".to_string());
    }
    Ok(())
}

#[cfg(test)]
#[path = "sync_bridge_tests.rs"]
mod tests;
