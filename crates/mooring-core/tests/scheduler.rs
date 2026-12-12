//! 调度：谁该在什么时候探、探的时候能不能动手、动作和探针会不会互相堵住。
//!
//! 时间由测试给，一次调用把时钟拨到任意位置，不必等十五秒。这里锁的是四条约束：
//! 同一目标同时只有一个探针在途、探针与动作不并发、停手的目标不再建会话、
//! 缓存窗按「结论有多旧」算而不是按「离下次到点还有多久」。

use std::path::PathBuf;
use std::time::Duration;

use mooring_core::{
    Command, Goal, Interval, Intent, MountOutcome, Policy, ProbeOutcome, Scheduler, State,
    SystemEvent, TargetId, Tick, Timeline, UnmountOutcome, UserAction,
};

fn goal(host: &str, mountpoint: &str) -> Goal {
    Goal {
        host: host.to_string(),
        share: "media".to_string(),
        username: "someone".to_string(),
        mountpoint: PathBuf::from(mountpoint),
    }
}

fn secs(n: u64) -> Tick {
    Tick::from_millis(n * 1000)
}

fn two_goals() -> Scheduler {
    Scheduler::new(
        vec![goal("nas", "/mnt/a"), goal("nas", "/mnt/b")],
        Policy::new(Interval::Secs15),
    )
}

/// 两个目标，且挂载表说它们都还挂着。从这里探针成功才是「回到已挂载」。
fn two_mounted() -> Scheduler {
    let mut sched = two_goals();
    sched.on_table(Tick::ZERO, |_| true);
    sched
}

/// 找出这一批指令里的探针，按目标序号给出。
fn probed(commands: &[Command]) -> Vec<usize> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Probe(id) => Some(id.0),
            _ => None,
        })
        .collect()
}

/// 走到「卡住」：三次认证被拒。返回时目标已在 `Snagged`。
fn snag(sched: &mut Scheduler, id: TargetId) {
    let mut at = Tick::ZERO;
    sched.tick(at);
    for attempt in 0..3 {
        sched.on_probe(at, id, ProbeOutcome::AuthRejected);
        if attempt < 2 {
            at = sched.next_probe(id).expect("还会再试");
            sched.tick(at);
        }
    }
    assert_eq!(sched.state(id), State::Snagged);
}

// ── 起步与到点 ────────────────────────────────────────────────────────

#[test]
fn every_target_is_probed_once_at_start() {
    let mut sched = two_goals();
    let commands = sched.tick(Tick::ZERO);
    assert_eq!(probed(&commands), vec![0, 1], "按配置顺序发，界面才不会跳");
    assert!(sched.is_busy(TargetId(0)));
}

#[test]
fn a_target_already_being_probed_gets_no_second_probe() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    // 同一个时刻再走一轮：两条都还在途，不许再发。
    assert!(probed(&sched.tick(Tick::ZERO)).is_empty());
}

#[test]
fn nothing_is_due_before_the_next_slot() {
    let mut sched = two_mounted();
    sched.tick(Tick::ZERO);
    sched.on_probe(secs(1), TargetId(0), ProbeOutcome::Ok);
    assert_eq!(sched.next_probe(TargetId(0)), Some(secs(16)));
    assert!(sched.tick(secs(15)).is_empty(), "差一秒也不许探");
}

#[test]
fn next_wake_is_the_earliest_slot_among_polled_targets() {
    let mut sched = two_mounted();
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok); // 十五秒后
    sched.on_probe(secs(2), TargetId(1), ProbeOutcome::Ok); // 十七秒后
    assert_eq!(sched.next_wake(), Some(secs(15)));
}

// ── 在途与并发 ────────────────────────────────────────────────────────

#[test]
fn a_probe_that_never_returns_counts_as_a_failure_not_as_a_new_probe() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    // 到点了，但上一个还没回来。
    let commands = sched.tick(secs(15));
    assert!(probed(&commands).is_empty(), "在途时不许再起一个");
    assert_eq!(sched.fails(TargetId(0)), 1, "没回来本身要算一次失败");
    assert_eq!(sched.state(TargetId(0)), State::Adrift);
    assert!(sched.is_busy(TargetId(0)), "那一个确实还压着");
    assert_eq!(sched.next_probe(TargetId(0)), Some(secs(30)), "按退避往后排");
}

