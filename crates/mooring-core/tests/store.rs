//! 落盘：意图表与时间线。
//!
//! 这一层错得很安静：意图表读成「挂载」，用户弹出去的卷会在下次启动时回来；写成半截，
//! 整份表失效，全都回来。所以这里的用例围着两个字：认得出谁是谁、坏掉时别乱猜。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use mooring_core::engine::Recorder;
use mooring_core::store::{FileRecorder, Intents};
use mooring_core::{Goal, Intent, MountFact, Timeline};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// 一个用完就删的目录。测试之间不共享路径，免得上一次留下的意图影响下一次。
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("mooring-store-{tag}-{seq}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建不出临时目录");
        Scratch(dir)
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

fn goal(host: &str, share: &str) -> Goal {
    Goal {
        host: host.to_string(),
        share: share.to_string(),
        username: "someone".to_string(),
        mountpoint: PathBuf::from("/mnt/a"),
    }
}

// ── 意图表 ────────────────────────────────────────────────────────────

#[test]
fn a_missing_file_means_first_run_not_a_failure() {
    let scratch = Scratch::new("missing");
    let intents = Intents::load(scratch.path());
    assert!(!intents.is_damaged(), "没有文件不算坏");
    assert_eq!(intents.of(&goal("nas", "media")), Intent::Mounted);
}

#[test]
fn an_intent_survives_a_round_trip() {
    let scratch = Scratch::new("roundtrip");
    let mut intents = Intents::load(scratch.path());
    intents.set(&goal("nas", "media"), Intent::Unmounted);
    intents.set(&goal("nas", "backup"), Intent::Mounted);
    intents.save(scratch.path()).expect("应当写得进去");

    let again = Intents::load(scratch.path());
    assert_eq!(again.of(&goal("nas", "media")), Intent::Unmounted);
    assert_eq!(again.of(&goal("nas", "backup")), Intent::Mounted);
    // 表里没有的目标按「该挂着」处理。
    assert_eq!(again.of(&goal("nas", "other")), Intent::Mounted);
}

#[test]
fn the_key_is_the_share_not_the_position() {
    let scratch = Scratch::new("key");
    let mut intents = Intents::load(scratch.path());
    intents.set(&goal("nas", "media"), Intent::Unmounted);
    intents.save(scratch.path()).expect("应当写得进去");

    // 配置顺序变了：同一个共享换到第一条，意图必须还跟着它，而不是跟着序号。
    let reordered = Intents::load(scratch.path());
    assert_eq!(reordered.of(&goal("nas", "media")), Intent::Unmounted);
    assert_eq!(reordered.of(&goal("nas", "backup")), Intent::Mounted);
}

#[test]
fn changing_the_mountpoint_does_not_lose_the_intent() {
    let scratch = Scratch::new("mountpoint");
    let mut intents = Intents::load(scratch.path());
    intents.set(&goal("nas", "media"), Intent::Unmounted);
    intents.save(scratch.path()).expect("应当写得进去");

    // 盘符从 Z: 改成 Y: 属于同一件事，不该让用户再点一次「解缆」。
    let mut moved = goal("nas", "media");
    moved.mountpoint = PathBuf::from("Y:");
    assert_eq!(Intents::load(scratch.path()).of(&moved), Intent::Unmounted);
}

#[test]
fn the_host_part_is_case_insensitive() {
    let scratch = Scratch::new("case");
    let mut intents = Intents::load(scratch.path());
    intents.set(&goal("NAS", "Media"), Intent::Unmounted);
    intents.save(scratch.path()).expect("应当写得进去");

    let again = Intents::load(scratch.path());
    assert_eq!(again.of(&goal("nas", "media")), Intent::Unmounted);
}

#[test]
fn a_damaged_file_makes_everything_stay_put() {
    let scratch = Scratch::new("damaged");
    fs::write(scratch.path().join("intent.tsv"), [0xff, 0xfe, 0x00]).expect("应当写得进去");

    let intents = Intents::load(scratch.path());
    assert!(intents.is_damaged(), "读不出来要认账");
    // 宁可不动，也不替用户把卷挂回去：误判成「解缆」只是没动作，用户看得见。
    assert_eq!(intents.of(&goal("nas", "media")), Intent::Unmounted);
}

