//! 共享日志的配对规则。
//!
//! 排列顺序靠人看是看不出来的：读错顺序就会把最新一条当成最早一条。
//! 放在外部测试文件里，改判定就得同时改这里。

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use super::read_share_log;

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