#[test]
fn a_late_result_still_lands_and_releases_the_slot() {
    let mut sched = two_mounted();
    sched.tick(Tick::ZERO);
    sched.tick(secs(15)); // 判一次「没回来」
    sched.on_probe(secs(20), TargetId(0), ProbeOutcome::Ok);
    assert!(!sched.is_busy(TargetId(0)), "迟到的结论也要把在途标记清掉");
    assert!(
        sched.next_probe(TargetId(0)).is_some(),
        "清掉之后必须重新排期，否则这个目标再也不探"
    );
    assert_eq!(sched.fails(TargetId(0)), 0, "这一次是真成功，计数归零");
}

#[test]
fn no_probe_is_dispatched_while_an_action_is_running() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    // 服务器答了、卷不在 → 进入恢复作业，发挂载。
    let commands = sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    assert!(matches!(commands.last(), Some(Command::Mount(TargetId(0)))));
    assert!(sched.is_busy(TargetId(0)));
    // 挂载在途时到点：不许探，也不许把动作再发一遍。
    let commands = sched.tick(secs(30));
    assert!(!commands.iter().any(|c| matches!(c, Command::Probe(TargetId(0)))));
    assert_eq!(sched.next_probe(TargetId(0)), None, "动作结束前没有探期");
}

#[test]
fn an_action_in_flight_never_issues_a_second_one() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    // 挂载还没回来，用户又点了一次重试：不许再发一条挂载。
    let commands = sched.on_user(Tick::ZERO, TargetId(0), UserAction::Retry);
    assert!(!commands
        .iter()
        .any(|command| matches!(command, Command::Mount(_) | Command::Teardown(_))));
}

#[test]
fn a_network_change_never_starts_a_second_probe_while_one_is_in_flight() {
    let mut sched = two_goals();
    let first = sched.tick(Tick::ZERO); // 两条探针都在途
    assert_eq!(probed(&first), vec![0, 1]);
    assert!(sched.is_busy(TargetId(0)), "第一条应当在途");
    let commands = sched.on_system_all(Tick::ZERO, SystemEvent::NetworkChanged);
    assert!(
        probed(&commands).is_empty(),
        "探针还在途，网络变化只该把下一次提前，不该再开一个：同时两个会话问同一件事 {commands:?}"
    );
    // 状态不变：一次抖动不该把「掉线次数」灌成噪音。
    assert_eq!(sched.state(TargetId(0)), State::Adrift);
}

// ── 缓存窗 ────────────────────────────────────────────────────────────

#[test]
fn a_recent_result_from_the_same_host_is_reused() {
    let mut sched = two_mounted();
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok); // 十五秒后
    sched.on_probe(secs(2), TargetId(1), ProbeOutcome::Ok); // 十七秒后
    assert_eq!(probed(&sched.tick(secs(16))), vec![0], "两个都该探");
    sched.on_probe(secs(16), TargetId(0), ProbeOutcome::Ok);
    // 十七秒：第二个到点，但一秒前刚问过同一台主机。
    let commands = sched.tick(secs(17));
    assert!(
        probed(&commands).is_empty(),
        "同一台主机一秒内不该再建一次会话"
    );
    assert_eq!(sched.next_probe(TargetId(1)), Some(secs(32)), "复用也要接着排");
}

#[test]
fn a_stale_result_is_not_reused() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    sched.on_table(Tick::ZERO, |_| true);
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    // 十六秒后再探，而缓存是十六秒前的，超出十秒的窗。
    assert_eq!(probed(&sched.tick(secs(16))), vec![0]);
}

#[test]
fn another_host_is_never_reused() {
    let mut sched = Scheduler::new(
        vec![goal("nas-a", "/mnt/a"), goal("nas-b", "/mnt/b")],
        Policy::new(Interval::Secs15),
    );
    sched.on_table(Tick::ZERO, |_| true);
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    sched.on_probe(secs(2), TargetId(1), ProbeOutcome::Ok);
    sched.tick(secs(15));
    sched.on_probe(secs(15), TargetId(0), ProbeOutcome::Ok);
    // 十七秒第二个到点，主机不同，必须自己探。
    assert_eq!(probed(&sched.tick(secs(17))), vec![1]);
}

