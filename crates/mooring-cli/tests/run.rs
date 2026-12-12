//! 计划与主循环：配置怎么变成目标、跑起来会不会自己停。
//!
//! 这里不验判定（那是 `mooring-core` 的事），只验装配：停用的目标真的没被带上、配置里的
//! 初始意图只播种一次、跑到点会自己收工。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use mooring_cli::{parse, plan, serve};
use mooring_core::store::Intents;
use mooring_core::{
    EventPoll, EventSource, Goal, MountEntry, MountOutcome, Platform, ProbeOutcome, Target,
    UnmountOutcome,
};

static SEQ: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("mooring-cli-{tag}-{seq}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        Scratch(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 假平台：主机一律不可达。不会去挂任何东西，测试因此不碰真磁盘。
struct Unreachable;

impl Platform for Unreachable {
    fn probe(&self, _target: &Target<'_>, _timeout: Duration) -> ProbeOutcome {
        ProbeOutcome::HostDown
    }
    fn mount(&self, _target: &Target<'_>, _timeout: Duration) -> MountOutcome {
        MountOutcome::Other("主机不可达".into())
    }
    fn unmount(&self, _mountpoint: &Path, _timeout: Duration) -> UnmountOutcome {
        UnmountOutcome::Failed
    }
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        Some(Vec::new())
    }
    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(Never)
    }
}

struct Never;

impl EventSource for Never {
    fn poll(&self, _wait: Duration) -> EventPoll {
        EventPoll::Closed
    }
}

const CONFIG: &str = r#"{
  "targets": [
    {"id":"live","host":"nas","share":"media","mountpoint":"/mnt/media"},
    {"id":"off","host":"nas2","share":"other","mountpoint":"/mnt/other","enabled":false},
    {"id":"chatty","host":"nas3","share":"quiet","mountpoint":"/mnt/quiet",
     "intent":"unmounted","auto_mount":false,"interval":30}
  ]
}"#;

#[test]
fn a_disabled_target_never_reaches_the_scheduler() {
    let scratch = Scratch::new("plan");
    let config = parse(CONFIG).expect("配置应当有效");
    let plan = plan(&config, scratch.path()).expect("应当能准备");

    assert_eq!(plan.ids, vec!["live", "chatty"], "停用的目标不该被带上");
    assert_eq!(plan.goals.len(), 2);
    assert_eq!(plan.policies[1].base(), Duration::from_secs(30), "档位要跟着目标走");
}

#[test]
fn the_initial_intent_is_seeded_once_and_then_left_alone() {
    let scratch = Scratch::new("seed");
    let config = parse(CONFIG).expect("配置应当有效");

    let first = plan(&config, scratch.path()).expect("应当能准备");
    let quiet = Goal {
        host: "nas3".to_string(),
        share: "quiet".to_string(),
        username: String::new(),
        mountpoint: PathBuf::from("/mnt/quiet"),
    };
    // 配置写了 intent=unmounted，第一次就落成状态。
    assert_eq!(first.intents.of(&quiet), mooring_core::Intent::Unmounted);

    // 人后来手动改回「要挂」：再启动不能被配置里的旧值覆盖。
    let mut changed = Intents::load(scratch.path());
    changed.set(&quiet, mooring_core::Intent::Mounted);
    changed.save(scratch.path()).expect("应当写得进去");

    let second = plan(&config, scratch.path()).expect("应当能准备");
    assert_eq!(
        second.intents.of(&quiet),
        mooring_core::Intent::Mounted,
        "状态文件里的值优先于配置"
    );
}

/// `auto_mount=false` 不再等于「用户解缆」：意图照配置播种，闸门落在策略上。
/// 旧写法把两者混成一个字段，结果是「手动挂载」的目标既不巡检、也不回答在不在线。
#[test]
fn a_target_with_auto_mount_off_keeps_its_intent_and_gets_a_manual_policy() {
    let scratch = Scratch::new("autmount");
    let config = parse(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a","auto_mount":false}]}"#,
    )
    .expect("配置应当有效");
    let plan = plan(&config, scratch.path()).expect("应当能准备");
    assert_eq!(
        plan.intents.of(&plan.goals[0]),
        mooring_core::Intent::Mounted,
        "意图表达「想挂」，auto_mount 只决定程序能不能自己挂"
    );
    assert!(!plan.policies[0].auto_mount, "自动挂载应当被策略关掉");
}

