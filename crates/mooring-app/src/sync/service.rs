//! 同步任务的应用层服务：配置读写入口、引擎懒启动、触发循环与界面快照。
//!
//! 这里把前面各片的原语串起来：读任务配置 → 触发调度/目录监听 → 按任务取凭据并
//! obscure → 用连接字符串跑 `run_task` 或 `lsf -R` 预检 → 结果都落状态目录。
//! 启动路径不读凭据：引擎只在第一次真正运行或预检时拉起。
// file-size-exemption: 930

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mooring_cli::sync::CaseScan;
use mooring_cli::{
    parse, SyncBackend, SyncConfig, SyncMode, SyncRules, SyncTask, SyncTrigger, TreeEntry,
};

use super::bwlimit::BandwidthApplier;
use super::form_history;
use super::guard::{GuardSpec, ENGINE_LOG_FILE};
use super::htpasswd::{htpasswd_line, random_password, remove_htpasswd, write_htpasswd, HTPASSWD_FILE};
use super::launch::{engine_args, locate_rclone, obscure_password, RemoteAuth};
use super::persist::{
    append_timeline_event, has_real_history, read_history, read_logs, read_progress,
    record_failure, SyncProgress,
};
use super::precheck;
use super::preview_stats;
use super::reachability::HostReachability;
use super::rc::RcClient;
use super::record::{now_ms, read_engine_record};
use super::remote_browse;
use super::runner::{run_task, RunStatus, TaskRunRequest};
use super::sftp_keys;
use super::trigger::{
    apply_watcher_event, RealtimeWatcherSet, TriggerReason, TriggerScheduler, WatchFn,
    WatcherEvent, REALTIME_DEBOUNCE_MS,
};
use super::webdav_cert;

use crate::dto::{
    SyncDetailView, SyncDirEntryView, SyncFailureView, SyncFormHistoryView, SyncHistoryRow,
    SyncHostKeyView, SyncLogRow, SyncProgressView, SyncRemoteBrowseDraft, SyncRemoteDirsView,
    SyncRunReportView, SyncSaveResult, SyncSnapshotView, SyncTaskDraft, SyncTaskView,
    SyncTreeView, SyncWebdavCertView,
};

/// 凭据查表：按主机名取 `(用户名, 明文密码)`。由宿主包进 Vault，同步层不碰加密文件。
pub type CredentialLookup = Arc<dyn Fn(&str) -> Option<(String, String)> + Send + Sync>;

struct EngineSession {
    child: Child,
    stdin: ChildStdin,
    client: RcClient,
}

impl Drop for EngineSession {
    fn drop(&mut self) {
        // 守护收到 stop 会 core/quit、删 htpasswd 与 engine.json；不在这里阻塞等。
        let _ = self.stdin.write_all(b"stop\n");
        let _ = self.stdin.flush();
        let _ = &self.child;
    }
}

struct Inner {
    tasks: Vec<SyncTask>,
    max_parallel_tasks: usize,
    bandwidth_limit_mb: u64,
    signature: String,
    engine: Option<EngineSession>,
    scheduler: TriggerScheduler,
    watchers: Option<RealtimeWatcherSet>,
    watch_rx: Option<Receiver<(String, WatcherEvent)>>,
    running: usize,
    bw: BandwidthApplier,
}

pub struct SyncService {
    config_path: PathBuf,
    state_dir: PathBuf,
    creds: CredentialLookup,
    watch: WatchFn,
    resources: Mutex<Option<PathBuf>>,
    inner: Mutex<Inner>,
    worker_started: AtomicBool,
    seq: AtomicU64,
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn empty_inner() -> Inner {
    Inner {
        tasks: Vec::new(),
        max_parallel_tasks: 1,
        bandwidth_limit_mb: 0,
        signature: String::new(),
        engine: None,
        scheduler: TriggerScheduler::new(&[], now_ms(), REALTIME_DEBOUNCE_MS),
        watchers: None,
        watch_rx: None,
        running: 0,
        bw: BandwidthApplier::new(),
    }
}

impl SyncService {
    pub fn new(
        config_path: PathBuf,
        state_dir: PathBuf,
        creds: CredentialLookup,
        watch: WatchFn,
    ) -> Arc<Self> {
        Arc::new(SyncService {
            config_path,
            state_dir,
            creds,
            watch,
            resources: Mutex::new(None),
            inner: Mutex::new(empty_inner()),
            worker_started: AtomicBool::new(false),
            seq: AtomicU64::new(1),
        })
    }

