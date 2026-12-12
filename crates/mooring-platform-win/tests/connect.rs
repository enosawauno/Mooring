//! 盘符连接的判定：返回码怎么翻译、占位怎么认、什么时候可以真的去建。
//!
//! 平时不跑真挂载：真挂载要 NAS、要凭据、还要动盘符，进了测试就是随机红。跑的是判定
//! 本身——它错得很安静：把「被占」判成「空」会去覆盖别人的盘符，把「只剩记住项」判成
//! 「已挂载」会让一排打不开的盘符在界面上显示为正常。
//!
//! 每条用例的期望值都来自在真机上量到的返回码，不是照文档抄的：同一个字母上已有别的
//! 远端时，系统给的是 85 而不是文档里那名副其实的 1202。

use std::path::Path;

use mooring_core::{MountEntry, MountOutcome, UnmountOutcome};
use mooring_platform_win::connect::{
    bit_taken, classify_cancel, classify_connect, is_connected, letter_of, occupancy, plan_mount,
    plan_mount_for, retain_connected, same_remote, same_remote_for, split_letters, unc, Occupancy,
};

// ── 盘符解析 ──────────────────────────────────────────────────────────

#[test]
fn reads_the_drive_letter_from_every_shape_of_mountpoint() {
    assert_eq!(letter_of(Path::new("F:")), Some('F'));
    assert_eq!(letter_of(Path::new("f:")), Some('F'));
    assert_eq!(letter_of(Path::new(r"F:\")), Some('F'));
    assert_eq!(letter_of(Path::new("F:/")), Some('F'));
    assert_eq!(letter_of(Path::new("  Z: ")), Some('Z'));
}

#[test]
fn refuses_anything_that_is_not_a_drive_letter() {
    // 不带冒号的有可能是相对目录；当成盘符就会往一个错的字母上挂东西。
    assert_eq!(letter_of(Path::new("F")), None);
    assert_eq!(letter_of(Path::new(r"\\nas\media")), None);
    assert_eq!(letter_of(Path::new("/Volumes/media")), None);
    assert_eq!(letter_of(Path::new("")), None);
    assert_eq!(letter_of(Path::new("::")), None);
    // 冒号后面还有目录：那是盘符下的路径，不是盘符本身。
    assert_eq!(letter_of(Path::new(r"F:\sub")), None);
    // 中文与数字都不是字母。
    assert_eq!(letter_of(Path::new("中:")), None);
    assert_eq!(letter_of(Path::new("1:")), None);
}

// ── 远端路径 ──────────────────────────────────────────────────────────

#[test]
fn joins_host_and_share_into_unc() {
    assert_eq!(unc("nas", "media").as_deref(), Some(r"\\nas\media"));
    // 共享名里的空格是合法的，不能被吃掉。
    assert_eq!(
        unc("nas", "macOS External").as_deref(),
        Some(r"\\nas\macOS External")
    );
}

#[test]
fn strips_whitespace_and_stray_separators_from_the_target() {
    // 带尾随空格的主机不会报「格式错」，只会变成一台不存在的主机，查错会查反方向。
    assert_eq!(unc(" nas ", " media ").as_deref(), Some(r"\\nas\media"));
    assert_eq!(unc("nas", "/media/").as_deref(), Some(r"\\nas\media"));
}

#[test]
fn refuses_an_empty_host_or_share() {
    assert_eq!(unc("", "media"), None);
    assert_eq!(unc("nas", ""), None);
    assert_eq!(unc("   ", "media"), None);
    assert_eq!(unc("nas", "  "), None);
}

#[test]
fn compares_remotes_ignoring_case_and_trailing_separator() {
    assert!(same_remote(r"\\nas\media", r"\\NAS\Media"));
    assert!(same_remote(r"\\nas\media\", r"\\nas\media"));
    assert!(same_remote("\\\\nas\\media\\\\", r"\\nas\media"));
    assert!(!same_remote(r"\\nas\media", r"\\nas\music"));
    assert!(!same_remote(r"\\nas\media", r"\\nas2\media"));
    // 同一个主机换个写法就是另一条远端：解析别名要联网，解析不到时会给出错误的「相同」。
    // IP 与机器名指同一台也一样——那需要解析才能知道，这里不做。
    assert!(!same_remote(r"\\nas-alias\media", r"\\nas\media"));
}

// ── 占位判定 ──────────────────────────────────────────────────────────

#[test]
fn reads_the_bitmap_with_a_at_the_lowest_bit() {
    // 位图里 A 是第 0 位，这是 `GetLogicalDrives` 的约定。
    assert!(bit_taken(0b1, 'A'));
    assert!(bit_taken(0b10, 'B'));
    assert!(!bit_taken(0b10, 'A'));
    assert!(bit_taken(0b1 << 25, 'Z'));
    assert!(!bit_taken(0b1 << 25, 'Y'));
    assert!(!bit_taken(0, 'C'));
}

#[test]
fn tells_the_four_kinds_of_occupancy_apart() {
    assert_eq!(occupancy(0, 'F', 2250, ""), Occupancy::Free);
    assert_eq!(
        occupancy(0b10, 'B', 2250, ""),
        Occupancy::LocalVolume,
        "本地卷在连接表里同样是「没有连接」，只能靠位图认出来"
    );
    assert_eq!(
        occupancy(0, 'F', 0, r"\\nas\media"),
        Occupancy::Connected(r"\\nas\media".to_string())
    );
    assert_eq!(
        occupancy(0, 'U', 1201, r"\\nas\media"),
        Occupancy::Remembered(r"\\nas\media".to_string()),
        "只剩记住项的字母不占位图，只看位图会当成空的"
    );
}

#[test]
fn a_live_connection_wins_over_the_bitmap() {
    // 连着的时候位图也是 1，先看返回码才不会把活映射说成「本地卷」。
    assert_eq!(
        occupancy(0b1 << 5, 'F', 0, r"\\nas\media"),
        Occupancy::Connected(r"\\nas\media".to_string())
    );
}

// ── 挂载前的判断 ──────────────────────────────────────────────────────

#[test]
fn mounts_only_into_a_free_or_matching_letter() {
    let want = r"\\nas\media";
    assert_eq!(plan_mount(&Occupancy::Free, want), None);
    assert_eq!(
        plan_mount(&Occupancy::Remembered(want.to_string()), want),
        None,
        "只剩记住项的同一条远端可以直接重连，不必先删记住项"
    );
}

#[test]
fn refuses_letters_that_hold_something_else() {
    let want = r"\\nas\media";
    assert_eq!(
        plan_mount(&Occupancy::LocalVolume, want),
        Some(MountOutcome::MountpointDirty)
    );
    assert_eq!(
        plan_mount(&Occupancy::Connected(r"\\nas\other".to_string()), want),
        Some(MountOutcome::MountpointDirty),
        "字母上是别人的共享，不能盖掉"
    );
    assert_eq!(
        plan_mount(&Occupancy::Remembered(r"\\nas\other".to_string()), want),
        Some(MountOutcome::MountpointDirty),
        "记住的是别人的共享，同样不能盖掉"
    );
}

#[test]
fn an_existing_connection_to_the_target_counts_as_ok() {
    // 已经是目标状态。挂完上层还会再探一次，这里不必假装验证过。
    assert_eq!(
        plan_mount(&Occupancy::Connected(r"\\NAS\Media\\".to_string()), r"\\nas\media"),
        Some(MountOutcome::Ok)
    );
}

// ── 返回码 ────────────────────────────────────────────────────────────

#[test]
fn translates_connection_failures_without_calling_everything_auth() {
    assert_eq!(classify_connect(0), MountOutcome::Ok);
    assert_eq!(classify_connect(85), MountOutcome::MountpointDirty);
    assert_eq!(classify_connect(1202), MountOutcome::MountpointDirty);
    assert_eq!(classify_connect(1326), MountOutcome::AuthRejected);
    assert_eq!(classify_connect(1327), MountOutcome::AuthRejected);
    // 86 与 1326 是同一件事：服务器不接受这套密码。对 macOS 共享实测返回 86。
    assert_eq!(classify_connect(86), MountOutcome::AuthRejected);
    // 这台服务器上已经有一条用别的凭据建立的连接：客户端在本地就拒了，密码根本没验过。
    assert_eq!(classify_connect(1219), MountOutcome::CredentialConflict);
    // 拒绝访问可能是共享权限、NTFS 权限或账户策略：判成密码错会让人去改一个对的密码。
    for code in [5u32, 53, 67, 1203, 9999] {
        match classify_connect(code) {
            MountOutcome::Other(reason) => {
                assert!(reason.contains(&code.to_string()), "原因里要带错误码：{code} -> {reason}");
            }
            other => panic!("{code} 应落在其余失败，实际 {other:?}"),
        }
    }
}

#[test]
fn a_configured_but_missing_password_does_not_fall_back_to_the_local_account() {
    use std::sync::Arc;
    use std::time::Duration;

    use mooring_core::{Platform, Target};
    use mooring_platform_win::WindowsPlatform;

    // 应用管着凭据（查表函数已装上），但这台主机没有条目。此时若把空凭据交给系统，
    // Windows 会拿当前登录的本机账号去连，用户配的账号就静默失效了。
    let platform = WindowsPlatform::with_credentials(Arc::new(|_: &str| None));
    let target = Target {
        host: "nas.lan",
        share: "media",
        username: "enosawa",
        mountpoint: Path::new("W:"),
    };

    assert_eq!(
        platform.mount(&target, Duration::from_secs(1)),
        MountOutcome::NoCredential
    );
}

#[test]
fn counts_already_disconnected_as_reaching_the_goal() {
    assert_eq!(classify_cancel(0), UnmountOutcome::Ok);
    assert_eq!(classify_cancel(2250), UnmountOutcome::AlreadyGone);
    assert_eq!(classify_cancel(1201), UnmountOutcome::AlreadyGone);
    assert_eq!(classify_cancel(5), UnmountOutcome::Failed);
    assert!(classify_cancel(2250).is_success());
}

// ── 盘符清单 ──────────────────────────────────────────────────────────

#[test]
fn splits_letters_by_both_bitmap_and_connection_table() {
    // 位图里只有 C；连接表里还有 U（只剩记住项，位图上看不出来）。
    let (free, busy) = split_letters(0b100, &['U']);
    assert!(busy.contains(&'C'));
    assert!(busy.contains(&'U'));
    assert!(free.contains(&'F'));
    assert!(!free.contains(&'C'));
    assert_eq!(free.len() + busy.len(), 26);
}

#[test]
fn split_letters_is_case_insensitive_on_the_mapped_list() {
    let (free, busy) = split_letters(0, &['u']);
    assert!(busy.contains(&'U'));
    assert!(!free.contains(&'U'));
}

// ── 挂载表过滤 ────────────────────────────────────────────────────────

fn entry(mountpoint: &str) -> MountEntry {
    MountEntry {
        mountpoint: Path::new(mountpoint).to_path_buf(),
        source: r"\\nas\media".to_string(),
        fs_type: "smb".to_string(),
        capacity: None,
    }
}

#[test]
fn drops_entries_that_are_no_longer_connected() {
    // 映射表会把只剩记住项的条目也列出来，状态词是 Unavailable；当成挂着会漏报故障。
    let rows = vec![entry("F:"), entry("U:"), entry("V:")];
    let kept = retain_connected(rows, |path| path != Path::new("U:"));
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].mountpoint, Path::new("F:"));
    assert_eq!(kept[1].mountpoint, Path::new("V:"), "顺序保持，界面才不会跳");
}

#[test]
fn drops_entries_whose_mountpoint_is_not_a_letter() {
    // 验不了的条目留着只会让「这个挂载还在吗」永远判真。
    let rows = vec![entry(r"\\nas\media"), entry("F:")];
    let kept = retain_connected(rows, |path| path == Path::new("F:"));
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].mountpoint, Path::new("F:"));
}

#[test]
fn an_empty_table_stays_empty() {
    let kept = retain_connected(Vec::new(), |_| true);
    assert!(kept.is_empty());
}

#[test]
fn a_unc_path_is_never_considered_connected() {
    // 不是盘符就没有可问的连接，返回假而不是去猜。
    assert!(!is_connected(Path::new(r"\\nas\media")));
}

// ── 真机巡检 ──────────────────────────────────────────────────────────
//
// 只读：不建连接、不动盘符。要的是「这套判定在本机拿得到数据」——位图与连接表都返回
// 了什么，而不是假定它们一定成功。

#[cfg(windows)]
#[test]
fn the_boot_volume_is_never_reported_as_free() {
    let free = mooring_platform_win::connect::free_letters();
    assert!(
        !free.contains(&'C'),
        "系统盘 C 必须是占着的，否则挂载会把它盖掉"
    );
    let mut seen = free.clone();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), free.len(), "同一个字母不应当出现两次");
}