/// 全停用不是「坏配置」：准备阶段照样给一份空计划，界面要能列出停用项、再让人启用。
/// 「空计划不能跑巡检」由 `mooring run` 入口拦，不在准备阶段拦。
#[test]
fn a_config_with_everything_disabled_prepares_an_empty_plan() {
    let scratch = Scratch::new("none");
    let config = parse(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a","enabled":false}]}"#,
    )
    .expect("配置应当有效");
    let plan = plan(&config, scratch.path()).expect("全停用也该准备得出来");
    assert!(plan.goals.is_empty());
    assert!(plan.policies.is_empty());
}

#[test]
fn a_timed_run_stops_by_itself() {
    let scratch = Scratch::new("serve");
    let config = parse(CONFIG).expect("配置应当有效");
    let plan = plan(&config, scratch.path()).expect("应当能准备");

    let mut out: Vec<u8> = Vec::new();
    serve(
        Unreachable,
        plan,
        Some(Duration::from_millis(1200)),
        Duration::from_millis(400),
        &mut out,
    )
    .expect("跑起来不该出错");

    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("启动"), "{text}");
    assert!(text.contains("到点"), "到点要自己收工：{text}");
    // 两个目标都够不着，一定停在脱缆，且开始计时。
    assert!(text.contains("Adrift"), "{text}");
    assert!(text.contains("live") && text.contains("chatty"), "{text}");
    // 状态一变就打一行：从无到脱缆这件事必须被看见。
    assert!(text.contains("* ["), "状态变化要有标记行：{text}");
}

#[test]
fn a_chatty_target_keeps_asking_faster_than_a_quiet_one() {
    // 两档间隔都写进计划，别在装配时被抹平成同一个值。
    let scratch = Scratch::new("interval");
    let config = parse(
        r#"{"targets":[
            {"id":"fast","host":"h","share":"a","mountpoint":"/mnt/a","interval":15},
            {"id":"slow","host":"h","share":"b","mountpoint":"/mnt/b","interval":30}
        ]}"#,
    )
    .expect("配置应当有效");
    let plan = plan(&config, scratch.path()).expect("应当能准备");
    assert_eq!(plan.policies[0].base(), Duration::from_secs(15));
    assert_eq!(plan.policies[1].base(), Duration::from_secs(30));
}

/// 旧版把 `auto_mount=false` 播种成「解缆」，目标连巡检都停了；新语义是挂载闸门。
/// 迁移只能做一次：用户升级后再手动解缆，不能被下一次启动改回去。
#[test]
fn an_old_unmoored_manual_target_is_migrated_once() {
    let scratch = Scratch::new("manual-migrate");
    let config = parse(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a","auto_mount":false}]}"#,
    )
    .expect("配置应当有效");
    let goal = Goal {
        host: "h".to_string(),
        share: "s".to_string(),
        username: String::new(),
        mountpoint: PathBuf::from("/mnt/a"),
    };
    let mut intents = Intents::load(scratch.path());
    intents.set(&goal, mooring_core::Intent::Unmounted);
    intents.save(scratch.path()).expect("写得进去");

    let first = plan(&config, scratch.path()).expect("应当能准备");
    assert_eq!(
        first.intents.of(&goal),
        mooring_core::Intent::Mounted,
        "旧播种应当被拨回挂载"
    );
    assert!(!first.policies[0].auto_mount, "迁移不改变手动闸门");

    let mut again = first.intents.clone();
    again.set(&goal, mooring_core::Intent::Unmounted);
    again.save(scratch.path()).expect("写得进去");
    let second = plan(&config, scratch.path()).expect("应当能准备");
    assert_eq!(
        second.intents.of(&goal),
        mooring_core::Intent::Unmounted,
        "标记写下之后，用户自己解缆不得被迁移覆盖"
    );
}
