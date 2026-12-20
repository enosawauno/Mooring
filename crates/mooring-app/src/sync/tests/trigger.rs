use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

use mooring_cli::{parse, SyncTask};
use mooring_core::{DirEventSource, DirPoll, WatchError};

use super::persist::read_progress;
use super::trigger::{
    apply_watcher_event, record_realtime_unavailable, RealtimeWatcherSet, TriggerAlertKind,
    TriggerReason, TriggerScheduler, WatchFn, WatcherEvent, REALTIME_DEBOUNCE_MS,
};

fn task(id: &str, trigger: &str, interval: Option<u64>) -> SyncTask {
    let interval_part = match interval {
        Some(secs) => format!(r#","interval":{secs}"#),
        None => String::new(),
    };
    let text = format!(
        r#"{{"targets":[],"sync":{{"tasks":[{{
            "id":"{id}","source":"/src","backend":"smb","host":"nas","path":"p",
            "trigger":"{trigger}"{interval_part},
            "tree":[{{"path":"docs","included":true,"dir":true}}]
        }}]}}}}"#
    );
    parse(&text).expect("配置应当解析成功").sync.tasks.into_iter().next().expect("有一个任务")
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mooring-trigger-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

#[test]
fn manual_tasks_only_fire_when_asked_and_skip_while_running() {
    let tasks = vec![task("m", "manual", None)];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    assert!(scheduler.tick(0).is_empty());
    assert!(scheduler.tick(3_600_000).is_empty());

    let due = scheduler.manual("m").expect("手动应当触发");
    assert_eq!(due.reason, TriggerReason::Manual);
    assert!(scheduler.manual("m").is_none(), "在跑时再点应当跳过");
    assert!(scheduler.tick(0).is_empty());

    scheduler.finish("m");
    assert!(scheduler.manual("m").is_some());
    assert!(scheduler.manual("unknown").is_none());
}

#[test]
fn interval_runs_immediately_then_on_cadence_and_skips_while_running() {
    let tasks = vec![task("i", "interval", Some(60))];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    let first = scheduler.tick(0);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].reason, TriggerReason::Interval);
    assert!(scheduler.is_running("i"));
    scheduler.finish("i");

    assert!(scheduler.tick(59_999).is_empty());
    let second = scheduler.tick(60_000);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].reason, TriggerReason::Interval);

    // 上一轮还在跑：120 秒、180 秒两拍直接跳过，不排队，结束时也不补跑。
    assert!(scheduler.tick(120_000).is_empty());
    assert!(scheduler.tick(180_000).is_empty());
    scheduler.finish("i");
    assert!(scheduler.tick(190_000).is_empty(), "跳过的一拍不能攒到结束补跑");
    assert!(scheduler.tick(239_999).is_empty());
    let next = scheduler.tick(240_000);
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].task_id, "i");
}

#[test]
fn interval_after_a_long_stall_fires_once_and_resumes_on_grid() {
    let tasks = vec![task("i", "interval", Some(60))];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    assert_eq!(scheduler.tick(0).len(), 1);
    scheduler.finish("i");
    // 进程被挂了 150 秒：只补跑一次，不连开多轮。
    assert_eq!(scheduler.tick(150_000).len(), 1);
    scheduler.finish("i");
    assert!(scheduler.tick(179_999).is_empty());
    assert_eq!(scheduler.tick(180_000).len(), 1);
}

#[test]
fn realtime_debounces_bursts_into_one_trigger() {
    let tasks = vec![task("rt", "realtime", None)];
    let mut scheduler = TriggerScheduler::new(&tasks, 1_000, REALTIME_DEBOUNCE_MS);

    assert!(scheduler
        .on_watcher_event("rt", WatcherEvent::Dirty("/src/a".into()), 1_000)
        .is_none());
    assert!(scheduler.tick(5_999).is_empty());
    // 防抖窗口内又来一条：窗口重新计时，合并成一次。
    assert!(scheduler
        .on_watcher_event("rt", WatcherEvent::Dirty("/src/b".into()), 4_000)
        .is_none());
    assert!(scheduler.tick(8_999).is_empty());
    let due = scheduler.tick(9_000);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].reason, TriggerReason::Realtime);
    assert!(scheduler.tick(9_000).is_empty());
    assert!(scheduler.tick(20_000).is_empty(), "触发后脏标记应清掉");
}

