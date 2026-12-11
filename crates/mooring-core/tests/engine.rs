//! 执行层：真线程、真通道，假平台。
//!
//! 这里验的不是判定，而是接线：指令能不能变成线程、结果能不能回到调度器、一个慢主机
//! 会不会把另一个堵住。判定本身在 `scheduler.rs` 里逐格测过，这里不重复。
//!
//! 时间用真时钟，所以只等必要的那些毫秒：一轮巡检在本地是微秒级，等的是线程调度。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use mooring_core::engine::{Engine, Recorder, Silent};
use mooring_core::store::{FileRecorder, Intents};
use mooring_core::{
    Capacity, Entry, EventPoll, EventSource, Goal, Interval, Intent, MountEntry, MountOutcome,
    Platform, Policy, ProbeOutcome, State, SystemEvent, TargetId, Timeline, UnmountOutcome,
    UserAction, WatchEvent,
};

/// 假平台。挂载状态自己记，`list_mounts` 按它回答——这样状态机那条「卷在不在」的路
/// 也走真的。
struct Fake {
    mountpoint: PathBuf,
    capacity: Option<Capacity>,
    mounted: AtomicBool,
    probes: AtomicUsize,
    probe_delay: Duration,
}

impl Fake {
    fn new(mountpoint: &str, probe_delay: Duration) -> Self {
        Fake {
            mountpoint: PathBuf::from(mountpoint),
            capacity: None,
            mounted: AtomicBool::new(false),
            probes: AtomicUsize::new(0),
            probe_delay,
        }
    }

    fn probes(&self) -> usize {
        self.probes.load(Ordering::SeqCst)
    }
}

impl Platform for Fake {
    fn probe(&self, _target: &mooring_core::Target<'_>, _timeout: Duration) -> ProbeOutcome {
        self.probes.fetch_add(1, Ordering::SeqCst);
        if !self.probe_delay.is_zero() {
            thread::sleep(self.probe_delay);
        }
        ProbeOutcome::Ok
    }

    fn mount(&self, _target: &mooring_core::Target<'_>, _timeout: Duration) -> MountOutcome {
        self.mounted.store(true, Ordering::SeqCst);
        MountOutcome::Ok
    }

    fn unmount(&self, _mountpoint: &std::path::Path, _timeout: Duration) -> UnmountOutcome {
        self.mounted.store(false, Ordering::SeqCst);
        UnmountOutcome::Ok
    }

    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        if self.mounted.load(Ordering::SeqCst) {
            Some(vec![MountEntry {
                mountpoint: self.mountpoint.clone(),
                source: r"\\nas\media".to_string(),
                fs_type: "smb".to_string(),
                capacity: self.capacity,
            }])
        } else {
            Some(Vec::new())
        }
    }

    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(NoEvents)
    }
}

struct NoEvents;

impl EventSource for NoEvents {
    fn poll(&self, _wait: Duration) -> EventPoll {
        EventPoll::Closed
    }
}

fn goal(host: &str, mountpoint: &str) -> Goal {
    Goal {
        host: host.to_string(),
        share: "media".to_string(),
        username: "someone".to_string(),
        mountpoint: PathBuf::from(mountpoint),
    }
}

/// 等到条件成立，或者等到超时。判据是快照，不看内部状态。
fn wait_until<P: Platform + 'static>(
    engine: &Engine<P>,
    limit: Duration,
    mut done: impl FnMut(&[Entry]) -> bool,
) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done(&engine.snapshot()) {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    done(&engine.snapshot())
}

#[test]
fn a_target_walks_from_nothing_to_moored() {
    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    let engine = Engine::start(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );

    assert!(
        wait_until(&engine, Duration::from_secs(2), |entries| {
            entries[0].state == State::Moored
        }),
        "两秒内应当走到已挂载，实际 {:?}",
        engine.snapshot()
    );
    assert!(fake.mounted.load(Ordering::SeqCst), "假平台的卷应当已挂上");
    assert!(fake.probes() >= 2, "挂完必须再探一次才算数");
}

