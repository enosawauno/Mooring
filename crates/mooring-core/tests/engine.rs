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
use mooring_core::{
    Entry, EventPoll, EventSource, Goal, Interval, Intent, MountEntry, MountOutcome, Platform,
    Policy, ProbeOutcome, State, SystemEvent, TargetId, Timeline, UnmountOutcome, UserAction,
};

/// 假平台。挂载状态自己记，`list_mounts` 按它回答——这样状态机那条「卷在不在」的路
/// 也走真的。
struct Fake {
    mountpoint: PathBuf,
    mounted: AtomicBool,
    probes: AtomicUsize,
    probe_delay: Duration,
}

impl Fake {
    fn new(mountpoint: &str, probe_delay: Duration) -> Self {
        Fake {
            mountpoint: PathBuf::from(mountpoint),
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
        fn timeline(&self, id: TargetId, what: Timeline) {
            self.0.lock().unwrap().push(format!("{id:?} {what:?}"));
        }
        fn warn(&self, id: TargetId, reason: &str) {
            self.0.lock().unwrap().push(format!("{id:?} warn {reason}"));
        }
        fn intent(&self, id: TargetId, intent: Intent) {
            self.0.lock().unwrap().push(format!("{id:?} {intent:?}"));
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
    assert!(seen.iter().any(|line| line.contains("Recovered")), "{seen:?}");
    assert!(seen.iter().any(|line| line.contains("Unmounted")), "{seen:?}");
}

// ── 两个假平台的包装 ──────────────────────────────────────────────────
//
// `Engine::start` 拿走一个平台对象，而这两个用例要同时从外面看计数。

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