#[test]
fn one_broken_line_does_not_take_the_whole_table_down() {
    let scratch = Scratch::new("badline");
    fs::write(
        scratch.path().join("intent.tsv"),
        "nas\tmedia\tunmounted\n只一列\n\n# 注释\nnas\tbackup\tmounted\n",
    )
    .expect("应当写得进去");

    let intents = Intents::load(scratch.path());
    assert!(!intents.is_damaged());
    assert_eq!(intents.of(&goal("nas", "media")), Intent::Unmounted);
    assert_eq!(intents.of(&goal("nas", "backup")), Intent::Mounted);
}

#[test]
fn an_unknown_verb_is_ignored_instead_of_guessed() {
    let scratch = Scratch::new("verb");
    fs::write(
        scratch.path().join("intent.tsv"),
        "nas\tmedia\tmaybe\nnas\tbackup\tunmounted\n",
    )
    .expect("应当写得进去");
    let intents = Intents::load(scratch.path());
    // 认不出就当没写过：按配置本意挂着，而不是猜一个相反的值。
    assert_eq!(intents.of(&goal("nas", "media")), Intent::Mounted);
    assert_eq!(intents.of(&goal("nas", "backup")), Intent::Unmounted);
}

#[test]
fn saving_leaves_no_temporary_file_behind() {
    let scratch = Scratch::new("tmp");
    let mut intents = Intents::load(scratch.path());
    intents.set(&goal("nas", "media"), Intent::Unmounted);
    intents.save(scratch.path()).expect("应当写得进去");
    intents.save(scratch.path()).expect("再写一次也该成功");

    let leftovers: Vec<_> = fs::read_dir(scratch.path())
        .expect("读得到目录")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "改名之后不该留下临时文件：{leftovers:?}");
}

// ── 记账 ──────────────────────────────────────────────────────────────

#[test]
fn an_intent_click_lands_on_disk_before_it_is_announced() {
    let scratch = Scratch::new("recorder");
    let recorder = FileRecorder::open(scratch.path());
    recorder.intent(&goal("nas", "media"), Intent::Unmounted);

    // 重新打开一次，模拟进程重启：磁盘上那份必须已经是「解缆」。
    let reopened = FileRecorder::open(scratch.path());
    assert_eq!(reopened.intent_of(&goal("nas", "media")), Intent::Unmounted);
    assert!(recorder.take_error().is_none(), "不该有写入错误");

    let timeline = fs::read_to_string(scratch.path().join("timeline.jsonl")).expect("时间线该有");
    assert!(timeline.contains("\"what\":\"intent: unmounted\""), "{timeline}");
}

#[test]
fn the_timeline_is_one_json_object_per_line() {
    let scratch = Scratch::new("timeline");
    let recorder = FileRecorder::open(scratch.path());
    recorder.timeline(&goal("nas", "media"), Timeline::Dropout);
    recorder.timeline(&goal("nas", "media"), Timeline::Recovered);
    recorder.warn(&goal("nas", "media"), "清障失败");

    let text = fs::read_to_string(scratch.path().join("timeline.jsonl")).expect("时间线该有");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].starts_with('{') && lines[0].ends_with('}'), "{}", lines[0]);
    assert!(lines[0].contains("\"what\":\"dropout\""), "{}", lines[0]);
    assert!(lines[1].contains("\"what\":\"recovered\""), "{}", lines[1]);
    assert!(lines[2].contains("清障失败"), "{}", lines[2]);
    // 每条都要带时间与身份，否则排查时不知道是谁在什么时候。
    assert!(lines[0].contains("\"at\":1"), "{}", lines[0]);
    assert!(lines[0].contains("\"host\":\"nas\""), "{}", lines[0]);
    assert!(lines[0].contains("\"share\":\"media\""), "{}", lines[0]);
}

#[test]
fn a_quote_in_a_share_name_does_not_break_the_line() {
    let scratch = Scratch::new("escape");
    let recorder = FileRecorder::open(scratch.path());
    recorder.warn(&goal("nas", "we\"ird\\name"), "说了 \"一句\"");

    let text = fs::read_to_string(scratch.path().join("timeline.jsonl")).expect("时间线该有");
    let line = text.lines().next().expect("应当有一行");
    // 转义之后仍然是「一行一个对象」：引号不能把后面的字段切出去。
    assert!(line.contains("we\\\"ird\\\\name"), "{line}");
    assert_eq!(line.matches('{').count(), 1, "{line}");
}

