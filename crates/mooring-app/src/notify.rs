//! 状态变化的系统通知。
//!
//! 只报三种事：掉线、需处理、回来。每次探测成功不是新闻——那是常态，按探测间隔弹一次
//! 等于把通知功能关掉。这条判断写在 `describe` 里，界面上的文案也照它说。
//!
//! 观察在后台线程里做，不靠界面轮询：窗口被关掉（只关闭不退出）或者前端需处理时，
//! 掉线仍然该被说出来。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use tauri_plugin_notification::NotificationExt;

use crate::dto::{SnapshotView, TargetView};
use crate::host::Host;

/// 每秒看一次。探测最短间隔是十五秒，比这更密没有意义，但代价也只是读一次快照。
const POLL: Duration = Duration::from_secs(1);

/// 一条该发出去的通知。
#[derive(Debug, PartialEq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

/// 开一个观察线程。
pub fn spawn(host: Arc<Host>, app: tauri::AppHandle) {
    thread::spawn(move || {
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        loop {
            thread::sleep(POLL);
            let snapshot = host.snapshot();
            if !snapshot.notify {
                // 关着的时候不记账：重开之后按当时看到的状态起算，不补发关掉期间的变化。
                seen.clear();
                continue;
            }
            for notice in observe(&mut seen, &snapshot) {
                // 发不出去不重试也不弹自己的对话框：系统里关掉通知的人，我们要尊重。
                // 但要在终端留一行，否则"没收到"和"没发"看起来一模一样。
                if let Err(err) = app
                    .notification()
                    .builder()
                    .title(&notice.title)
                    .body(&notice.body)
                    .show()
                {
                    eprintln!("通知没发出去：{err}");
                }
            }
        }
    });
}

/// 发一条固定内容，只给调试构建用：系统里到底收不收得到，看不出来就只能靠猜。
pub fn probe(app: &tauri::AppHandle) {
    let notice = Notice {
        title: "Mooring 通知测试".to_string(),
        body: "看到这条说明通知已经接通".to_string(),
    };
    if let Err(err) = app
        .notification()
        .builder()
        .title(&notice.title)
        .body(&notice.body)
        .show()
    {
        eprintln!("通知没发出去：{err}");
    }
}

/// 比对一次快照，返回这次该弹的通知。
///
/// 第一次看到某个目标是只记账不报：进程刚起来时本来就在已断开的目标，不是「刚刚掉了」，
/// 报了会让人以为是这次启动造成的。
pub fn observe(seen: &mut BTreeMap<String, String>, snapshot: &SnapshotView) -> Vec<Notice> {
    let mut out = Vec::new();
    for target in &snapshot.targets {
        if let Some(previous) = seen.get(&target.id) {
            if *previous != target.state {
                if let Some(notice) = describe(target, previous) {
                    out.push(notice);
                }
            }
        }
        seen.insert(target.id.clone(), target.state.clone());
    }
    // 被停用或被删掉的目标不再留在表里，否则换个同名 id 回来会被当成没变过。
    seen.retain(|id, _| snapshot.targets.iter().any(|target| &target.id == id));
    out
}

/// 一组状态变化要不要说话、说什么。
fn describe(target: &TargetView, previous: &str) -> Option<Notice> {
    let name = &target.label;
    let (title, body) = match target.state.as_str() {
        "adrift" => (
            format!("{name} 已断开"),
            format!("{}，正在按间隔重试", reason(target.last.as_deref())),
        ),
        "snagged" => (
            format!("{name} 需处理"),
            "已暂停自动重试。请检查挂载点或凭据后重试。".to_string(),
        ),
        // 自动恢复一定经过 hauling，从它到 moored 才算「刚回来」；手动挂载走同一条路。
        "moored" if matches!(previous, "adrift" | "hauling" | "snagged") => (
            format!("{name} 已恢复挂载"),
            "探测通过，已经挂载".to_string(),
        ),
        _ => return None,
    };
    Some(Notice { title, body })
}

