//! 挂载与卸载的判定：报错文本怎么翻译成结论，挂载点能挂不能挂。
//!
//! 平时不跑真挂载：真挂载要 NAS、要凭据，进了测试就是随机红。跑的是判定本身——
//! 它出错的方式很隐蔽：一个映射写反，界面会把「密码错」和「没权限」显示成同一件事，
//! 或者把已经完成的卸载记成失败去重试。
//!
//! 端到端那一条默认忽略，要从环境变量给主机、共享名与账号，手动执行。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mooring_platform_mac::mount::{helper_payload, parse_payload};

use mooring_core::{MountOutcome, Target, UnmountOutcome};
use mooring_platform_mac::mount::{
    classify_mount, classify_umount, inspect_mountpoint, mount, unmount, MountpointState,
};

// ── 挂载 ──────────────────────────────────────────────────────────────

#[test]
fn mount_success_is_only_the_command_succeeding() {
    assert_eq!(classify_mount(0, ""), MountOutcome::Ok);
}

#[test]
fn server_rejecting_credentials_is_auth() {
    let stderr = "mount_smbfs: server rejected the connection: Authentication error";
    assert_eq!(classify_mount(1, stderr), MountOutcome::AuthRejected);
}

#[test]
fn permission_denied_is_not_auth() {
    // 权限不足同样出现在共享权限与本地挂载点权限上。判成密码错会让目标直接停手等用户，
    // 而真正的问题在别处——这正是同类产品踩过的坑。
    match classify_mount(1, "mount_smbfs: mount error: Permission denied") {
        MountOutcome::Other(reason) => {
            assert!(reason.contains("Permission denied"), "原因要带原文：{reason}");
        }
        other => panic!("权限不足不应判成认证失败，实际 {other:?}"),
    }
}

#[test]
fn already_mounted_is_busy() {
    for stderr in [
        "mount_smbfs: mount point /x is already mounted",
        "mount_smbfs: File exists",
        "mount_smbfs: Resource busy",
    ] {
        assert_eq!(classify_mount(1, stderr), MountOutcome::Busy, "{stderr}");
    }
}

#[test]
fn unknown_failure_stays_other() {
    for (code, stderr) in [(1, "mount_smbfs: something odd"), (-1, "无法启动子进程")] {
        match classify_mount(code, stderr) {
            MountOutcome::Other(reason) => {
                assert!(!reason.trim().is_empty(), "原因不能是空话");
            }
            other => panic!("{stderr} 应落在其余失败，实际 {other:?}"),
        }
    }
}

// ── 卸载 ──────────────────────────────────────────────────────────────

#[test]
fn umount_success_is_ok() {
    assert_eq!(classify_umount(0, ""), UnmountOutcome::Ok);
}

#[test]
fn not_currently_mounted_counts_as_done() {
    // 死挂载放久了会自己消失，此时命令报错而目标状态已经达成。
    // 判成失败会让上层去重试一件已经完成的事。
    let stderr = "umount: /Volumes/media: not currently mounted";
    assert_eq!(classify_umount(1, stderr), UnmountOutcome::AlreadyGone);
}

#[test]
fn umount_failure_stays_failed() {
    assert_eq!(
        classify_umount(1, "umount: /Volumes/media: Resource busy"),
        UnmountOutcome::Failed
    );
}

// ── 挂载点 ────────────────────────────────────────────────────────────

