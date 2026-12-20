//! 契约测试：`Platform` 的形状与几条不能含糊的语义。
//!
//! 用假实现跑，不碰真挂载。这里锁的不是算法，是**接口不许撒谎**的那几处：
//! 超时由调用方给、「读不到」不等于「没有」、「已不在」算卸载成功、
//! 没有事件源要报关闭而不是永远等下去。

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use mooring_core::{
    Capacity, EventPoll, EventSource, MountEntry, MountOutcome, Platform, ProbeOutcome, Target,
    UnmountOutcome, WatchEvent,
};
use mooring_core::platform::timeout;

struct FakePlatform {
    sealed: Mutex<Vec<(&'static str, Duration)>>,
    mounts: Option<Vec<MountEntry>>,
    events: Mutex<VecDeque<EventPoll>>,
}

impl FakePlatform {
    fn new(mounts: Option<Vec<MountEntry>>) -> Self {
        FakePlatform {
            sealed: Mutex::new(Vec::new()),
            mounts,
            events: Mutex::new(VecDeque::new()),
        }
    }

    fn with_events(mounts: Option<Vec<MountEntry>>, events: Vec<EventPoll>) -> Self {
        FakePlatform {
            sealed: Mutex::new(Vec::new()),
            mounts,
            events: Mutex::new(events.into()),
        }
    }

    fn calls(&self) -> Vec<(&'static str, Duration)> {
        self.sealed.lock().unwrap().clone()
    }
}

struct FakeSource {
    events: Mutex<VecDeque<EventPoll>>,
    closed: Mutex<bool>,
}

impl EventSource for FakeSource {
    fn poll(&self, _wait: Duration) -> EventPoll {
        if *self.closed.lock().unwrap() {
            return EventPoll::Closed;
        }
        match self.events.lock().unwrap().pop_front() {
            Some(poll) => {
                if poll == EventPoll::Closed {
                    *self.closed.lock().unwrap() = true;
                }
                poll
            }
            // 队列空了就按「没有事件源」处理，绝不返回 Idle 让调用方以为还能等。
            None => {
                *self.closed.lock().unwrap() = true;
                EventPoll::Closed
            }
        }
    }
}

impl Platform for FakePlatform {
    fn probe(&self, _target: &Target<'_>, timeout: Duration) -> ProbeOutcome {
        self.sealed.lock().unwrap().push(("probe", timeout));
        ProbeOutcome::Ok
    }

    fn mount(&self, _target: &Target<'_>, timeout: Duration) -> MountOutcome {
        self.sealed.lock().unwrap().push(("mount", timeout));
        MountOutcome::Ok
    }

    fn unmount(&self, _mountpoint: &Path, timeout: Duration) -> UnmountOutcome {
        self.sealed.lock().unwrap().push(("unmount", timeout));
        UnmountOutcome::AlreadyGone
    }

    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        self.mounts.clone()
    }

    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(FakeSource {
            events: Mutex::new(self.events.lock().unwrap().clone()),
            closed: Mutex::new(false),
        })
    }
}

fn target<'a>(host: &'a str, share: &'a str, username: &'a str, mp: &'a Path) -> Target<'a> {
    Target { host, share, username, mountpoint: mp }
}

#[test]
fn caller_decides_every_timeout() {
    let platform = FakePlatform::new(None);
    let mp = Path::new("/Volumes/media");
    let t = target("nas", "media", "me", mp);

    platform.probe(&t, timeout::PROBE);
    platform.mount(&t, timeout::MOUNT);
    platform.unmount(mp, timeout::UNMOUNT);

    assert_eq!(
        platform.calls(),
        vec![
            ("probe", timeout::PROBE),
            ("mount", timeout::MOUNT),
            ("unmount", timeout::UNMOUNT),
        ]
    );
    assert_eq!(timeout::PROBE, Duration::from_secs(3));
}

#[test]
fn trait_is_object_safe_for_injection() {
    let boxed: Box<dyn Platform> = Box::new(FakePlatform::new(None));
    assert_eq!(boxed.list_mounts(), None);
}

#[test]
fn unreadable_table_is_not_an_empty_one() {
    let unreadable = FakePlatform::new(None);
    let empty = FakePlatform::new(Some(Vec::new()));

    assert_eq!(unreadable.list_mounts(), None);
    assert_eq!(empty.list_mounts(), Some(Vec::new()));
    assert_ne!(unreadable.list_mounts(), Some(Vec::new()));
}

#[test]
fn already_gone_counts_as_unmounted() {
    assert!(UnmountOutcome::Ok.is_success());
    assert!(UnmountOutcome::AlreadyGone.is_success());
    assert!(!UnmountOutcome::Timeout.is_success());
    assert!(!UnmountOutcome::Failed.is_success());
}