// ── 挂载表 ────────────────────────────────────────────────────────────

#[test]
fn a_volume_that_disappears_by_itself_sends_the_target_adrift() {
    let mut sched = two_mounted();
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    assert_eq!(sched.state(TargetId(0)), State::Moored);

    let commands = sched.on_table(secs(2), |id| id.0 != 0);
    assert_eq!(sched.state(TargetId(0)), State::Adrift);
    assert!(!sched.mounted(TargetId(0)));
    assert!(
        probed(&commands).is_empty(),
        "消失只改状态与下次时刻，探针由下一轮按到点发"
    );
    assert_eq!(sched.next_probe(TargetId(0)), Some(secs(17)));
}

#[test]
fn a_volume_we_are_unmounting_ourselves_is_not_a_vanishing() {
    let mut sched = two_mounted();
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    // 用户点了停用：先卸再停，卸载在途时表里先空了。
    sched.on_user(secs(2), TargetId(0), UserAction::Disable);
    sched.on_table(secs(2), |id| id.0 != 0);
    assert_eq!(sched.state(TargetId(0)), State::Unmoored);
}

// ── 恢复作业 ──────────────────────────────────────────────────────────

#[test]
fn hauling_mounts_directly_when_the_path_is_empty() {
    let mut sched = two_goals();
    sched.on_table(Tick::ZERO, |_| false);
    sched.tick(Tick::ZERO);
    let commands = sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    assert_eq!(sched.state(TargetId(0)), State::Hauling);
    assert_eq!(commands.last(), Some(&Command::Mount(TargetId(0))));
}

#[test]
fn a_manual_retry_on_a_still_mounted_path_clears_it_first() {
    // 卷还在，但那一条其实已经不通了。人工重试是唯一会先去清障的入口。
    let mut sched = two_mounted();
    snag(&mut sched, TargetId(0));
    let commands = sched.on_user(secs(400), TargetId(0), UserAction::Resolve);
    assert_eq!(sched.state(TargetId(0)), State::Hauling);
    assert_eq!(commands.last(), Some(&Command::Teardown(TargetId(0))));
}

#[test]
fn mounting_is_followed_by_a_verifying_probe() {
    let mut sched = two_goals();
    sched.on_table(Tick::ZERO, |_| false);
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    let commands = sched.on_mount(secs(1), TargetId(0), MountOutcome::Ok);
    assert_eq!(
        probed(&commands),
        vec![0],
        "挂上了不等于能用，必须再探一次才认"
    );
    assert_eq!(sched.state(TargetId(0)), State::Hauling);
}

#[test]
fn a_failed_teardown_warns_and_waits_instead_of_retrying() {
    let mut sched = two_mounted();
    snag(&mut sched, TargetId(0));
    sched.on_user(secs(400), TargetId(0), UserAction::Resolve);
    let commands = sched.on_teardown(secs(403), TargetId(0), UnmountOutcome::Timeout);
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::Warn(..))),
        "清障失败要告警"
    );
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, Command::Teardown(_))),
        "绝不重试删除"
    );
    assert_eq!(sched.state(TargetId(0)), State::Adrift);
}

#[test]
fn the_whole_recovery_walk_reaches_moored() {
    let mut sched = two_goals();
    sched.on_table(Tick::ZERO, |_| false);
    sched.tick(Tick::ZERO);

    // 先掉够三次，把「丢过」这个前提做出来：`Recovered` 只在 `Dropout` 之后才成立。
    let mut commands = Vec::new();
    for _ in 0..3 {
        commands.extend(sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::HostDown));
    }
    commands.extend(sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok)); // 服务器回来了，卷不在
    commands.extend(sched.on_mount(secs(1), TargetId(0), MountOutcome::Ok)); // 挂上了
    sched.on_table(secs(1), |_| true);
    commands.extend(sched.on_probe(secs(2), TargetId(0), ProbeOutcome::Ok)); // 验证
    assert_eq!(sched.state(TargetId(0)), State::Moored);

    let count = |wanted: Timeline| {
        commands
            .iter()
            .filter(|c| **c == Command::Record(TargetId(0), wanted))
            .count()
    };
    assert_eq!(count(Timeline::Dropout), 1, "掉线要落一条");
    assert_eq!(
        count(Timeline::Recovered),
        1,
        "一次恢复只写一条；验证探针成功不是第二次恢复"
    );
}