#[test]
fn a_directory_that_cannot_be_created_only_reports_an_error() {
    // 用一个已存在的文件当目录：建不出来，但巡检不该因此崩溃。
    let scratch = Scratch::new("blocked");
    let blocked = scratch.path().join("not-a-dir");
    fs::write(&blocked, b"x").expect("应当写得进去");

    let recorder = FileRecorder::open(&blocked);
    recorder.timeline(&goal("nas", "media"), Timeline::Dropout);
    assert!(
        recorder.take_error().is_some(),
        "写不进去要能报出来，不能静默"
    );
}

// ── 挂载清单：给外部程序读的事实 ────────────────────────────────────

/// 外部程序只认这个文件：按 `(host, share)` 拿到挂载点与「在不在挂载表里」，
/// 不需要猜路径，也不该拿目录存在当判据。
#[test]
fn the_mount_list_is_a_fact_sheet_for_other_programs() {
    let scratch = Scratch::new("mounts");
    let recorder = FileRecorder::open(scratch.path());
    recorder.mounts(
        &[
            MountFact {
                host: "NAS".to_string(),
                share: "media".to_string(),
                mountpoint: PathBuf::from("/mnt/a"),
                mounted: true,
            },
            MountFact {
                host: "nas".to_string(),
                share: "archive".to_string(),
                mountpoint: PathBuf::from("/mnt/b"),
                mounted: false,
            },
        ],
        true,
    );

    let text = fs::read_to_string(scratch.path().join("mounts.json")).expect("应当写出来");
    assert!(text.starts_with("{\"version\":1,\"at\":"), "{text}");
    assert!(text.contains("\"table_ok\":true"), "{text}");
    assert!(text.contains("\"share\":\"media\"") && text.contains("\"mounted\":true"), "{text}");
    assert!(text.contains("\"share\":\"archive\"") && text.contains("\"mounted\":false"), "{text}");
    assert!(
        !scratch.path().join("mounts.tmp").exists(),
        "临时文件不该留在目录里"
    );
}

/// 挂载表读不到时写 `table_ok:false`，而不是把每条都写成未挂载：
/// 外部拿「未知」当「没挂」，会去做一次本不该发生的挂载。
#[test]
fn an_unreadable_table_is_published_as_unknown_not_unmounted() {
    let scratch = Scratch::new("mounts-unknown");
    let recorder = FileRecorder::open(scratch.path());
    recorder.mounts(&[], false);
    let text = fs::read_to_string(scratch.path().join("mounts.json")).expect("应当写出来");
    assert!(text.contains("\"table_ok\":false"), "{text}");
    assert!(text.contains("\"mounts\":[]"), "{text}");
}

#[test]
fn the_same_warning_is_written_once_per_streak() {
    let scratch = Scratch::new("warn-dedupe");
    let recorder = FileRecorder::open(scratch.path());
    let nas = goal("nas", "media");

    // 退避期间同一条原因会被反复报出来，落盘只该留一次。
    recorder.warn(&nas, "连接失败：错误码 53（找不到网络路径）");
    recorder.warn(&nas, "连接失败：错误码 53（找不到网络路径）");

    let once = fs::read_to_string(scratch.path().join("timeline.jsonl")).expect("时间线该有");
    assert_eq!(once.lines().count(), 1, "{once}");

    // 原因变了要重新可见：用户据此判断「这次为什么还是不通」。
    recorder.warn(&nas, "连接失败：错误码 1219（凭据冲突）");
    let twice = fs::read_to_string(scratch.path().join("timeline.jsonl")).expect("时间线该有");
    assert_eq!(twice.lines().count(), 2, "{twice}");

    // 连上之后再失败一次，同一条原因必须重新出现，不能被历史吞掉。
    recorder.timeline(&nas, Timeline::Connected);
    recorder.warn(&nas, "连接失败：错误码 1219（凭据冲突）");
    let thrice = fs::read_to_string(scratch.path().join("timeline.jsonl")).expect("时间线该有");
    assert_eq!(thrice.lines().count(), 4, "{thrice}");
}
