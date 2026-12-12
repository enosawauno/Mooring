//! 容量缓存对外的样子：读不到就没有，读到能取回，卸载后失效。
//!
//! 唯一的真网络读在这端跑不动（没有盘符），所以这里验的是「缓存与失效」这条边——
//! 真正调 `GetDiskFreeSpaceEx` 的那一格由 Windows 上的系统盘用例承担。

use mooring_core::Capacity;
use mooring_platform_win::capacity;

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

#[cfg(not(windows))]
#[test]
fn a_failed_read_leaves_nothing_behind() {
    // 这一端没有盘符，读必然失败：失败不能留下上一次的数字。
    assert_eq!(capacity::refresh('Q', capacity::TIMEOUT), None);
    assert_eq!(capacity::cached('Q'), None);
}