// ── 停手与解缆 ────────────────────────────────────────────────────────

#[test]
fn an_unmoored_target_is_never_probed_again() {
    let mut sched = two_mounted();
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    let commands = sched.on_user(secs(1), TargetId(0), UserAction::Unmount);
    assert_eq!(sched.state(TargetId(0)), State::Unmoored);
    assert!(
        commands.contains(&Command::Persist(TargetId(0), Intent::Unmounted)),
        "用户意图必须落盘，否则重启后会被挂回去"
    );
    assert_eq!(sched.next_probe(TargetId(0)), None);
    // 另一个目标的探针还在途，它的下一个时刻早就排好了，与这里无关。
    assert_eq!(sched.next_wake(), Some(secs(15)), "只剩另一个目标的时刻");
    assert!(probed(&sched.tick(secs(60))).is_empty());
}

#[test]
fn three_rejected_credentials_walk_up_the_delays_then_stop() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    sched.tick(Tick::ZERO);
    // 记的是「这次失败之后等了多久」，不是绝对时刻——绝对时刻里混着上一轮的位置，
    // 看不出间隔到底是 60 还是 120。
    let mut gaps: Vec<Option<Duration>> = Vec::new();
    let mut at = Tick::ZERO;
    for attempt in 0..3 {
        sched.on_probe(at, TargetId(0), ProbeOutcome::AuthRejected);
        gaps.push(sched.next_probe(TargetId(0)).map(|next| at.until(next)));
        if attempt < 2 {
            at = sched.next_probe(TargetId(0)).expect("还要再试");
            sched.tick(at);
        }
    }
    assert_eq!(
        gaps,
        vec![
            Some(Duration::from_secs(60)),
            Some(Duration::from_secs(120)),
            None
        ],
        "认证失败不跟随 15/30 秒档，它撞的是账号锁定阈值；到上限就停手"
    );
    assert_eq!(sched.state(TargetId(0)), State::Snagged);
    assert_eq!(sched.next_wake(), None, "停手之后不再建会话");
}

#[test]
fn a_user_retry_takes_a_snagged_target_back_to_hauling() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    snag(&mut sched, TargetId(0));
    let commands = sched.on_user(Tick::ZERO, TargetId(0), UserAction::Resolve);
    assert_eq!(sched.state(TargetId(0)), State::Hauling);
    assert!(matches!(
        commands.last(),
        Some(Command::Mount(_)) | Some(Command::Teardown(_))
    ));
}

// ── 快照 ──────────────────────────────────────────────────────────────

#[test]
fn the_snapshot_does_not_disturb_anything() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    let before = sched.snapshot();
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|entry| entry.busy));
    assert_eq!(before[0].state, State::Adrift);
    assert!(before[0].next_probe.is_some());
    // 再取一次，什么都不该变——界面打开面板不该产生任何探测。
    assert_eq!(before, sched.snapshot());
    assert!(probed(&sched.tick(Tick::ZERO)).is_empty());
}

#[test]
fn the_snapshot_carries_the_last_probe_result_and_its_cost() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    // 还没探过：原因与耗时都是空的，界面只能显示「在探」，不能编一个原因出来。
    assert_eq!(sched.snapshot()[0].last, None);
    assert_eq!(sched.snapshot()[0].last_ms, None);

    sched.on_probe_timed(Tick::ZERO, TargetId(0), ProbeOutcome::HostDown, 12);
    let entry = &sched.snapshot()[0];
    assert_eq!(entry.last, Some(ProbeOutcome::HostDown));
    assert_eq!(entry.last_ms, Some(12));

    // 结论来自缓存时没有新的耗时：把上一次的 12 ms 当成这一次的，会凭空造出一个数字。
    sched.on_probe(Tick::ZERO, TargetId(1), ProbeOutcome::Ok);
    assert_eq!(sched.snapshot()[1].last, Some(ProbeOutcome::Ok));
    // 一秒没等的那种路径仍然写 0，而不是留着旧值。
    assert_eq!(sched.snapshot()[1].last_ms, None);
}