#[test]
fn a_slow_host_does_not_block_another_one() {
    let slow = Arc::new(Fake::new("/mnt/slow", Duration::from_millis(400)));
    let quick = Arc::new(Fake::new("/mnt/quick", Duration::ZERO));
    let engine = Engine::start(
        Two(Arc::clone(&slow), Arc::clone(&quick)),
        vec![goal("slow-nas", "/mnt/slow"), goal("quick-nas", "/mnt/quick")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );

    // 慢的那台还在探，快的必须已经挂上了。
    assert!(
        wait_until(&engine, Duration::from_millis(300), |entries| {
            entries[1].state == State::Moored && entries[0].state != State::Moored
        }),
        "快的不该被慢的挡住，实际 {:?}",
        engine.snapshot()
    );
    assert!(wait_until(&engine, Duration::from_secs(2), |entries| {
        entries[0].state == State::Moored
    }));
}

#[test]
fn a_user_unmount_stops_the_probing() {
    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    let engine = Engine::start(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );
    assert!(wait_until(&engine, Duration::from_secs(2), |entries| {
        entries[0].state == State::Moored
    }));

    engine.user(TargetId(0), UserAction::Unmount);
    assert!(wait_until(&engine, Duration::from_millis(500), |entries| {
        entries[0].state == State::Unmoored
    }));

    // 解缆之后不许再建会话：等一会儿，探针计数不该再涨。
    let before = fake.probes();
    thread::sleep(Duration::from_millis(150));
    assert_eq!(fake.probes(), before, "解缆之后仍在探");
}

#[test]
fn a_network_change_triggers_an_immediate_probe() {
    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    let engine = Engine::start(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs30),
        Arc::new(Silent),
    );
    assert!(wait_until(&engine, Duration::from_secs(2), |entries| {
        entries[0].state == State::Moored
    }));

    let before = fake.probes();
    engine.system(SystemEvent::NetworkChanged);
    // 基础间隔三十秒，等不到下一轮；这里靠的只能是「立刻探」。
    assert!(
        wait_until(&engine, Duration::from_millis(500), |_| fake
            .probes()
            > before),
        "网络变了应当立刻探一次"
    );
}

#[test]
fn the_recorder_hears_about_intent_and_timeline() {
    #[derive(Default)]
    struct Log(Mutex<Vec<String>>);

    impl Recorder for Log {
        fn timeline(&self, goal: &Goal, what: Timeline) {
            self.0.lock().unwrap().push(format!("{} {what:?}", goal.share));
        }
        fn warn(&self, goal: &Goal, reason: &str) {
            self.0
                .lock()
                .unwrap()
                .push(format!("{} warn {reason}", goal.share));
        }
        fn intent(&self, goal: &Goal, intent: Intent) {
            self.0
                .lock()
                .unwrap()
                .push(format!("{} {intent:?}", goal.share));
        }
    }

    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    let log = Arc::new(Log::default());
    let engine = Engine::start(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15),
        Arc::clone(&log) as Arc<dyn Recorder>,
    );
    assert!(wait_until(&engine, Duration::from_secs(2), |entries| {
        entries[0].state == State::Moored
    }));
    engine.user(TargetId(0), UserAction::Unmount);
    assert!(wait_until(&engine, Duration::from_millis(500), |entries| {
        entries[0].state == State::Unmoored
    }));
    thread::sleep(Duration::from_millis(50));

    let seen = log.0.lock().unwrap().clone();
    // 这个目标启动时就健康、一次也没掉过：记账器不该收到「恢复」。真掉过的情形由
    // `one_recovery_is_written_once` 在判定层锁住。
    assert!(
        !seen.iter().any(|line| line.contains("Recovered")),
        "没掉过就不该记恢复，实际：{seen:?}"
    );
    assert!(seen.iter().any(|line| line.contains("Unmounted")), "{seen:?}");
}