// ── 端到端：手跑，会动盘符 ────────────────────────────────────────────
//
// 默认忽略。盘符一律由环境变量显式给出，**不自动挑**：自动挑意味着测试自己决定去动
// 哪个字母，出事时没人知道它挑了哪个。跑之前先用上面那条只读用例看一眼哪些是空的。

/// 打印当前空着的盘符。只读，作为手跑端到端用例之前的「看哪块地是空的」。
#[cfg(windows)]
#[ignore = "只读巡检，手动执行"]
#[test]
fn report_free_letters() {
    let free = mooring_platform_win::connect::free_letters();
    println!("空着的盘符：{}", free.iter().collect::<String>());
}

/// 端到端：挂上去、在挂载表里看见它、再卸掉、确认表里没有。
///
/// 需要一台真实主机（本机回环共享也行），所以默认忽略。跑法：
///
/// ```text
/// MOORING_WIN_HOST=… MOORING_WIN_SHARE=… MOORING_WIN_LETTER=F \
///   cargo test -p mooring-platform-win --test connect -- --ignored real_mount_roundtrip
/// ```
///
/// 开始前会确认该盘符是空的，不是空的就当场停手——被测代码之外的任何字母都不碰。
#[cfg(windows)]
#[ignore = "要真挂载真实主机，手动执行"]
#[test]
fn real_mount_roundtrip() {
    use std::time::Duration;

    use mooring_core::{Platform, Target, UnmountOutcome};
    use mooring_platform_win::WindowsPlatform;

    let host = std::env::var("MOORING_WIN_HOST").expect("需要 MOORING_WIN_HOST");
    let share = std::env::var("MOORING_WIN_SHARE").expect("需要 MOORING_WIN_SHARE");
    let letter = std::env::var("MOORING_WIN_LETTER").expect("需要 MOORING_WIN_LETTER");
    let letter = letter.trim().chars().next().expect("盘符不能为空");

    let free = mooring_platform_win::connect::free_letters();
    assert!(
        free.contains(&letter.to_ascii_uppercase()),
        "{letter}: 不是空的，这条用例不碰它。空着的有：{}",
        free.iter().collect::<String>()
    );

    let mountpoint = std::path::PathBuf::from(format!("{}:", letter));
    let platform = WindowsPlatform::new();
    let target = Target {
        host: &host,
        share: &share,
        username: "",
        mountpoint: &mountpoint,
    };

    let mounted = platform.mount(&target, Duration::from_secs(30));
    assert_eq!(mounted, MountOutcome::Ok, "挂载应当成功，实际 {mounted:?}");

    // 挂上了不等于能用：先确认挂载表真的多了这条，否则后面卸的是空气。
    let table = platform.list_mounts().expect("应当读得到映射表");
    let row = table
        .iter()
        .find(|entry| entry.mountpoint == mountpoint)
        .expect("挂载成功后表里必须有这个盘符");
    assert!(
        same_remote(&row.source, &unc(&host, &share).expect("目标应当有效")),
        "表里的远端应当是刚挂的那个，实际 {}",
        row.source
    );

    let unmounted = platform.unmount(&mountpoint, Duration::from_secs(15));
    assert_eq!(
        unmounted,
        UnmountOutcome::Ok,
        "卸载应当成功，实际 {unmounted:?}"
    );

    let after = platform.list_mounts().expect("应当读得到映射表");
    assert!(
        !after.iter().any(|entry| entry.mountpoint == mountpoint),
        "卸载之后表里不该再有这个盘符"
    );
}