    pub fn set_resources(&self, dir: Option<PathBuf>) {
        *lock(&self.resources) = dir;
    }

    /// 应用入口调用：起一条 300 ms 的触发循环，处理定时/实时/目录事件直到进程退出。
    pub fn start_worker(self: &Arc<Self>) {
        if self.worker_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let svc = Arc::clone(self);
        std::thread::spawn(move || svc.worker_loop());
    }

    fn load_sync(&self) -> Result<SyncConfig, String> {
        if !self.config_path.exists() {
            return Ok(SyncConfig::default());
        }
        let text = std::fs::read_to_string(&self.config_path)
            .map_err(|err| format!("读不到配置：{err}"))?;
        let config = parse(&text).map_err(|err| format!("配置文件有问题：{err}"))?;
        Ok(config.sync)
    }

    /// 配置变了才重建任务表与监听；同签名的周期调用只读一次配置。
    pub fn refresh_tasks(&self) -> Result<(), String> {
        let sync = self.load_sync()?;
        let signature = format!(
            "{}|{}|{:?}",
            sync.max_parallel_tasks, sync.bandwidth_limit_mb, sync.tasks
        );
        let mut inner = lock(&self.inner);
        if inner.signature == signature {
            return Ok(());
        }
        inner.signature = signature;
        inner.max_parallel_tasks = sync.max_parallel_tasks.clamp(1, 4);
        inner.bandwidth_limit_mb = sync.bandwidth_limit_mb;
        inner.scheduler.set_tasks(&sync.tasks, now_ms());
        if let Some(mut old) = inner.watchers.take() {
            old.stop_all();
        }
        let (set, rx) = RealtimeWatcherSet::start(&sync.tasks, Arc::clone(&self.watch));
        inner.watchers = Some(set);
        inner.watch_rx = Some(rx);
        inner.tasks = sync.tasks;
        Ok(())
    }

    fn drain_events(&self, at_ms: u64) {
        let mut inner = lock(&self.inner);
        let events: Vec<(String, WatcherEvent)> = match inner.watch_rx.as_ref() {
            Some(rx) => {
                let mut list = Vec::new();
                while let Ok(event) = rx.try_recv() {
                    list.push(event);
                }
                list
            }
            None => Vec::new(),
        };
        for (task_id, event) in events {
            let _ = apply_watcher_event(
                &mut inner.scheduler,
                &self.state_dir,
                &task_id,
                event,
                at_ms,
            );
        }
    }

    fn find_task(&self, task_id: &str) -> Result<SyncTask, String> {
        let sync = self.load_sync()?;
        sync.tasks
            .into_iter()
            .find(|task| task.id == task_id)
            .ok_or_else(|| format!("找不到同步任务 `{task_id}`"))
    }

    pub fn snapshot(&self) -> SyncSnapshotView {
        let _ = self.refresh_tasks();
        self.drain_events(now_ms());
        let sync = self.load_sync().unwrap_or_default();
        let progress = read_progress(&self.state_dir);
        let tasks = sync
            .tasks
            .iter()
            .map(|task| task_view(task, &self.state_dir, progress.get(&task.id)))
            .collect();
        SyncSnapshotView {
            tasks,
            max_parallel_tasks: sync.max_parallel_tasks,
            bandwidth_limit_mb: sync.bandwidth_limit_mb,
        }
    }

    /// 表单输入历史：保存/连接过的地址端口建议，以及各协议最近一次执行成功的端口。
    pub fn form_history(&self) -> SyncFormHistoryView {
        let sync = self.load_sync().unwrap_or_default();
        form_history::view(
            &self.state_dir,
            &sync.tasks,
            &read_history(&self.state_dir),
        )
    }

