//! 同步表单历史输入：保存过的任务、连接成功过的地址与端口、各协议最近一次执行成功的端口。
//!
//! 落在状态目录 `sync-form-history.json`，只给新建任务时做补全建议，不改同步配置本身。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};

use mooring_cli::{SyncBackend, SyncTask};

use super::persist::{write_atomic, SyncHistoryEntry};
use crate::dto::SyncFormHistoryView;

pub const FORM_HISTORY_FILE: &str = "sync-form-history.json";
const MAX_HOSTS: usize = 20;
const MAX_PORTS: usize = 20;

static HISTORY_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn history_lock() -> MutexGuard<'static, ()> {
    HISTORY_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormHistory {
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub ports: BTreeMap<String, Vec<u16>>,
    #[serde(default)]
    pub last_success_ports: BTreeMap<String, u16>,
}

fn remember_value<T: PartialEq>(list: &mut Vec<T>, value: T, limit: usize) {
    list.retain(|item| *item != value);
    list.insert(0, value);
    list.truncate(limit);
}

impl FormHistory {
    pub fn remember_host(&mut self, host: &str) {
        let host = host.trim();
        if host.is_empty() {
            return;
        }
        remember_value(&mut self.hosts, host.to_string(), MAX_HOSTS);
    }

    pub fn remember_port(&mut self, backend: &str, port: u16) {
        if port == 0 {
            return;
        }
        let list = self.ports.entry(backend.to_string()).or_default();
        remember_value(list, port, MAX_PORTS);
    }

    pub fn record_task(&mut self, task: &SyncTask) {
        self.remember_host(&task.host);
        if !task.credential_host.trim().is_empty() {
            self.remember_host(&task.credential_host);
        }
        self.remember_port(task.backend.as_str(), task.port);
    }

    pub fn record_connection(&mut self, backend: SyncBackend, host: &str, port: u16) {
        self.remember_host(host);
        self.remember_port(backend.as_str(), port);
    }

    pub fn record_success(&mut self, backend: SyncBackend, host: &str, port: u16) {
        self.remember_host(host);
        self.remember_port(backend.as_str(), port);
        self.last_success_ports
            .insert(backend.as_str().to_string(), port);
    }

    pub fn to_view(&self) -> SyncFormHistoryView {
        SyncFormHistoryView {
            hosts: self.hosts.clone(),
            ports: self.ports.clone(),
            last_success_ports: self.last_success_ports.clone(),
        }
    }
}

/// 给界面的完整历史视图：落盘记录 + 当前任务配置里的地址/端口；
/// 旧任务的成功记录从同步历史表补算各协议最近一次执行成功的端口。
pub fn view(
    state_dir: &Path,
    tasks: &[SyncTask],
    history: &[SyncHistoryEntry],
) -> SyncFormHistoryView {
    let mut view = read(state_dir).to_view();
    for task in tasks {
        for host in [task.host.trim(), task.credential_host.trim()] {
            if !host.is_empty() && !view.hosts.iter().any(|item| item == host) {
                view.hosts.push(host.to_string());
            }
        }
        let ports = view
            .ports
            .entry(task.backend.as_str().to_string())
            .or_default();
        if !ports.contains(&task.port) {
            ports.push(task.port);
        }
    }
    view.hosts.truncate(MAX_HOSTS);
    for ports in view.ports.values_mut() {
        ports.truncate(MAX_PORTS);
    }
    for row in history.iter().rev() {
        if row.result != "success" {
            continue;
        }
        let Some(task) = tasks.iter().find(|task| task.id == row.task_id) else {
            continue;
        };
        view.last_success_ports
            .entry(task.backend.as_str().to_string())
            .or_insert(task.port);
    }
    view
}

pub fn history_path(state_dir: &Path) -> PathBuf {
    state_dir.join(FORM_HISTORY_FILE)
}

/// 读历史；文件缺失或损坏都当空历史，不能因为建议数据坏掉就阻断表单。
pub fn read(state_dir: &Path) -> FormHistory {
    let Ok(text) = std::fs::read_to_string(history_path(state_dir)) else {
        return FormHistory::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn write(state_dir: &Path, history: &FormHistory) -> Result<(), String> {
    let text = serde_json::to_string_pretty(history)
        .map_err(|err| format!("序列化表单历史失败：{err}"))?;
    write_atomic(&history_path(state_dir), &format!("{text}\n"))
}

pub fn record_task(state_dir: &Path, task: &SyncTask) -> Result<(), String> {
    let _guard = history_lock();
    let mut history = read(state_dir);
    history.record_task(task);
    write(state_dir, &history)
}

pub fn record_connection(
    state_dir: &Path,
    backend: SyncBackend,
    host: &str,
    port: u16,
) -> Result<(), String> {
    let _guard = history_lock();
    let mut history = read(state_dir);
    history.record_connection(backend, host, port);
    write(state_dir, &history)
}

pub fn record_success(
    state_dir: &Path,
    backend: SyncBackend,
    host: &str,
    port: u16,
) -> Result<(), String> {
    let _guard = history_lock();
    let mut history = read(state_dir);
    history.record_success(backend, host, port);
    write(state_dir, &history)
}