/// 造一个只属于本次测试的目录，用完逐层删干净。
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("mooring-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("建临时目录");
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

#[test]
fn missing_mountpoint_is_reported_as_missing() {
    let scratch = Scratch::new("mount-missing");
    let target = scratch.path().join("not-yet");
    assert_eq!(
        inspect_mountpoint(&target).expect("不该报错"),
        MountpointState::Missing
    );
}

#[test]
fn empty_mountpoint_is_ready() {
    let scratch = Scratch::new("mount-empty");
    assert_eq!(
        inspect_mountpoint(scratch.path()).expect("不该报错"),
        MountpointState::Empty
    );
}

#[test]
fn mountpoint_with_anything_inside_is_dirty() {
    let scratch = Scratch::new("mount-dirty");
    fs::write(scratch.path().join("local.txt"), b"x").expect("写文件");
    // 挂上去会把这个文件盖住，之后写入落到本机磁盘——必须在这里停下，不能自行删。
    assert_eq!(
        inspect_mountpoint(scratch.path()).expect("不该报错"),
        MountpointState::Dirty
    );
}

/// 真跑一次 `umount`，目标是个普通目录。
///
/// 只验两件事：`/sbin/umount` 的路径对不对，以及真实报错文本能不能被「已经不在」
/// 这条分支认出来。普通目录不是挂载点，命令只会报错，不会真的卸掉任何东西。
#[ignore = "要跑真的 umount，手动执行"]
#[test]
fn real_umount_of_a_plain_directory_reports_already_gone() {
    let scratch = Scratch::new("umount-real");
    let outcome = unmount(scratch.path(), Duration::from_secs(15));
    assert_eq!(
        outcome,
        UnmountOutcome::AlreadyGone,
        "真实报错文本要能被认出来，否则同一条命令在真机上会被反复重试"
    );
}

/// 端到端：挂上去、在挂载表里看见它、再卸掉、确认表里没有。
///
/// 需要一台真实主机与钥匙串里的凭据，所以默认忽略。跑法：
///
/// ```text
/// MOORING_MOUNT_HOST=… MOORING_MOUNT_SHARE=… MOORING_MOUNT_USER=… \
///   cargo test -p mooring-platform-mac --test mount -- --ignored real_mount_roundtrip
/// ```
///
/// 挂载点在临时目录下，卸载成功后连同目录一起清掉，不动任何已有的挂载。
#[ignore = "要真挂载真实主机，手动执行"]
#[test]
fn real_mount_roundtrip() {
    let host = std::env::var("MOORING_MOUNT_HOST").expect("需要 MOORING_MOUNT_HOST");
    let share = std::env::var("MOORING_MOUNT_SHARE").expect("需要 MOORING_MOUNT_SHARE");
    let username = std::env::var("MOORING_MOUNT_USER").expect("需要 MOORING_MOUNT_USER");

    let scratch = Scratch::new("mount-roundtrip");
    let mountpoint = scratch.path().join("share");
    let target = Target {
        host: &host,
        share: &share,
        username: &username,
        mountpoint: &mountpoint,
    };

    let mounted = mount(&target, Duration::from_secs(30), None);
    assert_eq!(mounted, MountOutcome::Ok, "挂载应当成功，实际 {mounted:?}");

    // 挂上了不等于能用：先确认挂载表真的多了这条路径，否则后面卸的是空气。
    let table = mooring_platform_mac::mounts::read().expect("应当读得到挂载表");
    assert!(
        mooring_platform_mac::mounts::mount_present(&table, &mountpoint),
        "挂载成功后表里必须有这条路径"
    );

    let unmounted = unmount(&mountpoint, Duration::from_secs(15));
    assert_eq!(unmounted, UnmountOutcome::Ok, "卸载应当成功，实际 {unmounted:?}");

    let after = mooring_platform_mac::mounts::read().expect("应当读得到挂载表");
    assert!(
        !mooring_platform_mac::mounts::mount_present(&after, &mountpoint),
        "卸载之后表里不该再有这条路径"
    );
}

/// 服务器不回答时，挂载要在时限内返回 `Timeout`，而不是一直等下去。
///
/// 默认目标是一个不可路由地址（RFC 5737 的 192.0.2.0/24），TCP 握手就悬在那里，正好造出
/// 「命令不返回」这个现场。时限压到 2 秒，真跑也只花两三秒。
///
/// 同时验第二件事：命令被回收之后**不许留下半条挂载**。挂载命令被杀在半路，如果内核已经
/// 建了条目而程序没记下来，那份挂载就成了没人认领的僵尸——用户会在 Finder 里看见一个
/// 打不开的卷，而程序认为那里什么都没有。
#[ignore = "要造一次不回答的挂载，手动执行"]
#[test]
fn real_mount_that_never_answers_times_out_and_leaves_nothing() {
    let host = std::env::var("MOORING_DEAD_HOST").unwrap_or_else(|_| "192.0.2.1".to_string());
    let scratch = Scratch::new("mount-timeout");
    let mountpoint = scratch.path().join("share");
    fs::create_dir_all(&mountpoint).expect("建挂载点");
    let target = Target {
        host: &host,
        share: "none",
        username: "nobody",
        mountpoint: &mountpoint,
    };

    let started = std::time::Instant::now();
    let outcome = mount(&target, Duration::from_secs(2), None);
    let took = started.elapsed();

    assert_eq!(
        outcome,
        MountOutcome::Timeout,
        "服务器不回答应当报超时而不是别的分类，实际 {outcome:?}"
    );
    assert!(
        took < Duration::from_secs(10),
        "时限 2 秒，实际用了 {took:?}——说明回收没生效，命令一直没被叫停"
    );

    let table = mooring_platform_mac::mounts::read().expect("应当读得到挂载表");
    assert!(
        !mooring_platform_mac::mounts::mount_present(&table, &mountpoint),
        "超时返回后不该留下半条挂载：{} 在表里",
        mountpoint.display()
    );
}

// ── 带凭据挂载：交给辅助进程的那四段 ────────────────────────────────

#[test]
fn the_helper_handoff_survives_awkward_passwords() {
    // 密码里出现空格、引号、反斜杠都得原样过去：转义一多就会有人写错。
    let raw = helper_payload(
        "smb://nas.lan/media",
        "dom\\someone",
        "pa ss\"wo\\rd",
        Path::new("/Volumes/media"),
    );
    let (url, user, password, mountpoint) = parse_payload(&raw).expect("应当解得回来");
    assert_eq!(url, "smb://nas.lan/media");
    assert_eq!(user, "dom\\someone");
    assert_eq!(password, "pa ss\"wo\\rd");
    assert_eq!(mountpoint, "/Volumes/media");
}

#[test]
fn a_truncated_handoff_is_rejected() {
    // 少一段就不猜：宁可拒绝，也不要拿半个包去挂载。
    assert!(parse_payload(b"smb://nas.lan/media\0user\0").is_none());
    assert!(parse_payload(b"").is_none());
}

/// 没有本应用存的密码时，不许悄悄改用系统钥匙串。
///
/// 那条退路（`mount_smbfs -N`）意味着第二套密码：用哪一套取决于「以前在访达里连过没」，
/// 而且失败时看不出是「没存密码」还是「钥匙串里那份过期了」。现在只有一处来源。
#[test]
fn without_a_stored_password_it_says_so() {
    let dir = std::env::temp_dir().join(format!("mooring-nocred-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let target = Target {
        host: "nas.lan",
        share: "media",
        username: "someone",
        mountpoint: &dir,
    };
    assert_eq!(
        mount(&target, Duration::from_secs(1), None),
        MountOutcome::NoCredential,
        "没有密码就明确报出来，不要退到钥匙串去试"
    );
    let _ = fs::remove_dir(&dir);
}