#[test]
fn realtime_events_during_a_run_trigger_one_follow_up_after_it_finishes() {
    let tasks = vec![task("rt", "realtime", None)];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/x".into()), 0);
    assert_eq!(scheduler.tick(5_000).len(), 1);
    assert!(scheduler.is_running("rt"));

    // 上一轮还没跑完时又有变更：不并发开第二轮，但脏标记必须留着，
    // 否则上传期间改的文件不会进这一轮也不会再补，看起来就是「实时没反应」。
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/y".into()), 6_000);
    assert!(scheduler.tick(11_000).is_empty(), "在跑时不能并发开第二轮");
    assert!(scheduler.is_running("rt"));
    scheduler.finish("rt");
    let follow = scheduler.tick(12_000);
    assert_eq!(follow.len(), 1, "结束后的补跑必须发生");
    assert_eq!(follow[0].reason, TriggerReason::Realtime);
    assert!(scheduler.is_running("rt"));
    scheduler.finish("rt");
    assert!(scheduler.tick(30_000).is_empty(), "补跑完成后不能再重复触发");

    // 在跑期间的连续多条变更只合并成一轮补跑，按最后一条重算防抖。
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/a".into()), 40_000);
    assert_eq!(scheduler.tick(45_000).len(), 1);
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/b".into()), 46_000);
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/c".into()), 48_000);
    assert!(scheduler.tick(53_000).is_empty());
    scheduler.finish("rt");
    assert!(scheduler.tick(52_999).is_empty(), "按最后一次变更防抖");
    let follow = scheduler.tick(53_000);
    assert_eq!(follow.len(), 1);
    scheduler.finish("rt");
    assert!(scheduler.tick(90_000).is_empty());
}

#[test]
fn realtime_deferred_by_the_concurrency_limit_is_retried_not_lost() {
    let tasks = vec![task("rt", "realtime", None)];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/x".into()), 1_000);
    assert_eq!(scheduler.tick(6_000).len(), 1);

    // 并发额度被其他任务占满：worker 没开起来这一轮，实时变更必须恢复成待补跑。
    scheduler.abandon_start("rt", 6_000);
    assert!(!scheduler.is_running("rt"), "没启动就要释放运行标记");
    assert!(scheduler.tick(10_999).is_empty(), "重新按防抖窗口等一次");
    assert_eq!(scheduler.tick(11_000).len(), 1, "槽位空出后应重试");

    // 定时任务的跳拍语义不变：额度不足这一拍就跳过，不攒到下一拍。
    let tasks = vec![task("i", "interval", Some(60))];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    assert_eq!(scheduler.tick(0).len(), 1);
    scheduler.abandon_start("i", 0);
    assert!(!scheduler.is_running("i"));
    assert!(scheduler.tick(1_000).is_empty(), "跳过的定时拍不补跑");
    assert_eq!(scheduler.tick(60_000).len(), 1);
}

#[test]
fn a_pending_preview_holds_auto_triggers_until_confirmed_or_dismissed() {
    let tasks = vec![task("rt", "realtime", None), task("i", "interval", Some(60))];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    scheduler.hold_preview("rt");
    scheduler.hold_preview("i");

    // 预览未确认前，实时变更与定时节拍都不许自动开跑。
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/x".into()), 1_000);
    assert!(scheduler.tick(6_000).is_empty(), "预览期间不能自动触发实时任务");
    assert!(scheduler.tick(20_000).is_empty(), "预览一直未确认就一直拦住");
    assert!(scheduler.tick(0).is_empty(), "预览期间也不能触发定时任务");

    // 确认执行：放行并清掉预览期间攒的脏标记，由手动确认那轮覆盖，不再补跑旧事件。
    scheduler.release_preview("rt");
    scheduler.clear_pending("rt");
    assert!(scheduler.tick(20_000).is_empty(), "确认后不补跑预览期间的事件");
    assert!(scheduler.manual("rt").is_some(), "持有预览不能拦手动确认");
    scheduler.finish("rt");

    // 暂不执行：放行并丢弃预览期间攒的事件，之后新的变更照常触发。
    scheduler.hold_preview("rt");
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/y".into()), 21_000);
    scheduler.release_preview("rt");
    scheduler.clear_pending("rt");
    assert!(scheduler.tick(30_000).is_empty(), "暂不执行后不立刻补跑旧变更");
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/z".into()), 31_000);
    assert_eq!(scheduler.tick(36_000).len(), 1, "关闭预览后新变更仍应触发");

    // 定时任务预览期间错过的节拍不补跑，释放后按下一拍走。
    scheduler.release_preview("i");
    assert!(scheduler.tick(20_000).is_empty(), "预览期间跳过的定时节拍不补跑");
    assert_eq!(scheduler.tick(60_000).len(), 1);
}

#[test]
fn an_overflow_marks_the_whole_task_dirty() {
    let tasks = vec![task("rt", "realtime", None)];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    assert!(scheduler
        .on_watcher_event("rt", WatcherEvent::Overflow, 100)
        .is_none());
    assert!(scheduler.tick(5_099).is_empty());
    let due = scheduler.tick(5_100);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].task_id, "rt");
}

#[test]
fn a_rename_as_two_events_still_triggers_one_copy() {
    // 重命名按删除+新增处理：事件只标脏目录，两条事件合并成一次全量 copy。
    let tasks = vec![task("rt", "realtime", None)];
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/old.txt".into()), 0);
    scheduler.on_watcher_event("rt", WatcherEvent::Dirty("/src/new.txt".into()), 100);
    assert!(scheduler.tick(5_099).is_empty());
    assert_eq!(scheduler.tick(5_100).len(), 1);
    assert!(scheduler.tick(5_101).is_empty(), "整轮只触发一次");
}