#[test]
fn silence_is_not_the_same_as_no_source() {
    let platform = FakePlatform::with_events(
        None,
        vec![
            EventPoll::Idle,
            EventPoll::Event(WatchEvent::NetworkChanged),
            EventPoll::Closed,
        ],
    );
    let source = platform.watch();

    assert_eq!(source.poll(Duration::from_secs(1)), EventPoll::Idle);
    assert_eq!(
        source.poll(Duration::from_secs(1)),
        EventPoll::Event(WatchEvent::NetworkChanged)
    );
    assert_eq!(source.poll(Duration::from_secs(1)), EventPoll::Closed);
    // 关闭之后必须一直是 Closed：调用方据此退化为纯轮询，不能再被吊着等。
    assert_eq!(source.poll(Duration::from_secs(1)), EventPoll::Closed);
}

#[test]
fn drained_source_closes_instead_of_idling_forever() {
    let platform = FakePlatform::with_events(None, Vec::new());
    let source = platform.watch();
    assert_eq!(source.poll(Duration::from_secs(1)), EventPoll::Closed);
}

/// 容量是「有就带、没有就没有」。
///
/// 三条一起锁：表里有这条且带容量就返回它；同样的路径但没带容量必须返回 `None`；
/// 表里根本没有这条也返回 `None`。中间那条最要紧——退回 0 会被界面画成一个空环。
#[test]
fn capacity_is_none_when_the_entry_does_not_carry_one() {
    let mp = Path::new("/Volumes/example");
    let full = vec![MountEntry {
        mountpoint: mp.into(),
        source: "//nas/example".into(),
        fs_type: "smbfs".into(),
        capacity: Some(Capacity {
            total: 9_000,
            free: 1_500,
        }),
    }];
    assert_eq!(
        mooring_core::platform::capacity_at(&full, mp),
        Some(Capacity {
            total: 9_000,
            free: 1_500
        })
    );

    let bare = vec![MountEntry {
        capacity: None,
        ..full[0].clone()
    }];
    assert_eq!(mooring_core::platform::capacity_at(&bare, mp), None);
    assert_eq!(mooring_core::platform::capacity_at(&[], mp), None);
}

/// 认出挂载表条目指向哪台服务器上的哪个共享。
///
/// 两端的 `source` 写法不同：macOS 是 `//user@host:445/编码名`，Windows 是 `\\host\share`。
/// 认不出来就只能逐字比字符串，而共享名里带空格时那是比不上的——所以这条用带空格的假名。
#[test]
fn a_mount_entry_names_its_remote_share() {
    let mac = MountEntry {
        mountpoint: "/Volumes/media pool".into(),
        source: "//nas.lan:445/media%20pool".into(),
        fs_type: "smbfs".into(),
        capacity: None,
    };
    assert_eq!(
        mooring_core::platform::remote_of(&mac),
        Some(("nas.lan".to_string(), "media pool".to_string()))
    );

    let win = MountEntry {
        mountpoint: "Z:".into(),
        source: r"\\nas\media".into(),
        fs_type: "smb".into(),
        capacity: None,
    };
    assert_eq!(
        mooring_core::platform::remote_of(&win),
        Some(("nas".to_string(), "media".to_string()))
    );

    let local = MountEntry {
        mountpoint: "/".into(),
        source: "/dev/disk1s1".into(),
        fs_type: "apfs".into(),
        capacity: None,
    };
    assert_eq!(mooring_core::platform::remote_of(&local), None);
}

/// 「同一个共享挂在别处」要认出来，而「同一台服务器上的另一个共享」不算。
#[test]
fn elsewhere_only_matches_the_same_share() {
    let mounts = vec![
        MountEntry {
            mountpoint: "/Volumes/media pool".into(),
            source: "//nas.lan:445/media%20pool".into(),
            fs_type: "smbfs".into(),
            capacity: None,
        },
        MountEntry {
            mountpoint: "/Volumes/backup".into(),
            source: "//nas.lan/backup".into(),
            fs_type: "smbfs".into(),
            capacity: None,
        },
    ];
    let own = Path::new("/Users/someone/mountmate/media pool");

    assert_eq!(
        mooring_core::platform::elsewhere(&mounts, "nas.lan", "media pool", own),
        Some(Path::new("/Volumes/media pool").to_path_buf()),
        "同名共享挂在别处要认出来"
    );
    assert_eq!(
        mooring_core::platform::elsewhere(&mounts, "nas.lan", "backup", Path::new("/Volumes/backup")),
        None,
        "挂在自己的挂载点上不算冲突"
    );
    assert_eq!(
        mooring_core::platform::elsewhere(&mounts, "nas.lan", "music", own),
        None,
        "同服务器上的别的共享与这个目标无关"
    );
}

/// 没有目录事件源的平台必须显式报错，不能返回一个永远关闭的源假装能监听。
#[test]
fn a_platform_without_directory_watching_reports_an_error() {
    let platform = FakePlatform::new(None);
    let result = platform.watch_directory(Path::new("/tmp"));
    assert!(
        result.is_err(),
        "默认实现必须返回错误，不能悄悄降级成轮询"
    );
}