/// 占着的盘符一个字节都不许动。
///
/// 做法不需要第二个真实共享：同一个字母上再挂「同主机的另一个共享名」，判定必须停在
/// 建立连接之前，而原来那条映射的远端必须一字不变。
#[cfg(windows)]
#[ignore = "要真挂载真实主机，手动执行"]
#[test]
fn refuses_a_letter_that_already_holds_another_share() {
    use std::time::Duration;

    use mooring_core::{MountOutcome, Platform, Target, UnmountOutcome};
    use mooring_platform_win::WindowsPlatform;

    let host = std::env::var("MOORING_WIN_HOST").expect("需要 MOORING_WIN_HOST");
    let share = std::env::var("MOORING_WIN_SHARE").expect("需要 MOORING_WIN_SHARE");
    let letter = std::env::var("MOORING_WIN_LETTER").expect("需要 MOORING_WIN_LETTER");
    let letter = letter.trim().chars().next().expect("盘符不能为空");

    let free = mooring_platform_win::connect::free_letters();
    assert!(
        free.contains(&letter.to_ascii_uppercase()),
        "{letter}: 不是空的，这条用例不碰它"
    );

    let mountpoint = std::path::PathBuf::from(format!("{}:", letter));
    let platform = WindowsPlatform::new();
    let original = unc(&host, &share).expect("目标应当有效");
    let first = Target {
        host: &host,
        share: &share,
        username: "",
        mountpoint: &mountpoint,
    };
    assert_eq!(
        platform.mount(&first, Duration::from_secs(30)),
        MountOutcome::Ok
    );

    // 同一个字母，换一个共享名。
    let intruder = Target {
        host: &host,
        share: "mooring-absent-share",
        username: "",
        mountpoint: &mountpoint,
    };
    let outcome = platform.mount(&intruder, Duration::from_secs(30));
    assert_eq!(
        outcome,
        MountOutcome::MountpointDirty,
        "字母被占时必须报占位，实际 {outcome:?}"
    );

    let table = platform.list_mounts().expect("应当读得到映射表");
    let row = table
        .iter()
        .find(|entry| entry.mountpoint == mountpoint)
        .expect("原来那条映射必须还在");
    assert!(
        same_remote(&row.source, &original),
        "原来的远端被改了：{} → {}",
        original,
        row.source
    );

    assert_eq!(
        platform.unmount(&mountpoint, Duration::from_secs(15)),
        UnmountOutcome::Ok
    );
}


