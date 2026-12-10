//! 时间线汇总与共享日志的配对规则。
//!
//! 这两条规则靠人看是看不出来的：跨共享配对、未恢复的断开拉低平均，
//! 都只会在某天数字变得说不通时才暴露。放在外部测试文件里，改判定就得同时改这里。

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{read_share_log, timeline_page};

fn scratch(tag: &str, body: Option<&str>) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mooring-{tag}-{stamp}"));
    fs::create_dir_all(&dir).expect("建不出临时目录");
    if let Some(body) = body {
        fs::write(dir.join("timeline.jsonl"), body).expect("写得进去");
    }
    dir
}

#[test]
fn a_timeline_pairs_each_share_separately() {
    let dir = scratch(
        "timeline-pair",
        Some(concat!(
            "{\"at\":1000,\"host\":\"nas\",\"share\":\"media\",\"what\":\"dropout\"}\n",
            "{\"at\":2000,\"host\":\"nas\",\"share\":\"other\",\"what\":\"dropout\"}\n",
            "{\"at\":3000,\"host\":\"nas\",\"share\":\"media\",\"what\":\"recovered\"}\n",
            "{\"at\":6000,\"host\":\"nas\",\"share\":\"other\",\"what\":\"recovered\"}\n"
        )),
    );

    let page = timeline_page(&dir, Some(("nas", "media")), 50);
    assert_eq!(page.dropouts, 2, "汇总算全机，不按筛选");
    assert_eq!(page.recoveries, 2);
    assert_eq!(page.recovery_avg_ms, Some(3000), "两次恢复分别是 2s 与 4s");
    assert_eq!(page.rows.len(), 2, "列表只留这一条共享");
    assert_eq!(page.rows[0].at, 3000, "倒序：最新一条在前");
    assert_eq!(page.rows[1].at, 1000);

    let capped = timeline_page(&dir, Some(("nas", "media")), 1);
    assert_eq!(capped.rows.len(), 1);
    assert_eq!(capped.rows[0].at, 3000);

    let all = timeline_page(&dir, None, 50);
    assert_eq!(all.rows.len(), 4, "不给共享就列全部");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_dropout_without_recovery_does_not_move_the_average() {
    let dir = scratch(
        "timeline-unpaired",
        Some(concat!(
            "{\"at\":1000,\"host\":\"nas\",\"share\":\"media\",\"what\":\"dropout\"}\n",
            "{\"at\":3000,\"host\":\"nas\",\"share\":\"media\",\"what\":\"recovered\"}\n",
            "{\"at\":9000,\"host\":\"nas\",\"share\":\"media\",\"what\":\"dropout\"}\n"
        )),
    );

    let page = timeline_page(&dir, Some(("nas", "media")), 50);
    assert_eq!(page.dropouts, 2);
    assert_eq!(page.recoveries, 1);
    assert_eq!(page.recovery_avg_ms, Some(2000), "还在断的那一次不进平均");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_timeline_is_an_empty_page() {
    let dir = scratch("timeline-missing", None);
    let page = timeline_page(&dir, Some(("nas", "media")), 50);
    assert_eq!(page.dropouts, 0);
    assert_eq!(page.recoveries, 0);
    assert_eq!(page.recovery_avg_ms, None);
    assert!(page.rows.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_recovery_without_a_dropout_is_not_counted() {
    let dir = scratch(
        "timeline-stray",
        Some(concat!(
            "{\"at\":1000,\"host\":\"nas\",\"share\":\"media\",\"what\":\"recovered\"}\n",
            "{\"at\":2000,\"host\":\"nas\",\"share\":\"media\",\"what\":\"dropout\"}\n",
            "{\"at\":5000,\"host\":\"nas\",\"share\":\"media\",\"what\":\"recovered\"}\n"
        )),
    );

    let page = timeline_page(&dir, Some(("nas", "media")), 50);
    assert_eq!(page.dropouts, 1);
    assert_eq!(
        page.recoveries, 1,
        "接不上任何断开的 recovered 不计数，否则会出现「0 断 1 恢复」"
    );
    assert_eq!(page.recovery_avg_ms, Some(3000));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_share_log_keeps_only_that_share_in_time_order() {
    let dir = scratch(
        "share-log",
        Some(concat!(
            "{\"at\":1,\"host\":\"nas\",\"share\":\"media\",\"what\":\"connected\"}\n",
            "{\"at\":2,\"host\":\"nas\",\"share\":\"media\",\"what\":\"warn: 挂载点被占用\"}\n",
            "{\"at\":3,\"host\":\"nas\",\"share\":\"other\",\"what\":\"dropout\"}\n",
            "{\"at\":4,\"host\":\"nas\",\"share\":\"media\",\"what\":\"recovered\"}\n"
        )),
    );

    let rows = read_share_log(&dir, "nas", "media", 10);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].kind, "connected");
    assert_eq!(rows[1].kind, "warn");
    assert_eq!(rows[1].text, "挂载点被占用");
    assert_eq!(rows[2].at, 4, "按时间正序，收尾是最新一条");

    let tail = read_share_log(&dir, "nas", "media", 2);
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0].at, 2);
    assert_eq!(tail[1].at, 4);

    let _ = fs::remove_dir_all(&dir);
}