/// 探测结论的白话。界面上的「为什么」也用它，两处说的是同一件事。
fn reason(last: Option<&str>) -> &'static str {
    match last {
        Some("hang") => "探测无响应",
        Some("host") => "主机不可达",
        Some("share") => "服务器上没有这个共享",
        Some("auth") => "凭据被拒",
        Some("ok") => "上一次探测还是通的",
        _ => "探测未通过",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::TargetMeta;

    fn target(id: &str, state: &str, last: Option<&str>) -> TargetView {
        TargetView {
            id: id.into(),
            name: String::new(),
            label: format!("Share-{id}"),
            host: "nas.lan".into(),
            share: format!("Share-{id}"),
            mount: "/Volumes/share".into(),
            user: "someone".into(),
            state: state.into(),
            fails: 0,
            auths: 0,
            mounted: state == "moored",
            busy: false,
            probes: 1,
            next: None,
            last: last.map(str::to_string),
            last_ms: None,
            last_mount: None,
            elsewhere: None,
            series: Vec::new(),
            interval: 15,
            auto_mount: true,
            intent: "mounted".into(),
            total_bytes: None,
            free_bytes: None,
        }
    }

    fn snapshot(targets: Vec<TargetView>) -> SnapshotView {
        SnapshotView {
            version: "0.test".into(),
            platform: "test".into(),
            degraded: None,
            config_path: "/tmp/mooring.json".into(),
            state_dir: "/tmp".into(),
            uptime: 1,
            targets,
            disabled: Vec::<TargetMeta>::new(),
            notify: true,
        }
    }

    #[test]
    fn the_first_look_never_speaks() {
        // 启动时就已经已断开：那是现状，不是刚发生的事。
        let mut seen = BTreeMap::new();
        let first = snapshot(vec![target("a", "adrift", Some("host"))]);
        assert!(observe(&mut seen, &first).is_empty());
    }

    #[test]
    fn dropping_off_is_reported_once() {
        let mut seen = BTreeMap::new();
        observe(&mut seen, &snapshot(vec![target("a", "moored", Some("ok"))]));

        let off = observe(&mut seen, &snapshot(vec![target("a", "adrift", Some("host"))]));
        assert_eq!(off.len(), 1);
        assert!(off[0].title.contains("已断开"), "标题该说断开：{}", off[0].title);
        assert!(off[0].body.contains("主机不可达"), "正文该给原因：{}", off[0].body);

        // 还是已断开：不能每次比对都弹一遍。
        let again = observe(&mut seen, &snapshot(vec![target("a", "adrift", Some("host"))]));
        assert!(again.is_empty(), "同一个状态不该重复通知");
    }

    #[test]
    fn staying_healthy_is_silent() {
        let mut seen = BTreeMap::new();
        observe(&mut seen, &snapshot(vec![target("a", "moored", Some("ok"))]));
        assert!(observe(&mut seen, &snapshot(vec![target("a", "moored", Some("ok"))])).is_empty());
    }

    #[test]
    fn reeling_back_in_counts_as_recovery() {
        // 自动恢复会先经过 hauling 再落到 moored，中间那一步不能把后面的「回来了」吃掉。
        let mut seen = BTreeMap::new();
        observe(&mut seen, &snapshot(vec![target("a", "adrift", Some("host"))]));
        observe(&mut seen, &snapshot(vec![target("a", "hauling", Some("ok"))]));
        let back = observe(&mut seen, &snapshot(vec![target("a", "moored", Some("ok"))]));
        assert_eq!(back.len(), 1);
        assert!(back[0].title.contains("已恢复挂载"), "标题该说回来：{}", back[0].title);
    }

    #[test]
    fn a_crashing_credential_says_so() {
        let mut seen = BTreeMap::new();
        observe(&mut seen, &snapshot(vec![target("a", "moored", Some("ok"))]));
        let stuck = observe(&mut seen, &snapshot(vec![target("a", "snagged", Some("auth"))]));
        assert_eq!(stuck.len(), 1);
        assert!(stuck[0].body.contains("凭据"), "正文该说凭据：{}", stuck[0].body);
    }

    #[test]
    fn a_removed_target_is_forgotten() {
        // 停用之后又被启用：应当当成新的一轮，不能拿停用前的状态比。
        let mut seen = BTreeMap::new();
        observe(&mut seen, &snapshot(vec![target("a", "moored", Some("ok"))]));
        observe(&mut seen, &snapshot(vec![]));
        let back = observe(&mut seen, &snapshot(vec![target("a", "adrift", Some("host"))]));
        assert!(back.is_empty(), "重新出现的目标先只记账");
    }
}