#[test]
fn a_hung_probe_lands_in_the_snapshot_as_the_reason() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    // 探针在途时又到点：调度器把「没回来」本身当成一次失败，原因应当留下 `Hung`，
    // 否则界面上只剩「脱缆」，看起来和主机不可达一模一样。
    sched.tick(secs(15));
    assert_eq!(sched.snapshot()[0].last, Some(ProbeOutcome::Hung));
}

// ── 时间 ──────────────────────────────────────────────────────────────

#[test]
fn a_tick_only_moves_forward_when_asked() {
    assert_eq!(Tick::ZERO.plus(Duration::from_secs(15)), secs(15));
    assert_eq!(secs(15).until(secs(30)), Duration::from_secs(15));
    // 已经过去的时间算零，不算负数：否则缓存窗判断会得到「永远新鲜」。
    assert_eq!(secs(30).until(secs(15)), Duration::ZERO);
    assert_eq!(secs(15).millis(), 15_000);
}

// ── 开窗重检：现在探一遍，但不碰停手与解缆 ─────────────────────────────

/// 重检的意义是「不等下一个到点」。已经进了五分钟低频档的目标，
/// 打开窗口也必须立刻探——否则用户看到的仍是几分钟前的结论。
#[test]
fn a_recheck_probes_immediately_even_in_the_low_frequency_bracket() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    let mut at = Tick::ZERO;
    sched.tick(at);
    for _ in 0..20 {
        at = sched.next_probe(TargetId(0)).expect("还会再试");
        sched.tick(at);
        sched.on_probe(at, TargetId(0), ProbeOutcome::HostDown);
    }
    assert_eq!(
        sched.next_probe(TargetId(0)),
        Some(at.plus(Duration::from_secs(300))),
        "第二十次失败之后应当进五分钟档"
    );

    let later = at.plus(Duration::from_secs(1));
    sched.recheck_all(later);
    assert_eq!(probed(&sched.tick(later)), vec![0], "重检必须立刻探，不等五分钟");
}

#[test]
fn a_recheck_does_not_wake_a_snagged_target() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    snag(&mut sched, TargetId(0));
    assert_eq!(sched.state(TargetId(0)), State::Snagged);

    sched.recheck_all(secs(600));
    assert!(
        probed(&sched.tick(secs(600))).is_empty(),
        "认证被拒的目标只能由用户动作离开，重检不该替人做决定"
    );
}

#[test]
fn a_recheck_does_not_wake_an_unmoored_target() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    sched.tick(Tick::ZERO);
    sched.on_user(Tick::ZERO, TargetId(0), UserAction::Unmount);
    assert_eq!(sched.state(TargetId(0)), State::Unmoored);

    sched.recheck_all(secs(5));
    assert!(
        probed(&sched.tick(secs(5))).is_empty(),
        "用户手动解缆的卷不能因为开个窗口就被探、被挂"
    );
}

/// 显示、聚焦、解锁会连着触发同一个动作；十秒内的第二次不该再拨一次探期。
#[test]
fn a_second_recheck_within_ten_seconds_is_merged() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::HostDown);

    // 第一次重检真的排到了东西，才算用掉这个窗口。
    sched.recheck_all(secs(1));
    assert_eq!(sched.next_probe(TargetId(0)), Some(secs(1)));
    sched.tick(secs(1));
    sched.on_probe(secs(1), TargetId(0), ProbeOutcome::HostDown);
    let scheduled = sched.next_probe(TargetId(0)).expect("失败后还会再试");

    sched.recheck_all(secs(5));
    assert_eq!(
        sched.next_probe(TargetId(0)),
        Some(scheduled),
        "十秒内的第二次开窗不该改探期"
    );

    sched.recheck_all(secs(12));
    assert_eq!(
        sched.next_probe(TargetId(0)),
        Some(secs(12)),
        "过了十秒才真的重检"
    );
}

