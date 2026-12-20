//! 宿主与同步服务之间的薄接线：构造服务、把界面命令转交给它。
//! 拆出来只为让 host.rs 不再长过规模白名单。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mooring_core::Platform;

use super::platform::platform_with;
use super::{Host, VaultRef};
use crate::dto::{
    SyncDetailView, SyncDirEntryView, SyncHostKeyView, SyncRunReportView, SyncSaveResult,
    SyncSnapshotView, SyncTaskDraft,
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
        self.sync.save_task(draft)
    }

    pub fn sync_remove(&self, task_id: &str) -> Result<(), String> {
        self.sync.remove_task(task_id)
    }

    pub fn sync_trigger(
        &self,
        task_id: &str,
        preview_only: bool,
    ) -> Result<SyncRunReportView, String> {
        self.sync.trigger(task_id, preview_only)
    }

    pub fn sync_confirm(&self, task_id: &str) -> Result<SyncRunReportView, String> {
        self.sync.confirm(task_id)
    }

    pub fn sync_recheck(&self, task_id: &str) -> Result<mooring_cli::sync::CaseScan, String> {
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
