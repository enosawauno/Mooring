//! 目录监听契约测试（macOS）。
//!
//! 验四件事：建立失败显式报错而不是给一个永远关闭的源；真实文件变更会被报成脏目录；
//! 监听目录消失会报 `Closed` 并锁死；`poll` 按给定等待上限回来、`Drop` 不挂住。
//! 标志位到三态的映射单独测，因为内核丢事件与根目录被移走没法稳定触发。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mooring_core::{DirEventSource, DirPoll};

#[cfg(target_os = "macos")]
use mooring_platform_mac::watch_directory::{
    classify_flags, watch_directory, EVENT_FLAG_KERNEL_DROPPED, EVENT_FLAG_MUST_SCAN_SUBDIRS,
    EVENT_FLAG_ROOT_CHANGED, EVENT_FLAG_USER_DROPPED,
};
#[cfg(target_os = "macos")]
use mooring_platform_mac::MacPlatform;
#[cfg(target_os = "macos")]
use mooring_core::Platform;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "mooring-watch-dir-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("建不了测试目录");
        // FSEvents 报的是解析过软链与 `/private` 前缀的真实路径；用同一份路径比。
        let path = fs::canonicalize(&path).expect("解不开测试目录");
        Scratch(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn fsevents_flags_map_to_the_three_outcomes() {
    let path = Path::new("/tmp/watch");
    assert_eq!(classify_flags(0, path), DirPoll::Dirty(path.to_path_buf()));
    assert_eq!(
        classify_flags(EVENT_FLAG_USER_DROPPED, path),
        DirPoll::Overflow
    );
    assert_eq!(
        classify_flags(EVENT_FLAG_KERNEL_DROPPED, path),
        DirPoll::Overflow
    );
    assert_eq!(
        classify_flags(EVENT_FLAG_MUST_SCAN_SUBDIRS, path),
        DirPoll::Overflow
    );
    assert_eq!(
        classify_flags(EVENT_FLAG_ROOT_CHANGED, path),
        DirPoll::Closed
    );
    // 根目录消失优先于溢出：这是永久状态，不能只报一次 Overflow 继续等。
    assert_eq!(
        classify_flags(EVENT_FLAG_ROOT_CHANGED | EVENT_FLAG_KERNEL_DROPPED, path),
        DirPoll::Closed
    );
}

#[cfg(target_os = "macos")]
#[test]
fn watching_a_missing_directory_reports_an_error_not_a_closed_source() {
    let scratch = Scratch::new("missing");
    let missing = scratch.path().join("nope");
    let err = match watch_directory(&missing) {
        Ok(_) => panic!("不存在的目录必须报错"),
        Err(err) => err,
    };
    assert!(
        err.to_string().contains("nope") || err.to_string().contains("目录"),
        "{err}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn an_idle_directory_returns_from_poll_within_the_requested_wait() {
    let scratch = Scratch::new("idle");
    let source = watch_directory(scratch.path()).expect("目录存在，应当能监听");
    let started = Instant::now();
    let polled = source.poll(Duration::from_millis(190));
    assert!(
        matches!(polled, DirPoll::Idle),
        "安静的目录应当报 Idle，实际 {polled:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "poll 必须在等待上限附近返回，实际 {:?}",
        started.elapsed()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn creating_a_file_reports_the_changed_directory() {
    let scratch = Scratch::new("create");
    let source = watch_directory(scratch.path()).expect("应当能监听");
    fs::write(scratch.path().join("a.txt"), b"hello").expect("写不了测试文件");

    let seen = collect_until(&*source, Duration::from_secs(5), |poll| {
        matches!(poll, DirPoll::Dirty(_))
    });
    match seen {
        Some(DirPoll::Dirty(path)) => {
            assert!(
                path.starts_with(scratch.path()) || scratch.path().starts_with(&path),
                "脏目录应落在监听目录上：{path:?}"
            );
        }
        other => panic!("创建文件后应当报脏目录，实际 {other:?}"),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_change_inside_a_subdirectory_is_reported_under_the_watched_root() {
    let scratch = Scratch::new("nested");
    let nested = scratch.path().join("docs").join("deep");
    fs::create_dir_all(&nested).expect("建不了子目录");
    let source = watch_directory(scratch.path()).expect("应当能监听");

    fs::write(nested.join("note.md"), b"x").expect("写不了测试文件");
    let seen = collect_until(&*source, Duration::from_secs(5), |poll| {
        matches!(poll, DirPoll::Dirty(_))
    });
    match seen {
        Some(DirPoll::Dirty(path)) => assert!(
            path.starts_with(scratch.path()),
            "子目录里的变更也必须落在监听根下：{path:?}"
        ),
        other => panic!("子目录内创建文件后应当报脏目录，实际 {other:?}"),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_rename_is_reported_as_changes() {
    let scratch = Scratch::new("rename");
    let from = scratch.path().join("old.txt");
    let to = scratch.path().join("new.txt");
    fs::write(&from, b"x").expect("写不了测试文件");
    let source = watch_directory(scratch.path()).expect("应当能监听");

    fs::rename(&from, &to).expect("重命名失败");
    let mut dirty = 0;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && dirty == 0 {
        match source.poll(Duration::from_millis(300)) {
            DirPoll::Dirty(path) => {
                assert!(path.starts_with(scratch.path()), "{path:?}");
                dirty += 1;
            }
            DirPoll::Closed => panic!("重命名不该关掉监听"),
            _ => {}
        }
    }
    assert!(dirty >= 1, "重命名后应当至少报一次脏目录");
}

#[cfg(target_os = "macos")]
#[test]
fn deleting_the_watched_directory_reports_closed_and_stays_closed() {
    let scratch = Scratch::new("deleted");
    let source = watch_directory(scratch.path()).expect("应当能监听");
    // 先确认监听活着，再删目录。
    assert!(
        !matches!(source.poll(Duration::from_millis(100)), DirPoll::Closed),
        "刚建立不该报关闭"
    );
    fs::remove_dir_all(scratch.path()).expect("删不掉测试目录");

    let closed = collect_until(&*source, Duration::from_secs(5), |poll| {
        matches!(poll, DirPoll::Closed)
    });
    assert!(
        matches!(closed, Some(DirPoll::Closed)),
        "监听目录被删后应当报 Closed，实际 {closed:?}"
    );
    // 关闭是锁死的：之后再问也还是 Closed，不会回光返照报 Idle。
    assert_eq!(source.poll(Duration::from_millis(50)), DirPoll::Closed);
}

#[cfg(target_os = "macos")]
#[test]
fn dropping_while_events_are_in_flight_does_not_crash() {
    let scratch = Scratch::new("flood");
    let source = watch_directory(scratch.path()).expect("应当能监听");
    for index in 0..30 {
        let _ = fs::write(scratch.path().join(format!("f{index}.txt")), b"x");
    }
    // 让系统把回调排进派发队列，再在回调可能尚未跑完时立刻 Drop：
    // Drop 里先用 dispatch_sync_f 排空队列再释放上下文，否则会踩到已释放的发送端。
    std::thread::sleep(Duration::from_millis(80));
    drop(source);
}

#[cfg(target_os = "macos")]
#[test]
fn dropping_the_watcher_does_not_hang() {
    let scratch = Scratch::new("drop");
    let source = watch_directory(scratch.path()).expect("应当能监听");
    let started = Instant::now();
    drop(source);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "Drop 不该挂住，实际 {:?}",
        started.elapsed()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn the_platform_hands_out_a_working_directory_watcher() {
    let scratch = Scratch::new("platform");
    let platform = MacPlatform::new();
    let source = platform
        .watch_directory(scratch.path())
        .expect("平台应当能监听目录");
    fs::write(scratch.path().join("x.txt"), b"x").expect("写不了测试文件");
    let seen = collect_until(&*source, Duration::from_secs(5), |poll| {
        matches!(poll, DirPoll::Dirty(_))
    });
    assert!(seen.is_some(), "平台交出的监听源应当能收到变更");
}

#[cfg(target_os = "macos")]
fn collect_until(
    source: &dyn DirEventSource,
    budget: Duration,
    mut hit: impl FnMut(&DirPoll) -> bool,
) -> Option<DirPoll> {
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline {
        let poll = source.poll(Duration::from_millis(250));
        if hit(&poll) {
            return Some(poll);
        }
    }
    None
}