/// 重启之后不许把用户弹出的卷挂回来。
///
/// 这是整条落盘链路的验收：点一次解缆 → 意图写到磁盘 → 进程结束 → 新进程读回来 →
/// 那个目标不参与巡检、一次探针都不发。
#[test]
fn a_restart_does_not_resurrect_an_unmounted_share() {
    let dir = std::env::temp_dir().join(format!(
        "mooring-engine-restart-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");

    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    {
        let recorder: Arc<dyn Recorder> = Arc::new(FileRecorder::open(&dir));
        let engine = Engine::start(
            Shared(Arc::clone(&fake)),
            vec![goal("nas", "/mnt/media")],
            Policy::new(Interval::Secs15),
            recorder,
        );
        assert!(wait_until(&engine, Duration::from_secs(2), |entries| {
            entries[0].state == State::Moored
        }));
        engine.user(TargetId(0), UserAction::Unmount);
        assert!(wait_until(&engine, Duration::from_millis(500), |entries| {
            entries[0].state == State::Unmoored
        }));
        // 意图是异步写的，等它落到磁盘上再「退出进程」。
        let path = dir.join("intent.tsv");
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if std::fs::read_to_string(&path)
                .map(|text| text.contains("unmounted"))
                .unwrap_or(false)
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    // 进程结束，卷还挂着（用户只是解缆，没有卸载）。
    let intents = Intents::load(&dir);
    assert_eq!(intents.of(&goal("nas", "/mnt/media")), Intent::Unmounted);

    let after = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    after.mounted.store(true, Ordering::SeqCst);
    let engine = Engine::start_restored(
        Shared(Arc::clone(&after)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
        &intents,
    );
    thread::sleep(Duration::from_millis(100));

    let snapshot = engine.snapshot();
    assert_eq!(snapshot[0].state, State::Unmoored, "解缆的目标重启后不该复活");
    assert_eq!(after.probes(), 0, "解缆的目标一次探针都不该发");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 表里报真实路径、配置里写软链那一条时，不能判成「没挂」。
///
/// 这条缺陷真发生过：调度器自己写了一遍 `==` 比较，绕过了平台层那条「只解父目录」的规则。
/// 后果很具体——挂着的卷被判成没挂，于是去挂一个已经挂着的挂载点，平台返回「挂载点非空」，
/// 目标直接进卡住。原有三十多个用例全绿，因为假平台给的都是同一个字符串。
#[cfg(unix)]
#[test]
fn a_symlinked_mountpoint_is_still_recognised() {
    let root = std::env::temp_dir().join(format!("mooring-engine-link-{}", std::process::id()));
    let real = root.join("real");
    let link = root.join("link");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&real).expect("建目录");
    std::os::unix::fs::symlink(&real, &link).expect("建软链");
    let canonical = std::fs::canonicalize(&real).expect("解真实路径");

    // 平台看到的挂载点在真实路径下；配置里写的是软链那一条。
    let reported = canonical.join("share");
    let configured = link.join("share");
    let fake = Fixed {
        mountpoint: reported,
        mounted: AtomicBool::new(true),
    };
    let engine = Engine::start(
        fake,
        vec![goal("nas", &configured.to_string_lossy())],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );

    assert!(
        wait_until(&engine, Duration::from_secs(2), |entries| {
            entries[0].state == State::Moored
        }),
        "经软链写的挂载点要能对上表里的真实路径，实际 {:?}",
        engine.snapshot()
    );
    assert!(engine.snapshot()[0].mounted, "应当认作挂着");

    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_dir_all(&root);
}

/// 表里固定报一条挂载，挂载与卸载都记账。
///
/// 唯一的用处是下面那条软链用例（只在 unix 上跑），所以跟着它一起门控：
/// 另一端留着这个替身只会变成死代码。
#[cfg(unix)]
struct Fixed {
    mountpoint: PathBuf,
    mounted: AtomicBool,
}

#[cfg(unix)]
impl Platform for Fixed {
    fn probe(&self, _target: &mooring_core::Target<'_>, _timeout: Duration) -> ProbeOutcome {
        ProbeOutcome::Ok
    }
    fn mount(&self, _target: &mooring_core::Target<'_>, _timeout: Duration) -> MountOutcome {
        // 判错了就会走到这里：真机上「挂载点非空」，目标立刻卡住。
        MountOutcome::MountpointDirty
    }
    fn unmount(&self, _mountpoint: &std::path::Path, _timeout: Duration) -> UnmountOutcome {
        UnmountOutcome::Ok
    }
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        if self.mounted.load(Ordering::SeqCst) {
            Some(vec![MountEntry {
                mountpoint: self.mountpoint.clone(),
                source: r"\\nas\media".to_string(),
                fs_type: "smbfs".to_string(),
                capacity: None,
            }])
        } else {
            Some(Vec::new())
        }
    }
    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(NoEvents)
    }
}

// ── 两个假平台的包装 ──────────────────────────────────────────────────
//
// `Engine::start` 拿走一个平台对象，而这两个用例要同时从外面看计数。

/// 平台报「网络变了」，引擎得立刻重探，而不是等满一个巡检周期。
///
/// 这是事件源唯一的价值所在：没有它，一次插拔网线要等十几秒才被注意到。
#[test]
fn a_network_change_from_the_event_source_probes_right_away() {
    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    fake.mounted.store(true, Ordering::SeqCst);

    // 留在作用域里：`Drop` 会停掉守望线程，提前丢掉就测不到它了。
    let _engine = Engine::start(
        Watched(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );

    // 巡检周期是 15 秒，事件在几十毫秒内到。两秒内还没探第二次，就说明事件没被消费。
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && fake.probes() < 2 {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        fake.probes() >= 2,
        "事件到了应当立刻重探；实际只探了 {} 次，说明守望线程没把事件送进来",
        fake.probes()
    );
}

/// 包装：除事件源外与原假平台一致。
struct Watched(Arc<Fake>);

impl Platform for Watched {
    fn probe(&self, target: &mooring_core::Target<'_>, timeout: Duration) -> ProbeOutcome {
        self.0.probe(target, timeout)
    }
    fn mount(&self, target: &mooring_core::Target<'_>, timeout: Duration) -> MountOutcome {
        self.0.mount(target, timeout)
    }
    fn unmount(&self, mountpoint: &std::path::Path, timeout: Duration) -> UnmountOutcome {
        self.0.unmount(mountpoint, timeout)
    }
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        self.0.list_mounts()
    }
    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(OneEvent(AtomicBool::new(false)))
    }
}