    pub fn detail(&self, task_id: &str) -> SyncDetailView {
        let mut history: Vec<SyncHistoryRow> = read_history(&self.state_dir)
            .into_iter()
            .filter(|row| row.task_id == task_id)
            .map(|row| SyncHistoryRow {
                run_id: row.run_id,
                at_ms: row.at_ms,
                result: row.result,
                bytes: row.bytes,
                files: row.files,
                failures: row.failures,
                message: row.message,
            })
            .collect();
        history.reverse();
        let mut logs: Vec<SyncLogRow> = read_logs(&self.state_dir)
            .into_iter()
            .filter(|row| row.task_id == task_id)
            .map(|row| SyncLogRow {
                run_id: row.run_id,
                at_ms: row.at_ms,
                kind: row.kind,
                path: row.path,
                reason: row.reason,
            })
            .collect();
        logs.reverse();
        let exclusions = precheck::task_case_exclusions(&self.state_dir, task_id);
        SyncDetailView {
            history,
            logs,
            conflict_groups: exclusions.groups,
            skipped_dirs: exclusions.skipped_dirs,
        }
    }

    pub fn save_task(&self, draft: &SyncTaskDraft) -> Result<SyncSaveResult, String> {
        let current = self.load_sync().unwrap_or_default();
        let task = task_from_draft(draft)?;
        let max_parallel = draft
            .max_parallel_tasks
            .unwrap_or(current.max_parallel_tasks);
        let bandwidth = draft
            .bandwidth_limit_mb
            .unwrap_or(current.bandwidth_limit_mb);
        let id = task.id.clone();
        crate::config_write::sync_upsert(&self.config_path, task.clone(), max_parallel, bandwidth)?;
        let _ = form_history::record_task(&self.state_dir, &task);
        self.refresh_tasks()?;
        let mut result = SyncSaveResult {
            task_id: id,
            ..SyncSaveResult::default()
        };
        match self.precheck_task_inner(&task) {
            Ok(scan) => {
                result.conflict_groups = scan.collisions;
                result.skipped_dirs = scan.skipped_dirs;
            }
            Err(err) => {
                result.warning = Some(format!("任务已保存，但大小写冲突检测未完成：{err}"));
            }
        }
        Ok(result)
    }

    pub fn remove_task(&self, task_id: &str) -> Result<(), String> {
        crate::config_write::sync_remove(&self.config_path, task_id)?;
        let _ = precheck::clear_case_exclusions(&self.state_dir, task_id);
        self.refresh_tasks()
    }

    pub fn reorder_tasks(&self, ids: &[String]) -> Result<(), String> {
        crate::config_write::sync_reorder(&self.config_path, ids)?;
        self.refresh_tasks()
    }

    /// 抓取 WebDAV 服务器证书并给出 SHA256 指纹，供界面展示让用户确认。
    pub fn scan_webdav_cert(&self, host: &str, port: u16) -> Result<SyncWebdavCertView, String> {
        let host = host.trim();
        let port = super::routing::effective_port(SyncBackend::Webdav, host, port);
        let cert = webdav_cert::scan_webdav_cert(host, port)?;
        Ok(SyncWebdavCertView {
            host: host.to_string(),
            port,
            subject: cert.subject,
            fingerprint: cert.fingerprint,
            not_after: cert.not_after,
            pem: cert.pem,
            host_covered: cert.host_covered,
        })
    }

    /// 保存用户确认的 WebDAV 证书指纹。信任按指纹而非 host:port，换 IP 不再需要重新确认。
    pub fn confirm_webdav_cert(&self, _host: &str, _port: u16, pem: &str) -> Result<(), String> {
        let fingerprint = webdav_cert::fingerprint_of_pem(pem)?;
        webdav_cert::add_trusted(&self.state_dir, &fingerprint)
    }

    /// WebDAV 连接前抓一次服务端证书比对指纹。命中才放行；否则报 x509 让界面弹确认框。
    /// 非 WebDAV 直接通过。端口按实际连接用的有效端口解析，避免探测出的端口与校验不一致。
    fn guard_webdav_cert(&self, backend: SyncBackend, host: &str, port: u16) -> Result<(), String> {
        if backend != SyncBackend::Webdav {
            return Ok(());
        }
        let host = host.trim();
        let port = super::routing::effective_port(SyncBackend::Webdav, host, port);
        webdav_cert::verify_webdav_trust(&self.state_dir, host, port)
    }

