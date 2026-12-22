//! 同步触发：手动 / 定时 / 实时。
//!
//! 判定部分是纯状态机：所有「什么时候到点」只认调用方给的毫秒读数，假时钟就能逐格测。
//! 实时触发的防抖在这里做（事件只标脏、等安静满一个窗口再触发），平台层只报变更。
//!
//! 三条不能含糊的语义：
//! - 定时任务上一轮没跑完时到点直接跳过，不排队堆叠；实时任务在跑期间只保留脏标记，
//!   结束后合并补跑一次，不能把运行期间发生的变更丢掉；
//! - 溢出把整任务标脏，照样等一个防抖窗口后触发一次全量；
//! - 监听建立失败或关闭 → 标「实时不可用」并告警停用，不自动退化成定时轮询。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use mooring_cli::{SyncTask, SyncTrigger};
use mooring_core::{DirEventSource, DirPoll, WatchError};

use super::persist::{append_timeline_event, set_progress, SyncProgress};

/// 实时触发的防抖窗口：最后一个变更事件之后再安静这么久才触发。
pub const REALTIME_DEBOUNCE_MS: u64 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerReason {
    Manual,
    Interval,
    Realtime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueTask {
    pub task_id: String,
    pub reason: TriggerReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerAlertKind {
    RealtimeUnavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerAlert {
    pub task_id: String,
    pub kind: TriggerAlertKind,
}

/// 实时监听线程送回来的事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatcherEvent {
    Dirty(PathBuf),
    Overflow,
    Closed(String),
}

struct TaskState {
    trigger: SyncTrigger,
    source: PathBuf,
    interval_ms: u64,
    next_due_ms: Option<u64>,
    running: bool,
    dirty: bool,
    deadline_ms: Option<u64>,
    unavailable: Option<String>,
    /// 手动预览进行中或结果待确认：期间挂起该任务的自动触发，确认或关闭预览才放行。
    preview_hold: bool,
}

impl TaskState {
    fn from_task(task: &SyncTask, now_ms: u64) -> Self {
        let interval_ms = task.interval.unwrap_or(60).max(1).saturating_mul(1000);
        TaskState {
            trigger: task.trigger,
            source: task.source.clone(),
            interval_ms,
            next_due_ms: match task.trigger {
                // 定时任务启动即跑首轮，之后按固定节拍；漏掉的节拍不补。
                SyncTrigger::Interval => Some(now_ms),
                _ => None,
            },
            running: false,
            dirty: false,
            deadline_ms: None,
            unavailable: None,
            preview_hold: false,
        }
    }
}

/// 同步触发调度器。
pub struct TriggerScheduler {
    debounce_ms: u64,
    tasks: BTreeMap<String, TaskState>,
}

impl TriggerScheduler {
    pub fn new(tasks: &[SyncTask], now_ms: u64, debounce_ms: u64) -> Self {
        let mut map = BTreeMap::new();
        for task in tasks {
            map.insert(task.id.clone(), TaskState::from_task(task, now_ms));
        }
        TriggerScheduler {
            debounce_ms,
            tasks: map,
        }
    }

    /// 配置重载：同 id 且触发方式与源目录没变的保留在途/脏/不可用状态；
    /// 改了触发方式或源目录的当作新任务重置。
    pub fn set_tasks(&mut self, tasks: &[SyncTask], now_ms: u64) {
        let mut next = BTreeMap::new();
        for task in tasks {
            let state = match self.tasks.remove(&task.id) {
                Some(old)
                    if old.trigger == task.trigger
                        && old.source == task.source
                        && old.trigger != SyncTrigger::Interval =>
                {
                    old
                }
                Some(old)
                    if old.trigger == SyncTrigger::Interval
                        && task.trigger == SyncTrigger::Interval
                        && old.source == task.source =>
                {
                    TaskState {
                        interval_ms: task.interval.unwrap_or(60).max(1).saturating_mul(1000),
                        ..old
                    }
                }
                _ => TaskState::from_task(task, now_ms),
            };
            next.insert(task.id.clone(), state);
        }
        self.tasks = next;
    }

    pub fn is_running(&self, task_id: &str) -> bool {
        self.tasks.get(task_id).is_some_and(|state| state.running)
    }

    pub fn realtime_unavailable_reason(&self, task_id: &str) -> Option<&str> {
        self.tasks
            .get(task_id)
            .and_then(|state| state.unavailable.as_deref())
    }

    /// 到点检查：返回这一拍该跑的任务（每个任务每拍最多一条），并把它标成在跑。
    pub fn tick(&mut self, now_ms: u64) -> Vec<DueTask> {
        let mut due = Vec::new();
        for (task_id, state) in self.tasks.iter_mut() {
            // 预览运行中或结果待确认：定时与实时都不许自动开跑。定时节拍照常推进但不补跑，
            // 实时脏标记留到确认执行覆盖或关闭预览时清掉。
            if state.preview_hold {
                if state.trigger == SyncTrigger::Interval {
                    let interval = state.interval_ms;
                    if let Some(due_at) = state.next_due_ms {
                        if now_ms >= due_at {
                            let steps = (now_ms - due_at) / interval + 1;
                            state.next_due_ms = Some(due_at.saturating_add(steps * interval));
                        }
                    }
                }
                continue;
            }
            match state.trigger {
                SyncTrigger::Manual => {}
                SyncTrigger::Interval => {
                    let interval = state.interval_ms;
                    if let Some(due_at) = state.next_due_ms {
                        if now_ms >= due_at {
                            let steps = (now_ms - due_at) / interval + 1;
                            state.next_due_ms = Some(due_at.saturating_add(steps * interval));
                            if !state.running {
                                state.running = true;
                                due.push(DueTask {
                                    task_id: task_id.clone(),
                                    reason: TriggerReason::Interval,
                                });
                            }
                        }
                    }
                }
                SyncTrigger::Realtime => {
                    if state.unavailable.is_some() || !state.dirty {
                        continue;
                    }
                    let Some(deadline) = state.deadline_ms else {
                        continue;
                    };
                    if now_ms < deadline {
                        continue;
                    }
                    // 在跑时不清脏标记：本次运行扫描源目录后发生的变更不在这一轮里，
                    // 清掉就再也补不回来。留着等 finish 后的下一拍合并补跑一次。
                    if state.running {
                        continue;
                    }
                    state.dirty = false;
                    state.deadline_ms = None;
                    state.running = true;
                    due.push(DueTask {
                        task_id: task_id.clone(),
                        reason: TriggerReason::Realtime,
                    });
                }
            }
        }
        due
    }

    /// 手动触发：在跑就跳过（返回 None），不在跑则立刻占块并返回 DueTask。
    pub fn manual(&mut self, task_id: &str) -> Option<DueTask> {
        let state = self.tasks.get_mut(task_id)?;
        if state.running {
            return None;
        }
        state.running = true;
        Some(DueTask {
            task_id: task_id.to_string(),
            reason: TriggerReason::Manual,
        })
    }

    /// 预览开始：挂起该任务的自动触发，直到确认执行或关闭/暂不执行预览。
    pub fn hold_preview(&mut self, task_id: &str) {
        if let Some(state) = self.tasks.get_mut(task_id) {
            state.preview_hold = true;
        }
    }

    /// 预览结束不再拦截自动触发。
    pub fn release_preview(&mut self, task_id: &str) {
        if let Some(state) = self.tasks.get_mut(task_id) {
            state.preview_hold = false;
        }
    }

    /// 丢弃当前攒下的待触发标记：确认执行会跑一轮覆盖当前源目录，
    /// 暂不执行/关闭预览也不该把预览期间的变更立刻补跑。
    pub fn clear_pending(&mut self, task_id: &str) {
        if let Some(state) = self.tasks.get_mut(task_id) {
            state.dirty = false;
            state.deadline_ms = None;
        }
    }

    /// 本轮结束：释放「在跑」标记。定时任务的下一次节拍在 tick 里已独立推进。
    pub fn finish(&mut self, task_id: &str) {
        if let Some(state) = self.tasks.get_mut(task_id) {
            state.running = false;
        }
    }

    /// 到点后因并发额度不足没有真正开跑：释放「在跑」标记。
    /// 实时任务恢复脏标记并重新起一个防抖窗口，等槽位空出后重试，不能丢掉这次变更；
    /// 定时任务维持跳拍语义，等下一拍。
    pub fn abandon_start(&mut self, task_id: &str, now_ms: u64) {
        let Some(state) = self.tasks.get_mut(task_id) else {
            return;
        };
        state.running = false;
        if state.trigger == SyncTrigger::Realtime {
            state.dirty = true;
            state.deadline_ms = Some(now_ms.saturating_add(self.debounce_ms));
        }
    }

    /// 收一条实时监听事件。监听关闭时返回告警且只返回一次（之后停用该任务）。
    pub fn on_watcher_event(
        &mut self,
        task_id: &str,
        event: WatcherEvent,
        now_ms: u64,
    ) -> Option<TriggerAlert> {
        let state = self.tasks.get_mut(task_id)?;
        if state.trigger != SyncTrigger::Realtime || state.unavailable.is_some() {
            return None;
        }
        match event {
            WatcherEvent::Dirty(_) | WatcherEvent::Overflow => {
                state.dirty = true;
                state.deadline_ms = Some(now_ms.saturating_add(self.debounce_ms));
                None
            }
            WatcherEvent::Closed(reason) => {
                state.unavailable = Some(reason.clone());
                state.dirty = false;
                state.deadline_ms = None;
                Some(TriggerAlert {
                    task_id: task_id.to_string(),
                    kind: TriggerAlertKind::RealtimeUnavailable(reason),
                })
            }
        }
    }
}

/// 把「实时不可用」写进进度与时间线：任务卡片显示状态，时间线留告警记录。
pub fn record_realtime_unavailable(
    state_dir: &Path,
    task_id: &str,
    reason: &str,
    at_ms: u64,
) -> Result<(), String> {
    let mut progress = SyncProgress::new(task_id, "realtime_unavailable", at_ms);
    progress.message = reason.to_string();
    set_progress(state_dir, progress)?;
    append_timeline_event(
        state_dir,
        "realtime_unavailable",
        Some(task_id),
        Some(reason),
        at_ms,
    )
}

/// 监听工厂：生产代码传平台层的 `watch_directory`，测试传假的源。
pub type WatchFn = Arc<dyn Fn(&Path) -> Result<Box<dyn DirEventSource>, WatchError> + Send + Sync>;

struct WatcherHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

/// 每任务一条实时监听线程。事件从统一通道送出，由调度循环交给 `TriggerScheduler`。
pub struct RealtimeWatcherSet {
    handles: BTreeMap<String, WatcherHandle>,
}

impl RealtimeWatcherSet {
    pub fn start(
        tasks: &[SyncTask],
        watch: WatchFn,
    ) -> (Self, Receiver<(String, WatcherEvent)>) {
        let (tx, rx) = channel();
        let mut handles = BTreeMap::new();
        for task in tasks
            .iter()
            .filter(|task| task.trigger == SyncTrigger::Realtime)
        {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stop);
            let id = task.id.clone();
            let source = task.source.clone();
            let watch = Arc::clone(&watch);
            let sender = tx.clone();
            let join = std::thread::spawn(move || {
                let dir = match watch(&source) {
                    Ok(dir) => dir,
                    Err(err) => {
                        let _ = sender.send((id, WatcherEvent::Closed(err.to_string())));
                        return;
                    }
                };
                while !stop_flag.load(Ordering::SeqCst) {
                    match dir.poll(Duration::from_millis(100)) {
                        DirPoll::Idle => {}
                        DirPoll::Dirty(path) => {
                            if sender.send((id.clone(), WatcherEvent::Dirty(path))).is_err() {
                                return;
                            }
                        }
                        DirPoll::Overflow => {
                            let _ = sender.send((id.clone(), WatcherEvent::Overflow));
                        }
                        DirPoll::Closed => {
                            let _ = sender
                                .send((id.clone(), WatcherEvent::Closed("监听已关闭".to_string())));
                            return;
                        }
                    }
                }
            });
            handles.insert(
                task.id.clone(),
                WatcherHandle {
                    stop,
                    join: Some(join),
                },
            );
        }
        (RealtimeWatcherSet { handles }, rx)
    }

    pub fn watched_tasks(&self) -> Vec<String> {
        self.handles.keys().cloned().collect()
    }

    pub fn stop_task(&mut self, task_id: &str) {
        if let Some(mut handle) = self.handles.remove(task_id) {
            handle.stop.store(true, Ordering::SeqCst);
            if let Some(join) = handle.join.take() {
                let _ = join.join();
            }
        }
    }

    pub fn stop_all(&mut self) {
        let ids: Vec<String> = self.handles.keys().cloned().collect();
        for id in ids {
            self.stop_task(&id);
        }
    }
}

impl Drop for RealtimeWatcherSet {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// 统一入口：把监听事件喂给调度器，实时不可用时顺手落盘告警。
pub fn apply_watcher_event(
    scheduler: &mut TriggerScheduler,
    state_dir: &Path,
    task_id: &str,
    event: WatcherEvent,
    now_ms: u64,
) -> Result<Option<TriggerAlert>, String> {
    let alert = scheduler.on_watcher_event(task_id, event, now_ms);
    if let Some(TriggerAlert {
        task_id,
        kind: TriggerAlertKind::RealtimeUnavailable(reason),
    }) = &alert
    {
        record_realtime_unavailable(state_dir, task_id, reason, now_ms)?;
    }
    Ok(alert)
}