/// 只报一次「网络变了」，之后如实等着。
///
/// 每次 `poll` 都要真的等一会儿：一个立刻返回 `Idle` 的实现会让守望线程空转，
/// 那种行为在真实现里不存在。
struct OneEvent(AtomicBool);

impl EventSource for OneEvent {
    fn poll(&self, wait: Duration) -> EventPoll {
        if !self.0.swap(true, Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(20));
            return EventPoll::Event(WatchEvent::NetworkChanged);
        }
        thread::sleep(wait);
        EventPoll::Idle
    }
}

struct Shared(Arc<Fake>);

impl Platform for Shared {
    fn probe(&self, target: &mooring_core::Target<'_>, timeout: Duration) -> ProbeOutcome {
        self.0.probe(target, timeout)
    }
    fn mount(&self, target: &mooring_core::Target<'_>, timeout: Duration) -> MountOutcome {
        self.0.mount(target, timeout)
    }
    fn unmount(&self, mountpoint: &std::path::Path, timeout: Duration) -> UnmountOutcome {
        self.0.unmount(mountpoint, timeout)
    }
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        self.0.list_mounts()
    }
    fn watch(&self) -> Box<dyn EventSource> {
        self.0.watch()
    }
}

struct Two(Arc<Fake>, Arc<Fake>);

