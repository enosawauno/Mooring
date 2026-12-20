//! 目录监听契约测试（Windows）。
//!
//! 验与 macOS 端同样的四件事：建立失败显式报错、真实文件变更报脏目录、监听目录消失报
//! `Closed` 并锁死、`poll` 按等待上限回来且 `Drop` 不挂住。
//! 缓冲区解析是纯函数，单独测溢出与非 ASCII 文件名。

/// 解析 `ReadDirectoryChangesW` 缓冲区的纯逻辑；路径分隔符按 Windows 语义，只在 Windows 上跑。
#[cfg(windows)]
#[test]
fn notify_records_map_to_dirty_parent_directories() {
    use mooring_core::DirPoll;

    let root = std::path::Path::new("C:\\watch");
    let record = |action: u32, name: &str| -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0u32.to_ne_bytes());
        bytes.extend_from_slice(&action.to_ne_bytes());
        bytes.extend_from_slice(&((units.len() * 2) as u32).to_ne_bytes());
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    };

    let single = record(mooring_platform_win::watch_directory::ACTION_ADDED, "a.txt");
    assert_eq!(
        mooring_platform_win::watch_directory::parse_notify_buffer(&single, root),
        vec![DirPoll::Dirty(std::path::PathBuf::from("C:\\watch"))]
    );

    let nested = record(
        mooring_platform_win::watch_directory::ACTION_MODIFIED,
        "docs\\note.md",
    );
    assert_eq!(
        mooring_platform_win::watch_directory::parse_notify_buffer(&nested, root),
        vec![DirPoll::Dirty(std::path::PathBuf::from("C:\\watch\\docs"))]
    );

    // 两条记录连在一起：第一条的 NextEntryOffset 指向第二条。
    let mut first = record(mooring_platform_win::watch_directory::ACTION_RENAMED_OLD_NAME, "旧.txt");
    let second = record(
        mooring_platform_win::watch_directory::ACTION_RENAMED_NEW_NAME,
        "新.txt",
    );
    let first_len = first.len() as u32;
    first[0..4].copy_from_slice(&first_len.to_ne_bytes());
    first.extend_from_slice(&second);
    assert_eq!(
        mooring_platform_win::watch_directory::parse_notify_buffer(&first, root),
        vec![DirPoll::Dirty(std::path::PathBuf::from("C:\\watch"))],
        "重命名的旧名与新名报同一个目录时只出一条"
    );

    // 空文件名（根目录自身）落到根上，不能产生空路径。
    let root_itself = record(
        mooring_platform_win::watch_directory::ACTION_MODIFIED,
        "",
    );
    assert_eq!(
        mooring_platform_win::watch_directory::parse_notify_buffer(&root_itself, root),
        vec![DirPoll::Dirty(std::path::PathBuf::from("C:\\watch"))]
    );
}

#[cfg(windows)]
mod windows_tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use mooring_core::{DirEventSource, DirPoll, Platform};
    use mooring_platform_win::watch_directory::watch_directory;
    use mooring_platform_win::WindowsPlatform;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mooring-watch-dir-{tag}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("建不了测试目录");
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

    #[test]
    fn watching_a_missing_directory_reports_an_error() {
        let scratch = Scratch::new("missing");
        let err = match watch_directory(&scratch.path().join("nope")) {
            Ok(_) => panic!("不存在的目录必须报错"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("目录"), "{err}");
    }

    #[test]
    fn an_idle_directory_returns_from_poll_within_the_requested_wait() {
        let scratch = Scratch::new("idle");
        let source = watch_directory(scratch.path()).expect("应当能监听");
        let started = Instant::now();
        assert_eq!(source.poll(Duration::from_millis(190)), DirPoll::Idle);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn creating_a_file_reports_the_changed_directory() {
        let scratch = Scratch::new("create");
        let source = watch_directory(scratch.path()).expect("应当能监听");
        fs::write(scratch.path().join("a.txt"), b"hello").expect("写不了测试文件");
        let seen = collect_until(&*source, Duration::from_secs(5), |poll| {
            matches!(poll, DirPoll::Dirty(_))
        });
        match seen {
            Some(DirPoll::Dirty(path)) => assert!(
                path.starts_with(scratch.path()),
                "脏目录应落在监听目录下：{path:?}"
            ),
            other => panic!("创建文件后应当报脏目录，实际 {other:?}"),
        }
    }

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
            Some(DirPoll::Dirty(path)) => {
                assert!(path.starts_with(scratch.path()), "{path:?}")
            }
            other => panic!("子目录内创建文件后应当报脏目录，实际 {other:?}"),
        }
    }

    #[test]
    fn a_rename_is_reported_as_changes() {
        let scratch = Scratch::new("rename");
        let from = scratch.path().join("old.txt");
        let to = scratch.path().join("new.txt");
        fs::write(&from, b"x").expect("写不了测试文件");
        let source = watch_directory(scratch.path()).expect("应当能监听");
        fs::rename(&from, &to).expect("重命名失败");
        let seen = collect_until(&*source, Duration::from_secs(5), |poll| {
            matches!(poll, DirPoll::Dirty(_))
        });
        assert!(seen.is_some(), "重命名后应当报脏目录");
    }

    #[test]
    fn deleting_the_watched_directory_reports_closed_and_stays_closed() {
        let scratch = Scratch::new("deleted");
        let source = watch_directory(scratch.path()).expect("应当能监听");
        assert_ne!(source.poll(Duration::from_millis(100)), DirPoll::Closed);
        fs::remove_dir_all(scratch.path()).expect("删不掉测试目录");
        let seen = collect_until(&*source, Duration::from_secs(5), |poll| {
            matches!(poll, DirPoll::Closed)
        });
        assert_eq!(seen, Some(DirPoll::Closed));
        assert_eq!(source.poll(Duration::from_millis(50)), DirPoll::Closed);
    }

    #[test]
    fn dropping_the_watcher_does_not_hang() {
        let scratch = Scratch::new("drop");
        let source = watch_directory(scratch.path()).expect("应当能监听");
        let started = Instant::now();
        drop(source);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn the_platform_hands_out_a_working_directory_watcher() {
        let scratch = Scratch::new("platform");
        let platform = WindowsPlatform::new();
        let source = platform
            .watch_directory(scratch.path())
            .expect("平台应当能监听目录");
        fs::write(scratch.path().join("x.txt"), b"x").expect("写不了测试文件");
        let seen = collect_until(&*source, Duration::from_secs(5), |poll| {
            matches!(poll, DirPoll::Dirty(_))
        });
        assert!(seen.is_some());
    }
}