    /// 列出远端目录供表单点选。凭据只在内存里用：优先表单填的值，缺的从 Vault 取；
    /// 密码先 obscure 再拼连接串，不落盘、不写配置。
    pub fn browse_remote(
        &self,
        draft: &SyncRemoteBrowseDraft,
    ) -> Result<SyncRemoteDirsView, String> {
        if let Ok(backend) = backend_from_str(&draft.backend) {
            self.guard_webdav_cert(backend, &draft.host, draft.port.unwrap_or(0))?;
        }
        let view = remote_browse::browse_remote(
            draft,
            &self.state_dir,
            &|| self.rclone_path(),
            &*self.creds,
        )?;
        if let Ok(backend) = backend_from_str(&draft.backend) {
            let requested = draft.port.filter(|port| *port != 0).unwrap_or(backend.default_port());
            let port = super::routing::effective_port(backend, draft.host.trim(), requested);
            let _ = form_history::record_connection(&self.state_dir, backend, draft.host.trim(), port);
        }
        Ok(view)
    }

    /// 表单第一步的连通性检测：按当前草稿实际连一次远端（根目录），凭据只走内存或 Vault。
    pub fn check_connection(&self, draft: &SyncRemoteBrowseDraft) -> Result<(), String> {
        let backend = backend_from_str(&draft.backend)?;
        let host = draft.host.trim();
        if host.is_empty() {
            return Err("请先填写主机地址".to_string());
        }
        if backend == SyncBackend::Sftp {
            let port = draft
                .port
                .filter(|value| *value != 0)
                .unwrap_or(backend.default_port());
            let port = super::routing::effective_port(backend, host, port);
            if sftp_keys::confirmed_key_entry_for(&self.state_dir, host, port).is_none() {
                // 指纹未确认时 rclone 不会允许连接，先用 ssh-keyscan 确认 SSH 服务可达与取到公钥。
                let keys = sftp_keys::scan_host_keys(host, port)?;
                if keys.is_empty() {
                    return Err("没有取到 SFTP 主机公钥".to_string());
                }
                return Ok(());
            }
        }
        let mut probe = draft.clone();
        probe.path.clear();
        self.browse_remote(&probe).map(|_| ()).map_err(|err| {
            match err.strip_prefix("读取远端目录失败：") {
                Some(rest) => format!("连接检测失败：{rest}"),
                None => err,
            }
        })
    }

    fn precheck_task_inner(&self, task: &SyncTask) -> Result<CaseScan, String> {
        let mut resolved = task.clone();
        resolved.port = super::routing::effective_port(task.backend, &task.host, task.port);
        let task = &resolved;
        if task.backend == SyncBackend::Sftp && sftp_keys::stored_host_keys(&self.state_dir, task).is_none()
        {
            return Err("SFTP 任务还没有确认主机指纹".to_string());
        }
        self.guard_webdav_cert(task.backend, &task.host, task.port)?;
        let rclone = self.rclone_path()?;
        let (username, password) = (self.creds)(&task.credential_host)
            .ok_or_else(|| "这台服务器还没存凭据".to_string())?;
        let obscured = obscure_password(&rclone, &password)?;
        let auth = RemoteAuth {
            username,
            obscured_password: obscured,
        };
        precheck::run_precheck(task, &self.state_dir, &auth, &rclone, now_ms())
    }

    pub fn recheck_conflicts(&self, task_id: &str) -> Result<CaseScan, String> {
        self.refresh_tasks()?;
        let task = self.find_task(task_id)?;
        self.precheck_task_inner(&task)
    }

    pub fn scan_host_keys(&self, task_id: &str) -> Result<Vec<SyncHostKeyView>, String> {
        let task = self.find_task(task_id)?;
        if task.backend != SyncBackend::Sftp {
            return Err("只有 SFTP 任务需要确认主机指纹".to_string());
        }
        let keys = sftp_keys::scan_host_keys(&task.host, task.port)?;
        Ok(keys
            .into_iter()
            .map(|key| SyncHostKeyView {
                key_type: key.key_type,
                key: key.key,
                fingerprint: key.fingerprint,
                line: key.line,
            })
            .collect())
    }

    pub fn confirm_host_keys(&self, task_id: &str, lines: &[String]) -> Result<(), String> {
        let task = self.find_task(task_id)?;
        if task.backend != SyncBackend::Sftp {
            return Err("只有 SFTP 任务需要确认主机指纹".to_string());
        }
        let keys = sftp_keys::parse_keyscan(&lines.join("\n"));
        if keys.is_empty() {
            return Err("没有可用的主机公钥".to_string());
        }
        sftp_keys::write_host_keys(&self.state_dir, &task.host, task.port, &keys)?;
        Ok(())
    }