#[test]
fn watcher_failure_marks_realtime_unavailable_once_and_disables_auto_trigger() {
    let tasks = vec![task("rt", "realtime", None)];
    let dir = scratch("unavailable");
    let mut scheduler = TriggerScheduler::new(&tasks, 0, REALTIME_DEBOUNCE_MS);

    let alert = apply_watcher_event(
        &mut scheduler,
        &dir,
        "rt",
        WatcherEvent::Closed("目录不存在".into()),
        100,
    )
    .expect("落盘应当成功")
    .expect("首次关闭要告警");
    match alert.kind {
        TriggerAlertKind::RealtimeUnavailable(reason) => assert!(reason.contains("目录不存在")),
    }
    assert_eq!(
        scheduler.realtime_unavailable_reason("rt"),
        Some("目录不存在")
    );

    assert!(scheduler
        .on_watcher_event("rt", WatcherEvent::Dirty("/src/a".into()), 200)
        .is_none());
    assert!(scheduler.tick(100_000).is_empty(), "停用后不能退化成轮询");
    assert!(
        scheduler
            .on_watcher_event("rt", WatcherEvent::Closed("again".into()), 300)
            .is_none(),
        "同一任务只告警一次"
    );
    assert!(scheduler.manual("rt").is_some(), "手动触发仍然可用");

    let progress = read_progress(&dir);
    let state = progress.get("rt").expect("有进度条目");
    assert_eq!(state.state, "realtime_unavailable");
    assert!(state.message.contains("目录不存在"));
    let timeline = std::fs::read_to_string(dir.join("timeline.jsonl")).unwrap();
    assert!(timeline.contains("sync: realtime_unavailable"), "{timeline}");

    // 改回定时后重新装载，不可用标记清除，按定时节拍走。
    let changed = vec![task("rt", "interval", Some(30))];
    scheduler.set_tasks(&changed, 1_000);
    assert_eq!(scheduler.realtime_unavailable_reason("rt"), None);
    assert_eq!(scheduler.tick(1_000).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn record_realtime_unavailable_survives_as_progress_and_timeline() {
    let dir = scratch("record");
    record_realtime_unavailable(&dir, "t", "监控流关闭", 42).expect("应当写得进去");
    let progress = read_progress(&dir);
    assert_eq!(progress.get("t").unwrap().state, "realtime_unavailable");
    let timeline = std::fs::read_to_string(dir.join("timeline.jsonl")).unwrap();
    assert!(timeline.contains("监控流关闭"), "{timeline}");
    let _ = std::fs::remove_dir_all(&dir);
}

struct FakeSource {
    rx: Receiver<DirPoll>,
}

impl DirEventSource for FakeSource {
    fn poll(&self, wait: Duration) -> DirPoll {
        match self.rx.recv_timeout(wait.min(Duration::from_millis(50))) {
            Ok(poll) => poll,
            Err(_) => DirPoll::Idle,
        }
    }
}

#[test]
fn a_watcher_that_fails_to_start_reports_closed_and_stops() {
    let tasks = vec![task("rt", "realtime", None), task("manual", "manual", None)];
    let watch: WatchFn = Arc::new(|_| Err(WatchError("打不开目录".to_string())));
    let (set, rx) = RealtimeWatcherSet::start(&tasks, watch);
    assert_eq!(set.watched_tasks(), vec!["rt".to_string()]);
    let (id, event) = rx.recv_timeout(Duration::from_secs(2)).expect("应有事件");
    assert_eq!(id, "rt");
    match event {
        WatcherEvent::Closed(reason) => assert!(reason.contains("打不开目录")),
        other => panic!("启动失败应报 Closed，实际 {other:?}"),
    }
    drop(set);
}

#[test]
fn a_live_watcher_forwards_dirty_then_closed_and_can_be_stopped() {
    let tasks = vec![task("rt", "realtime", None)];
    let watch: WatchFn = Arc::new(move |_| {
        let (tx, rx) = channel();
        tx.send(DirPoll::Dirty(Path::new("/src/a").to_path_buf()))
            .unwrap();
        tx.send(DirPoll::Closed).unwrap();
        Ok(Box::new(FakeSource { rx }))
    });
    let (mut set, rx) = RealtimeWatcherSet::start(&tasks, watch);
    let (_, first) = rx.recv_timeout(Duration::from_secs(2)).expect("脏事件");
    assert!(matches!(first, WatcherEvent::Dirty(_)));
    let (_, second) = rx.recv_timeout(Duration::from_secs(2)).expect("关闭事件");
    assert!(matches!(second, WatcherEvent::Closed(_)));
    set.stop_all();
    assert!(set.watched_tasks().is_empty());
}