impl Two {
    fn pick(&self, target: &mooring_core::Target<'_>) -> &Fake {
        if target.host.starts_with("slow") {
            &self.0
        } else {
            &self.1
        }
    }
}

impl Platform for Two {
    fn probe(&self, target: &mooring_core::Target<'_>, timeout: Duration) -> ProbeOutcome {
        self.pick(target).probe(target, timeout)
    }
    fn mount(&self, target: &mooring_core::Target<'_>, timeout: Duration) -> MountOutcome {
        self.pick(target).mount(target, timeout)
    }
    fn unmount(&self, mountpoint: &std::path::Path, timeout: Duration) -> UnmountOutcome {
        if mountpoint.to_string_lossy().contains("slow") {
            self.0.unmount(mountpoint, timeout)
        } else {
            self.1.unmount(mountpoint, timeout)
        }
    }
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        let mut all = self.0.list_mounts().unwrap_or_default();
        all.extend(self.1.list_mounts().unwrap_or_default());
        Some(all)
    }
    fn watch(&self) -> Box<dyn EventSource> {
        self.0.watch()
    }
}

// ── 换引擎不等于目标掉线 ──────────────────────────────────────────────

/// 改配置会重建引擎，但没改动的目标不该因此重来一遍。没有这一格，界面上会先闪一片红。
#[test]
fn a_rebuild_keeps_a_healthy_target_where_it_was() {
    let dir = std::env::temp_dir().join(format!("mooring-engine-rebuild-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let intents = Intents::load(&dir);

    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    fake.mounted.store(true, Ordering::SeqCst);
    let engine = Engine::start_with_prev(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        vec![Policy::new(Interval::Secs15)],
        Arc::new(Silent),
        &intents,
        |_| Some(State::Moored),
    );

    assert_eq!(
        engine.snapshot()[0].state,
        State::Moored,
        "换引擎之前是绿的，换完不该先退回脱缆"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `Snagged` 只有用户动作能离开。重建把它拖回巡检，等于替用户把「停手等人」改成了
/// 「继续自动试」——那条不变量在热重载这条路上也得成立。
#[test]
fn a_snagged_target_is_not_dragged_back_into_probing_by_a_rebuild() {
    let dir = std::env::temp_dir().join(format!("mooring-engine-snagged-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let intents = Intents::load(&dir);

    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    let engine = Engine::start_with_prev(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        vec![Policy::new(Interval::Secs15)],
        Arc::new(Silent),
        &intents,
        |_| Some(State::Snagged),
    );

    thread::sleep(Duration::from_millis(150));
    assert_eq!(engine.snapshot()[0].state, State::Snagged);
    assert_eq!(fake.probes(), 0, "卡住的目标不该被重建拉回自动重试");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 容量随表进快照，也随表一起消失。
///
/// 这一条锁的是「读不到就是没有」：挂载表空掉之后，槽位里不许留着上一次的容量，
/// 否则界面会拿一个旧数字继续画环，盘上后来发生的事就再没人知道。
#[test]
fn capacity_follows_the_mount_table() {
    let mut fake = Fake::new("/mnt/media", Duration::ZERO);
    fake.capacity = Some(Capacity {
        total: 4_000,
        free: 1_000,
    });
    let fake = Arc::new(fake);
    let engine = Engine::start(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );

    assert!(
        wait_until(&engine, Duration::from_secs(2), |entries| {
            entries[0].capacity == Some(Capacity { total: 4_000, free: 1_000 })
        }),
        "挂上之后容量应当出现在快照里，实际 {:?}",
        engine.snapshot()
    );

    engine.user(TargetId(0), UserAction::Unmount);
    assert!(
        wait_until(&engine, Duration::from_millis(800), |entries| {
            entries[0].capacity.is_none()
        }),
        "卸载之后表里没有这条，容量必须跟着消失，实际 {:?}",
        engine.snapshot()
    );
}

// ── 开窗重检与手动挂载 ──────────────────────────────────────────────

/// 重检必须真的建一次会话，而不是拿十秒内的缓存结论糊弄：
/// 用户打开窗口要的是「此刻怎么样」，不是「刚才怎么样」。
#[test]
fn a_recheck_probes_again_right_away() {
    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    let engine = Engine::start(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );
    assert!(wait_until(&engine, Duration::from_secs(2), |entries| {
        entries[0].state == State::Moored
    }));

    let before = fake.probes();
    engine.recheck_all();
    assert!(
        wait_until(&engine, Duration::from_secs(1), |_| fake.probes() > before),
        "重检之后应当立刻再探一次，实际探针数仍是 {before}"
    );
}

/// 手动模式：服务器在、卷不在，引擎也不得自己挂；用户点重试才进恢复作业。
#[test]
fn a_manual_target_never_mounts_without_the_user() {
    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    let engine = Engine::start(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15).manual(),
        Arc::new(Silent),
    );

    thread::sleep(Duration::from_millis(200));
    assert!(
        !fake.mounted.load(Ordering::SeqCst),
        "手动模式不该自己挂载"
    );
    assert_eq!(engine.snapshot()[0].state, State::Adrift);
    assert!(fake.probes() >= 1, "不挂不等于不探，状态仍要有人回答");

    engine.user(TargetId(0), UserAction::Retry);
    assert!(
        wait_until(&engine, Duration::from_secs(2), |_| fake
            .mounted
            .load(Ordering::SeqCst)),
        "用户点了重试之后应当挂上"
    );
}

/// 挂载清单必须跟着引擎看到的真实挂载表走：外部程序拿它当「现在挂没挂」，
/// 不能比引擎自己的判断更乐观。
#[test]
fn the_mount_list_tracks_what_the_engine_actually_sees() {
    let dir = std::env::temp_dir().join(format!("mooring-engine-mounts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    let recorder = Arc::new(FileRecorder::open(&dir));

    let fake = Arc::new(Fake::new("/mnt/media", Duration::ZERO));
    let engine = Engine::start(
        Shared(Arc::clone(&fake)),
        vec![goal("nas", "/mnt/media")],
        Policy::new(Interval::Secs15),
        recorder.clone(),
    );
    assert!(wait_until(&engine, Duration::from_secs(2), |entries| {
        entries[0].state == State::Moored
    }));

    let read = || std::fs::read_to_string(dir.join("mounts.json")).unwrap_or_default();
    let mut text = String::new();
    for _ in 0..100 {
        text = read();
        if text.contains("\"mounted\":true") {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(text.contains("\"share\":\"media\""), "{text}");
    assert!(text.contains("\"mounted\":true"), "挂上之后外部应当看到 true：{text}");

    engine.user(TargetId(0), UserAction::Unmount);
    assert!(wait_until(&engine, Duration::from_millis(500), |entries| {
        entries[0].state == State::Unmoored
    }));
    let mut text = String::new();
    for _ in 0..100 {
        text = read();
        if text.contains("\"mounted\":false") {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(text.contains("\"mounted\":false"), "解缆之后外部应当看到 false：{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 记录每次挂载的起跑时刻；挂载本身成功。
struct Paced {
    started: Mutex<Vec<Instant>>,
}

impl Platform for Paced {
    fn probe(&self, _target: &mooring_core::Target<'_>, _timeout: Duration) -> ProbeOutcome {
        ProbeOutcome::Ok
    }

    fn mount(&self, _target: &mooring_core::Target<'_>, _timeout: Duration) -> MountOutcome {
        if let Ok(mut log) = self.started.lock() {
            log.push(Instant::now());
        }
        MountOutcome::Ok
    }

    fn unmount(&self, _mountpoint: &std::path::Path, _timeout: Duration) -> UnmountOutcome {
        UnmountOutcome::Ok
    }

    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        Some(Vec::new())
    }

    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(NoEvents)
    }
}

/// 挂载永远超时、探针通的平台：模拟「系统挂载代理僵住」的现场。
struct Wedged {
    revives: Mutex<usize>,
}

impl Platform for Wedged {
    fn probe(&self, _target: &mooring_core::Target<'_>, _timeout: Duration) -> ProbeOutcome {
        ProbeOutcome::Ok
    }

    fn mount(&self, _target: &mooring_core::Target<'_>, _timeout: Duration) -> MountOutcome {
        MountOutcome::Timeout
    }

    fn unmount(&self, _mountpoint: &std::path::Path, _timeout: Duration) -> UnmountOutcome {
        UnmountOutcome::Ok
    }

    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        Some(Vec::new())
    }

    fn revive_mount_agent(&self) -> Option<String> {
        if let Ok(mut count) = self.revives.lock() {
            *count += 1;
        }
        Some("网络挂载代理没有响，已把它重启，下一轮重新挂".into())
    }

    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(NoEvents)
    }
}

/// 把 `Arc<平台>` 交给引擎，同时留一份给断言用。
struct Wrap<P>(Arc<P>);

impl<P: Platform + 'static> Platform for Wrap<P> {
    fn probe(&self, target: &mooring_core::Target<'_>, timeout: Duration) -> ProbeOutcome {
        self.0.probe(target, timeout)
    }
    fn mount(&self, target: &mooring_core::Target<'_>, timeout: Duration) -> MountOutcome {
        self.0.mount(target, timeout)
    }
    fn unmount(&self, mountpoint: &std::path::Path, timeout: Duration) -> UnmountOutcome {
        self.0.unmount(mountpoint, timeout)
    }
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        self.0.list_mounts()
    }
    fn revive_mount_agent(&self) -> Option<String> {
        self.0.revive_mount_agent()
    }
    fn watch(&self) -> Box<dyn EventSource> {
        self.0.watch()
    }
}

/// 开机时所有目标同时到点：挂载要错峰，不能一股脑砸下去。
///
/// 同时扑上去正是把系统挂载代理堵死的那个动作——堵住之后每一次都超时。
#[test]
fn mounts_start_staggered() {
    let paced = Arc::new(Paced {
        started: Mutex::new(Vec::new()),
    });
    let engine = Engine::start(
        Wrap(Arc::clone(&paced)),
        vec![goal("a-nas", "/mnt/a"), goal("b-nas", "/mnt/b")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );
    // 两枚挂载都发出去要 ~1.2 秒，留足余量。
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if paced.started.lock().map(|log| log.len()).unwrap_or(0) >= 2 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let log = paced.started.lock().expect("锁坏了");
    assert!(log.len() >= 2, "两枚都应当开始挂，实际 {:?}", log.len());
    let gap = log[1].duration_since(log[0]);
    assert!(
        gap >= Duration::from_millis(1000),
        "相邻两次挂载至少隔一秒，实际 {gap:?}"
    );
    drop(engine);
}

/// 连着两次挂载超时，就请平台去松开挂载代理；此后有冷却，不会反复动它。
#[test]
fn a_wedged_agent_is_revived_once() {
    let wedged = Arc::new(Wedged {
        revives: Mutex::new(0),
    });
    let engine = Engine::start(
        Wrap(Arc::clone(&wedged)),
        vec![goal("a-nas", "/mnt/a"), goal("b-nas", "/mnt/b")],
        Policy::new(Interval::Secs15),
        Arc::new(Silent),
    );
    // 两枚都超时 → 连续两次 → 触发一次自愈。给足错峰与退避的时间。
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if wedged.revives.lock().map(|n| *n).unwrap_or(0) >= 1 {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let revives = wedged.revives.lock().map(|n| *n).unwrap_or(0);
    assert_eq!(revives, 1, "应当只重启一次代理，实际 {revives}");
    drop(engine);
}