    /// 手动触发 / 重新预演：首跑（还没有真实历史）只跑 dry-run 并标 `preview_required`，
    /// 由界面展示统计后确认，再走 `confirm`。
    pub fn trigger(&self, task_id: &str, preview_only: bool) -> Result<SyncRunReportView, String> {
        self.refresh_tasks()?;
        let task = self.find_task(task_id)?;
        let dry_run = preview_only || !has_real_history(&self.state_dir, task_id);
        self.manual_guard(task_id, || self.run_task_inner(&task, dry_run), dry_run, dry_run)
    }

    pub fn confirm(&self, task_id: &str) -> Result<SyncRunReportView, String> {
        self.refresh_tasks()?;
        let task = self.find_task(task_id)?;
        {
            let mut inner = lock(&self.inner);
            inner.scheduler.release_preview(task_id);
            inner.scheduler.clear_pending(task_id);
        }
        self.manual_guard(task_id, || self.run_task_inner(&task, false), false, false)
    }

    /// 预览关闭/暂不执行：放行自动触发，并丢弃预览期间积攒的触发事件。
    pub fn dismiss_preview(&self, task_id: &str) {
        let mut inner = lock(&self.inner);
        inner.scheduler.release_preview(task_id);
        inner.scheduler.clear_pending(task_id);
    }

    /// 预览结果里的「按规则排除」文件数：独立请求，避免拖慢预览结果返回。
    pub fn preview_excluded_files(&self, task_id: &str) -> Result<u64, String> {
        self.refresh_tasks()?;
        let task = self.find_task(task_id)?;
        let rclone = self.rclone_path()?;
        preview_stats::count_excluded_for_task(&rclone, &task, &self.state_dir)
    }

    fn manual_guard<F>(
        &self,
        task_id: &str,
        run: F,
        preview_required: bool,
        hold_preview: bool,
    ) -> Result<SyncRunReportView, String>
    where
        F: FnOnce() -> Result<SyncRunReportView, String>,
    {
        {
            let mut inner = lock(&self.inner);
            if inner.scheduler.is_running(task_id) {
                return Err("这个任务正在运行，等它结束再试".to_string());
            }
            // 手动触发与自动触发共用同一份额度；占满时拒绝，而不是绕过上限并发跑。
            if inner.running >= inner.max_parallel_tasks {
                return Err(format!(
                    "已有 {} 个同步任务在运行，等其中一个结束再试",
                    inner.running
                ));
            }
            if inner.scheduler.manual(task_id).is_none() {
                return Err("这个任务正在运行，等它结束再试".to_string());
            }
            inner.running += 1;
            if hold_preview {
                inner.scheduler.hold_preview(task_id);
            }
        }
        let result = run();
        {
            let mut inner = lock(&self.inner);
            inner.running = inner.running.saturating_sub(1);
            inner.scheduler.finish(task_id);
        }
        let mut report = result?;
        report.preview_required = preview_required;
        Ok(report)
    }

    fn rclone_path(&self) -> Result<PathBuf, String> {
        let exe = std::env::current_exe().map_err(|err| format!("找不到当前程序：{err}"))?;
        let resources = lock(&self.resources).clone();
        locate_rclone(&exe, resources.as_deref())
            .ok_or_else(|| "找不到 rclone 可执行文件（开发时可设 MOORING_RCLONE）".to_string())
    }

