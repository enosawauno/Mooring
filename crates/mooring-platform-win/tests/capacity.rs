//! 容量缓存对外的样子：读不到就没有，读到能取回，卸载后失效。
//!
//! 唯一的真网络读在这端跑不动（没有盘符），所以这里验的是「缓存与失效」这条边——
//! 真正调 `GetDiskFreeSpaceEx` 的那一格由 Windows 上的系统盘用例承担。

use mooring_platform_win::capacity;

#[cfg(windows)]
use mooring_core::Capacity;

#[test]
fn a_letter_nobody_read_has_no_capacity() {
    // 读表就会问这个：没读过就不能凭空给数字，0 会被界面画成一个空环。
    assert_eq!(capacity::cached('Q'), None);
}

#[test]
fn forgetting_an_unknown_letter_is_harmless() {
    capacity::forget('Q');
    assert_eq!(capacity::cached('Q'), None);
}

#[test]
fn a_cold_drive_is_claimed_for_one_attempt_only() {
    // 补读的额度是每盘每进程一次：重复读表不能反复去问一台可能是僵尸的服务器。
    assert!(capacity::claim_attempt('R'), "第一次应当准许补读");
    assert!(!capacity::claim_attempt('R'), "第二次不该再试");
}

#[cfg(windows)]
#[test]
fn a_successful_read_is_kept_until_the_letter_is_released() {
    // 系统盘一定在：这条同时验 P/Invoke 的签名与三个出参的宽度。
    // 宽度写错会读到垃圾值或直接崩；路径拼错则读不到。
    let root = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    let letter = root.chars().next().expect("SystemDrive 应当以盘符开头");

    let read = capacity::refresh(letter, capacity::TIMEOUT).expect("系统盘应当读得到容量");
    assert!(read.total > 0, "总量必须为正");
    assert!(read.free <= read.total, "可用量不可能大于总量");

    // 读表取到的是刚读的那份，不是另一次查询。
    assert_eq!(capacity::cached(letter), Some(Capacity { total: read.total, free: read.free }));

    // 盘符被释放之后，缓存里那份数字不再属于任何人。
    capacity::forget(letter);
    assert_eq!(capacity::cached(letter), None);
}

#[cfg(windows)]
#[test]
#[ignore = "要桌面会话里已挂好的网络盘，手动执行；进程必须在那个会话里才看得见盘符"]
fn a_mounted_share_reports_its_size() {
    // ssh 与它开的子进程属于另一个登录会话，看不到桌面上的映射——所以这条靠人手跑。
    // 设 `MOORING_TEST_DRIVE=X,Y` 再 `cargo test --test capacity -- --ignored --nocapture`。
    let spec = std::env::var("MOORING_TEST_DRIVE").expect("设 MOORING_TEST_DRIVE=X,Y 再跑");
    for letter in spec
        .split(',')
        .map(|item| item.trim())
        .filter_map(|item| item.chars().next())
    {
        let started = std::time::Instant::now();
        let read = capacity::refresh(letter, capacity::TIMEOUT);
        println!("{letter}: {read:?} 耗时 {:?}", started.elapsed());
        let read = read.unwrap_or_else(|| panic!("{letter}: 上读不到容量"));
        assert!(read.total > 0, "{letter}: 总量必须为正");
        assert!(read.free <= read.total, "{letter}: 可用量不可能大于总量");
        capacity::forget(letter);
    }
}

#[cfg(windows)]
#[test]
#[ignore = "要桌面会话里已挂好的网络盘，手动执行；进程必须在那个会话里才看得见盘符"]
fn a_listing_carries_capacity_for_drives_that_were_already_mounted() {
    // 升级前就挂着的盘没有挂载动作可依附，只能靠读表时补读一次。这条走的就是那条路：
    // 平台层 → 读表 → 补读 → 条目里带上容量。
    use mooring_core::Platform;
    use mooring_platform_win::WindowsPlatform;

    let entries = WindowsPlatform::new().list_mounts().expect("读不到挂载表");
    for entry in &entries {
        println!("{} → {:?}", entry.mountpoint.display(), entry.capacity);
    }
    assert!(!entries.is_empty(), "桌面会话里应当至少有一条映射");
    let missing: Vec<String> = entries
        .iter()
        .filter(|entry| entry.capacity.is_none())
        .map(|entry| entry.mountpoint.display().to_string())
        .collect();
    assert!(missing.is_empty(), "连着的映射应当带上容量：{missing:?}");
}

#[cfg(not(windows))]
#[test]
fn a_failed_read_leaves_nothing_behind() {
    // 这一端没有盘符，读必然失败：失败不能留下上一次的数字。
    assert_eq!(capacity::refresh('Q', capacity::TIMEOUT), None);
    assert_eq!(capacity::cached('Q'), None);
}