/// 首轮探针全在途时，重检什么也没排到；这次不该占掉十秒窗口，
/// 否则解锁那一刻（通常紧跟在启动之后）会被吞掉。
#[test]
fn a_recheck_that_schedules_nothing_does_not_use_up_the_window() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    sched.tick(Tick::ZERO);
    sched.recheck_all(Tick::from_millis(1));
    sched.on_probe(secs(2), TargetId(0), ProbeOutcome::HostDown);
    assert_eq!(sched.next_probe(TargetId(0)), Some(secs(17)));

    sched.recheck_all(secs(3));
    assert_eq!(
        sched.next_probe(TargetId(0)),
        Some(secs(3)),
        "首轮在途不该占掉十秒窗口"
    );
}

/// 重检不能把在途探针当成「没回来」：它还没到 3 秒超时。
/// 开窗常发生在首轮探针在途的那几百毫秒里，误记一次失败会让界面闪一下「无响应」，
/// 还会把退避往前推一格。
#[test]
fn a_recheck_during_an_in_flight_probe_does_not_call_it_hung() {
    let mut sched = Scheduler::new(vec![goal("nas", "/mnt/a")], Policy::new(Interval::Secs15));
    sched.tick(Tick::ZERO);
    assert!(sched.is_busy(TargetId(0)), "首轮探针应当在途");

    sched.recheck_all(Tick::from_millis(1));
    let commands = sched.tick(Tick::from_millis(1));
    assert!(probed(&commands).is_empty(), "在途时不许再派一个");
    assert_eq!(sched.fails(TargetId(0)), 0, "还没到超时，不算失败");
    assert_eq!(
        sched.next_probe(TargetId(0)),
        Some(secs(15)),
        "原来的到点时刻不该被提前"
    );
}

/// 动作在途时也不能被重检排上一个「马上到点」的探针：
/// 那样主循环会每一圈都醒来、每圈都撞回 acting，白转两分钟。
#[test]
fn a_recheck_during_an_action_leaves_no_busy_next_probe() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    assert!(sched.is_busy(TargetId(0)), "挂载应当在途");

    sched.recheck_all(secs(1));
    assert_eq!(
        sched.next_probe(TargetId(0)),
        None,
        "动作在途不该排一个马上到点的探针"
    );
}

/// 快照要记住最近一次挂载是怎么失败的：界面靠它区分「等用户点」与「点了没挂上」。
#[test]
fn the_snapshot_remembers_how_the_last_mount_went() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    assert_eq!(sched.snapshot()[0].last_mount, None);

    sched.on_probe(Tick::ZERO, TargetId(0), ProbeOutcome::Ok);
    sched.on_mount(Tick::ZERO, TargetId(0), MountOutcome::Busy);
    assert_eq!(
        sched.snapshot()[0].last_mount,
        Some(MountOutcome::Busy),
        "挂载结果要留在快照里，否则界面只能写「探测通过」"
    );
    assert_eq!(sched.state(TargetId(0)), State::Adrift);
}

/// 开机头三轮按 5 秒走：探针落在 0s、5s、10s，第四次才回到配置的间隔。
///
/// 配置是一千二百秒时，开机第一探要是没通（登录后网卡还没起来、NAS 还在启动），
/// 用户得干等二十分钟才看到它连上。三轮短间隔就是给这段「还没就绪」的时间用的。
/// 三次之后必须回到配置那一档：继续 5 秒一次等于替用户改了他写的间隔。
#[test]
fn the_first_three_probes_run_five_seconds_apart() {
    let mut sched = Scheduler::new(
        vec![goal("nas", "/mnt/a")],
        Policy::new(Interval::Custom(600)),
    );
    let id = TargetId(0);
    let mut at = Tick::ZERO;
    sched.tick(at);
    for round in 1..=2 {
        sched.on_probe(at, id, ProbeOutcome::HostDown);
        let next = sched.next_probe(id).expect("还会再试");
        let gap = at.until(next).as_millis() / 1000;
        assert_eq!(gap, 5, "第 {round} 次之后再等 5 秒，实际 {gap}");
        at = next;
        sched.tick(at);
    }
    // 第三次探针在 10s。这一次之后不再压到 5 秒，照退避算：连续失败三次是两倍基础间隔。
    sched.on_probe(at, id, ProbeOutcome::HostDown);
    let gap = at.until(sched.next_probe(id).expect("还会再试")).as_millis() / 1000;
    assert_eq!(gap, 1200, "三轮之后回到配置那一档（600 × 2），实际 {gap}");
}
/// 密码错不参与开机短间隔：5 秒连试三次既没用，也像在拿服务器试口令。
#[test]
fn an_auth_rejection_keeps_its_own_delay_during_warmup() {
    let mut sched = Scheduler::new(
        vec![goal("nas", "/mnt/a")],
        Policy::new(Interval::Custom(600)),
    );
    let id = TargetId(0);
    sched.tick(Tick::ZERO);
    sched.on_probe(Tick::ZERO, id, ProbeOutcome::AuthRejected);
    let gap = Tick::ZERO
        .until(sched.next_probe(id).expect("认证失败还会再试"))
        .as_millis()
        / 1000;
    assert_eq!(gap, 60, "认证失败的头一档是 60 秒，实际 {gap}");
}