// ── 服务器别名 ────────────────────────────────────────────────────────

#[test]
fn a_share_reached_under_the_servers_other_name_is_still_ours() {
    let remote = r"\\NAS-59F\docker";
    assert!(same_remote_for(remote, "192.0.2.10", "docker", Some("NAS-59F")));
    assert!(
        !same_remote_for(remote, "192.0.2.10", "docker", None),
        "没有别名时只能按字面认"
    );
    assert!(
        !same_remote_for(remote, "192.0.2.10", "other", Some("NAS-59F")),
        "共享名对不上不算同一条"
    );
    assert!(
        !same_remote_for(remote, "192.0.2.11", "docker", None),
        "另一台服务器不能认成自己的"
    );
    assert!(
        !same_remote_for(r"\\OTHER\docker", "192.0.2.10", "docker", Some("NAS-59F")),
        "服务器名既不是 IP 也不是它的反查名，就不算"
    );
}

#[test]
fn a_letter_connected_through_the_alias_is_not_dirty() {
    // 配置写 IP、盘符上连着机器名：客户端当两条会话，用户看到的是同一条共享。
    // 判成「别人的」就会永远停在「挂载点非空」，每次启动都要人点一下。
    let alias = Some("NAS-59F");
    assert_eq!(
        plan_mount_for(
            &Occupancy::Connected(r"\\NAS-59F\docker".into()),
            "192.0.2.10",
            "docker",
            alias
        ),
        Some(MountOutcome::Ok)
    );
    assert_eq!(
        plan_mount_for(
            &Occupancy::Remembered(r"\\NAS-59F\docker".into()),
            "192.0.2.10",
            "docker",
            alias
        ),
        None,
        "记住项是同一条，可以直接重连"
    );
    assert_eq!(
        plan_mount_for(
            &Occupancy::Connected(r"\\NAS-59F\other".into()),
            "192.0.2.10",
            "docker",
            alias
        ),
        Some(MountOutcome::MountpointDirty),
        "盘符上是别的共享，仍然不能盖"
    );
}
