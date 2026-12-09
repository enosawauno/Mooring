//! 探针的可测部分：清单解析与超时回收。
//!
//! 不碰真网络：真探针依赖 NAS 与钥匙串条目，放进测试只会变成随机红。
//! 这里锁的是两件最容易写错的事——共享名含空格时怎么认，以及到点有没有真杀掉。
//!
//! 子进程那几条只在 Unix 上跑：Windows 没有 `/bin/sleep`，而这些用例验的正是
//! 杀进程本身。跨端全量时它们会被跳过，属于平台不适用，不是被放过。

use mooring_platform_mac::smbutil::share_listed;
use mooring_core::ProbeOutcome;
use mooring_platform_mac::smbutil::classify;

#[cfg(unix)]
use mooring_platform_mac::smbutil::{run_with_deadline, RunResult};
#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use std::time::{Duration, Instant};

/// 真实的 `smbutil view` 输出形状：名字在行首，右边补齐到类型列。
const LISTING: &str = "\
Share                                           Type    Comments
-------------------------------
ADMIN$                                          Disk    远程管理
SN 640                                          Disk    E drive SMB share
E$                                              Disk    默认共享
Users                                           Disk
TestRange                                       Disk    A: Test Range SMB share
";

#[test]
fn finds_plain_share() {
    assert!(share_listed(LISTING, "TestRange"));
    assert!(share_listed(LISTING, "Users"));
    assert!(share_listed(LISTING, "ADMIN$"));
}

#[test]
fn finds_share_whose_name_contains_a_space() {
    // 含空格的共享名是同类产品的高频误判点：按列切分会把它切成 `SN` 和 `640`。
    assert!(share_listed(LISTING, "SN 640"));
    assert!(!share_listed(LISTING, "640"));
}

#[test]
fn shorter_name_does_not_claim_a_longer_share() {
    // `SN` 是 `SN 640` 的前缀，但后面跟着的不是类型词，所以不算命中。
    assert!(!share_listed(LISTING, "SN"));
    assert!(!share_listed(LISTING, "E"));
}

#[test]
fn missing_share_is_not_found() {
    assert!(!share_listed(LISTING, "Backup"));
    assert!(!share_listed(LISTING, ""));
}

#[test]
fn header_and_separator_never_match() {
    assert!(!share_listed(LISTING, "Share"));
    assert!(!share_listed(LISTING, "-----"));
}

#[test]
fn empty_listing_has_nothing() {
    assert!(!share_listed("", "TestRange"));
}

#[test]
fn answer_with_share_is_ok() {
    assert_eq!(classify(0, LISTING, "", "TestRange"), ProbeOutcome::Ok);
}

#[test]
fn answer_without_share_is_share_missing() {
    assert_eq!(
        classify(0, LISTING, "", "Backup"),
        ProbeOutcome::ShareMissing
    );
}

#[test]
fn rejected_credentials_are_not_reported_as_host_down() {
    // 这两类必须分开：前者走慢速重试，后者只累计失败次数。混在一起会让密码错的
    // 目标被当成断线一直重试，撞上账号锁定阈值。
    let rejected = "smbutil: server rejected the authentication: Authentication error";
    assert_eq!(classify(68, "", rejected, "TestRange"), ProbeOutcome::AuthRejected);
}

#[test]
fn connection_failure_is_host_down() {
    let unreachable = "smbutil: server connection failed: Operation timed out";
    assert_eq!(
        classify(68, "", unreachable, "TestRange"),
        ProbeOutcome::HostDown
    );
}

#[cfg(unix)]
#[test]
fn kills_a_hung_child_at_the_deadline() {
    let started = Instant::now();
    let mut cmd = Command::new("/bin/sleep");
    cmd.arg("5");
    let result = run_with_deadline(&mut cmd, Duration::from_millis(150));
    let elapsed = started.elapsed();

    assert!(
        matches!(result, RunResult::Hung),
        "到点必须报 Hung，不能等子进程自己结束"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "回收不该拖到 {:?}",
        elapsed
    );
}

#[cfg(unix)]
#[test]
fn captures_output_of_a_finished_child() {
    let mut cmd = Command::new("/bin/echo");
    cmd.arg("mooring");
    match run_with_deadline(&mut cmd, Duration::from_secs(5)) {
        RunResult::Done { code, stdout, .. } => {
            assert_eq!(code, 0);
            assert!(stdout.contains("mooring"), "输出没抓到：{stdout:?}");
        }
        RunResult::Hung => panic!("echo 不该超时"),
    }
}

#[cfg(unix)]
#[test]
fn reports_non_zero_exit_rather_than_swallowing_it() {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "exit 3"]);
    match run_with_deadline(&mut cmd, Duration::from_secs(5)) {
        RunResult::Done { code, .. } => assert_eq!(code, 3),
        RunResult::Hung => panic!("不该超时"),
    }
}

/// 手动验收：拿真实主机探一次，确认整条链在真机上成立。
///
/// 默认不跑——它依赖一台可达的服务器和一条钥匙串条目，放进自动测试只会变成随机红。
///
/// ```text
/// MOORING_PROBE_HOST=<host> MOORING_PROBE_SHARE=<share> MOORING_PROBE_USER=<user> \
///   cargo test -p mooring-platform-mac --test probe -- --ignored real_probe
/// ```
#[cfg(unix)]
#[test]
#[ignore = "需要真实主机与钥匙串条目，手动执行"]
fn real_probe_returns_ok_for_a_live_share() {
    use mooring_core::platform::timeout;
    use mooring_core::{Platform, ProbeOutcome, Target};
    use mooring_platform_mac::MacPlatform;
    use std::path::Path;

    let host = std::env::var("MOORING_PROBE_HOST").expect("缺少 MOORING_PROBE_HOST");
    let share = std::env::var("MOORING_PROBE_SHARE").expect("缺少 MOORING_PROBE_SHARE");
    let username = std::env::var("MOORING_PROBE_USER").expect("缺少 MOORING_PROBE_USER");

    let target = Target {
        host: &host,
        share: &share,
        username: &username,
        mountpoint: Path::new("/Volumes/media"),
    };
    let outcome = MacPlatform::new().probe(&target, timeout::PROBE);
    assert_eq!(outcome, ProbeOutcome::Ok, "活着的共享应判为 Ok");

    // 同一个主机换一个不存在的共享名：服务器答了，但清单里没有它。
    let missing = Target { share: "mooring-no-such-share", ..target };
    assert_eq!(
        MacPlatform::new().probe(&missing, timeout::PROBE),
        ProbeOutcome::ShareMissing
    );
}