// ── 删除一条，别的照旧 ──────────────────────────────────────────────
//
// 换引擎会让剩下每个目标重新探一遍、曲线清零、编号全部重排。删除只该少一行，
// 其余目标的编号、计数、探期都不能动；在途结果回来时也不能串到别人身上。

#[test]
fn retiring_a_target_drops_only_that_row() {
    let mut sched = two_mounted();
    sched.tick(Tick::ZERO);
    sched.on_probe(secs(1), TargetId(0), ProbeOutcome::Ok);
    sched.on_probe(secs(1), TargetId(1), ProbeOutcome::Ok);
    let before = {
        let row = &sched.snapshot()[1];
        (row.probes, row.state, row.next_probe)
    };

    assert!(sched.retire(TargetId(0)), "第一次摘该成功");

    let rows = sched.snapshot();
    assert_eq!(rows.len(), 1, "只该少一条");
    assert_eq!(rows[0].id, TargetId(1), "编号不压缩，剩下那条还是 1");
    assert_eq!(
        (rows[0].probes, rows[0].state, rows[0].next_probe),
        before,
        "别的目标不该被重新计数或重排探期"
    );
    assert_eq!(sched.active(), 1);
    assert_eq!(sched.facts().len(), 1, "对外挂载清单里也不该再有它");
    assert_eq!(sched.states().len(), 1, "换引擎时不该把已删的带过去");
}

#[test]
fn a_retired_target_is_never_probed_again() {
    let mut sched = two_goals();
    assert!(sched.retire(TargetId(0)));
    let commands = sched.tick(Tick::ZERO);
    assert_eq!(probed(&commands), vec![1], "只探剩下那条");
    assert_eq!(sched.next_probe(TargetId(0)), None, "不再排探期");
    assert!(!sched.retire(TargetId(0)), "重复摘不该再成功");
}

#[test]
fn a_probe_that_lands_after_retirement_is_dropped() {
    let mut sched = two_goals();
    sched.tick(Tick::ZERO);
    sched.retire(TargetId(0));

    let commands = sched.on_probe(secs(1), TargetId(0), ProbeOutcome::Ok);
    assert!(commands.is_empty(), "删掉的目标不该再产生动作");
    assert_eq!(sched.state(TargetId(0)), State::Adrift, "状态不该被改");
    assert!(
        sched.snapshot().iter().all(|row| row.id != TargetId(0)),
        "更不该因为一个迟到的探针又冒出来"
    );
}

#[test]
fn a_mount_that_lands_after_retirement_is_torn_down() {
    let mut sched = two_goals();
    sched.retire(TargetId(1));

    // 删除时正在进行的挂载在删除之后才成功：卷会被建起来，必须再拆一次。
    let commands = sched.on_mount(secs(1), TargetId(1), MountOutcome::Ok);
    assert!(
        matches!(commands.as_slice(), [Command::Teardown(id)] if *id == TargetId(1)),
        "迟到的挂载必须补一次拆卸：{commands:?}"
    );
    // 失败的那次根本没建出卷，不必动。
    assert!(sched
        .on_mount(secs(2), TargetId(1), MountOutcome::Other("busy".into()))
        .is_empty());
}