    fn run_task_inner(&self, task: &SyncTask, dry_run: bool) -> Result<SyncRunReportView, String> {
        let mut resolved = task.clone();
        resolved.port = super::routing::effective_port(task.backend, &task.host, task.port);
        let task = &resolved;
        self.guard_webdav_cert(task.backend, &task.host, task.port)?;
        let rclone = self.rclone_path()?;
        let (username, password) = (self.creds)(&task.credential_host)
            .ok_or_else(|| "这台服务器还没存凭据，先在凭据里保存用户名与密码".to_string())?;
        let obscured = obscure_password(&rclone, &password)?;
        let auth = RemoteAuth {
            username,
            obscured_password: obscured,
        };
        let client = self.ensure_engine(&rclone)?;
        let run_id = self.seq.fetch_add(1, Ordering::SeqCst);
        let log_path = self.state_dir.join(ENGINE_LOG_FILE);
        let request = TaskRunRequest {
            task,
            state_dir: &self.state_dir,
            auth: &auth,
            dry_run,
            run_id,
            now_ms: now_ms(),
            poll_interval: Duration::from_millis(500),
            max_polls: 43_200,
            engine_log: Some(&log_path),
        };
        let mut reach = HostReachability::new();
        let mut sleep = |delay: Duration| std::thread::sleep(delay);
        let report = run_task(&client, &request, &mut reach, &mut sleep)?;
        if !dry_run && report.status == RunStatus::Success {
            let _ = form_history::record_success(
                &self.state_dir,
                task.backend,
                &task.host,
                task.port,
            );
        }
        Ok(SyncRunReportView {
            status: run_status_text(report.status).to_string(),
            attempts: report.attempts,
            bytes: report.bytes,
            files: report.files,
            failures: report
                .failures
                .into_iter()
                .map(|item| SyncFailureView {
                    path: item.path,
                    reason: item.reason,
                    at_ms: item.at_ms,
                })
                .collect(),
            message: report.message,
            preview_required: dry_run,
        })
    }

    fn ensure_engine(&self, rclone: &Path) -> Result<RcClient, String> {
        let mut inner = lock(&self.inner);
        if let Some(session) = inner.engine.as_mut() {
            if session.child.try_wait().ok().flatten().is_none() {
                return Ok(session.client.clone());
            }
            inner.engine = None;
        }
        let session = self.spawn_engine(rclone)?;
        let client = session.client.clone();
        inner.engine = Some(session);
        let mb = inner.bandwidth_limit_mb;
        let seconds = local_seconds_of_day();
        let _ = inner.bw.apply(&client, mb, seconds, true);
        Ok(client)
    }

    fn spawn_engine(&self, rclone: &Path) -> Result<EngineSession, String> {
        std::fs::create_dir_all(&self.state_dir)
            .map_err(|err| format!("建不了状态目录：{err}"))?;
        let password = random_password()?;
        let htpath = self.state_dir.join(HTPASSWD_FILE);
        write_htpasswd(&htpath, &htpasswd_line("mooring", &password))?;
        let spec = GuardSpec {
            rclone: rclone.display().to_string(),
            args: engine_args(&self.state_dir),
            env: BTreeMap::new(),
            state_dir: self.state_dir.display().to_string(),
            htpasswd: htpath.display().to_string(),
            rc_password: Some(password.clone()),
        };
        let exe = std::env::current_exe().map_err(|err| format!("找不到当前程序：{err}"))?;
        let mut command = Command::new(exe);
        command
            .arg("--sync-engine-guard")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        mooring_platform_win::process::quiet(&mut command);
        let mut child = command
            .spawn()
            .map_err(|err| format!("起不了同步引擎守护：{err}"))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "拿不到同步引擎守护的标准输入".to_string())?;
        let line = serde_json::to_string(&spec).map_err(|err| format!("序列化启动清单失败：{err}"))?;
        if let Err(err) = writeln!(stdin, "{line}") {
            let _ = child.kill();
            remove_htpasswd(&htpath);
            return Err(format!("写不进同步引擎守护的启动清单：{err}"));
        }
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                remove_htpasswd(&htpath);
                return Err(format!("同步引擎守护提前退出：{status}"));
            }
            if let Some(record) = read_engine_record(&self.state_dir) {
                if record.guard_pid == child.id() {
                    let client = RcClient::new(record.port, password);
                    return Ok(EngineSession {
                        child,
                        stdin,
                        client,
                    });
                }
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                remove_htpasswd(&htpath);
                return Err("同步引擎启动超时".to_string());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn worker_loop(self: Arc<Self>) {
        loop {
            std::thread::sleep(Duration::from_millis(300));
            if let Err(err) = self.refresh_tasks() {
                eprintln!("同步配置读取失败：{err}");
            }
            let now = now_ms();
            self.drain_events(now);
            let due = {
                let mut inner = lock(&self.inner);
                inner.scheduler.tick(now)
            };
            for item in due {
                if item.reason == TriggerReason::Manual {
                    continue;
                }
                let can_start = {
                    let mut inner = lock(&self.inner);
                    if inner.running >= inner.max_parallel_tasks {
                        inner.scheduler.abandon_start(&item.task_id, now);
                        false
                    } else {
                        inner.running += 1;
                        true
                    }
                };
                if !can_start {
                    continue;
                }
                let svc = Arc::clone(&self);
                let task_id = item.task_id.clone();
                std::thread::spawn(move || {
                    if let Err(err) = svc.run_auto(&task_id) {
                        record_failure(&svc.state_dir, &task_id, &err, now_ms());
                    }
                    let mut inner = lock(&svc.inner);
                    inner.running = inner.running.saturating_sub(1);
                    inner.scheduler.finish(&task_id);
                });
            }
        }
    }

    fn run_auto(&self, task_id: &str) -> Result<(), String> {
        let task = self.find_task(task_id)?;
        if !has_real_history(&self.state_dir, task_id) {
            let progress = read_progress(&self.state_dir).remove(task_id);
            if progress
                .as_ref()
                .is_some_and(|item| item.state == "dry_run")
            {
                // 首次预演已经给出统计，等界面确认；不反复预演也不偷跑真实传输。
                return Ok(());
            }
            let mut report = self.run_task_inner(&task, true)?;
            report.preview_required = true;
            let _ = append_timeline_event(
                &self.state_dir,
                "preview_waiting",
                Some(task_id),
                Some("首次同步先预览，确认后才会开始同步"),
                now_ms(),
            );
            return Ok(());
        }
        let _ = self.run_task_inner(&task, false)?;
        Ok(())
    }

    pub fn browse_dir(&self, source: &str, rel: &str) -> Result<Vec<SyncDirEntryView>, String> {
        let root = PathBuf::from(source.trim());
        if !root.is_dir() {
            return Err("源目录不存在或不是目录".to_string());
        }
        let canonical_root = std::fs::canonicalize(&root)
            .map_err(|err| format!("打不开源目录：{err}"))?;
        let rel_clean = rel.trim().replace('\\', "/");
        if rel_clean.contains("..") {
            return Err("路径不能跳出源目录".to_string());
        }
        let joined = if rel_clean.is_empty() {
            canonical_root.clone()
        } else {
            canonical_root.join(&rel_clean)
        };
        let canonical = std::fs::canonicalize(&joined)
            .map_err(|err| format!("打不开目录：{err}"))?;
        if !canonical.starts_with(&canonical_root) {
            return Err("路径不能跳出源目录".to_string());
        }
        let mut entries = Vec::new();
        let read = std::fs::read_dir(&canonical).map_err(|err| format!("读不了目录：{err}"))?;
        for entry in read.flatten().take(500) {
            let name = entry.file_name().to_string_lossy().to_string();
            let dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
            let path = if rel_clean.is_empty() {
                name.clone()
            } else {
                format!("{rel_clean}/{name}")
            };
            entries.push(SyncDirEntryView { name, path, dir });
        }
        entries.sort_by(|a, b| {
            b.dir.cmp(&a.dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(entries)
    }
}

fn run_status_text(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Success => "success",
        RunStatus::Previewed => "previewed",
        RunStatus::AuthRejected => "snagged",
        RunStatus::Failed => "failed",
        RunStatus::SkippedUnreachable => "skipped",
    }
}

fn task_view(task: &SyncTask, state_dir: &Path, progress: Option<&SyncProgress>) -> SyncTaskView {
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

fn backend_from_str(value: &str) -> Result<SyncBackend, String> {
    match value.trim() {
        "smb" => Ok(SyncBackend::Smb),
        "webdav" => Ok(SyncBackend::Webdav),
        "sftp" => Ok(SyncBackend::Sftp),
        other => Err(format!("不支持的协议 `{other}`")),
    }
}

fn trigger_from_str(value: &str) -> Result<SyncTrigger, String> {
    match value.trim() {
        "" | "manual" => Ok(SyncTrigger::Manual),
        "interval" => Ok(SyncTrigger::Interval),
        "realtime" => Ok(SyncTrigger::Realtime),
        other => Err(format!("不支持的触发方式 `{other}`")),
    }
}

fn task_from_draft(draft: &SyncTaskDraft) -> Result<SyncTask, String> {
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

fn utc_seconds_of_day() -> u32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    (secs % 86_400) as u32
}

#[cfg(test)]
#[path = "tests/service.rs"]
mod service_tests;

/// 本机时区当日秒数：1:00–8:00 不限速的窗口按本机时间算，不是 UTC。
fn local_seconds_of_day() -> u32 {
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
