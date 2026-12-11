//! 状态机测试：迁移表逐格、八条不变量、以及被下游依赖的那几个数字。
//!
//! 全部是纯判定测试：不跑线程、不看时钟、不碰真挂载。状态机本身不含时间源，
//! 所以「10 秒后才探」这类规则在这里只表现为一个 `ProbeAfter` 的值。

use std::time::Duration;

use mooring_core::{
    Action, Event, Intent, Interval, Machine, MountOutcome, Observation, Policy, ProbeOutcome,
    State, SystemEvent, TeardownOutcome, Timeline, UserAction,
};

fn machine(state: State) -> Machine {
    Machine::new(state, Policy::new(Interval::Secs15))
}

fn probe(outcome: ProbeOutcome) -> Event {
    Event::Probe(Observation { outcome, mount_present: true })
}

fn probe_with(outcome: ProbeOutcome, mount_present: bool) -> Event {
    Event::Probe(Observation { outcome, mount_present })
}

fn user(action: UserAction) -> Event {
    Event::User(action)
}

fn sys(event: SystemEvent) -> Event {
    Event::System(event)
}

/// 推到「已经记过一次掉线」的位置：连续三次失败刚好到阈值。
///
/// `Recovered` 只在 `Dropout` 之后才有意义，所以「恢复」类用例都得先从这里起步，
/// 否则测的其实是「第一次看见」。
fn with_recorded_dropout(state: State) -> Machine {
    let mut m = machine(state);
    for _ in 0..3 {
        m.apply(probe(ProbeOutcome::HostDown));
    }
    m
}

fn has(actions: &[Action], wanted: &Action) -> bool {
    actions.iter().any(|a| a == wanted)
}

fn has_any(actions: &[Action], kinds: &[&str]) -> bool {
    actions.iter().any(|a| {
        let name = match a {
            Action::ProbeNow => "probe",
            Action::ProbeAfter(_) => "defer",
            Action::BeginHaul => "haul",
            Action::ClearObstruction => "unmount",
            Action::Mount => "mount",
            Action::PersistIntent(_) => "persist",
            Action::Record(_) => "record",
            Action::Warn(_) => "warn",
        };
        kinds.contains(&name)
    })
}

fn delay_of(actions: &[Action]) -> Option<Duration> {
    actions.iter().find_map(|a| match a {
        Action::ProbeAfter(d) => Some(*d),
        _ => None,
    })
}

// ── 迁移表逐格 ────────────────────────────────────────────────────────

#[test]
fn from_moored() {
    let cases: Vec<(Event, State)> = vec![
        (probe(ProbeOutcome::Ok), State::Moored),
        (probe(ProbeOutcome::HostDown), State::Adrift),
        (probe(ProbeOutcome::Hung), State::Adrift),
        (probe(ProbeOutcome::ShareMissing), State::Adrift),
        (probe(ProbeOutcome::AuthRejected), State::Adrift),
        (sys(SystemEvent::Vanished), State::Adrift),
        (user(UserAction::Unmount), State::Unmoored),
        (user(UserAction::Disable), State::Unmoored),
        // 网络抖动不改状态：每次都进脱缆会把「掉线次数」灌成噪音。
        (sys(SystemEvent::NetworkChanged), State::Moored),
        (sys(SystemEvent::Resumed), State::Moored),
    ];
    for (event, want) in cases {
        let mut m = machine(State::Moored);
        assert_eq!(m.apply(event.clone()).to, want, "Moored + {:?}", event);
    }
}

#[test]
fn from_adrift() {
    let cases: Vec<(Event, State)> = vec![
        (probe_with(ProbeOutcome::Ok, true), State::Moored),
        (probe_with(ProbeOutcome::Ok, false), State::Hauling),
        (probe(ProbeOutcome::HostDown), State::Adrift),
        (probe(ProbeOutcome::Hung), State::Adrift),
        (probe(ProbeOutcome::ShareMissing), State::Adrift),
        (probe(ProbeOutcome::AuthRejected), State::Adrift),
        (sys(SystemEvent::Vanished), State::Adrift),
        (sys(SystemEvent::Resumed), State::Adrift),
        (user(UserAction::Retry), State::Hauling),
        (user(UserAction::Unmount), State::Unmoored),
        (user(UserAction::Disable), State::Unmoored),
    ];
    for (event, want) in cases {
        let mut m = machine(State::Adrift);
        assert_eq!(m.apply(event.clone()).to, want, "Adrift + {:?}", event);
    }
}

/// 服务器恢复时挂载还在，既不拆也不挂；清障只在确实要挂的时候发生。
///
/// 判据只在代价层面站得住：探针只测服务器可达，一个已经死了但条目还没被摘掉的
/// 挂载它认不出来。两条路都会错，能选的只是错哪一边——界面多绿一会儿（条目自消后
/// 由 `S_VANISH` 送回 `Adrift`，可自我纠正），还是强行拆掉一个其实正常的挂载、
/// 让打开的文件句柄失效（不可逆）。
#[test]
fn recovery_leaves_a_mount_that_is_still_there_alone() {
    let mut m = with_recorded_dropout(State::Adrift);
    let outcome = m.apply(probe_with(ProbeOutcome::Ok, true));

    assert_eq!(outcome.to, State::Moored);
    assert!(
        !has_any(&outcome.actions, &["haul", "unmount", "mount"]),
        "挂载还在就不该拆也不该挂，实际动作：{:?}",
        outcome.actions
    );
    assert!(has(&outcome.actions, &Action::Record(Timeline::Recovered)));

    // 人工重试是另一回事：那是有意重新来过，允许进恢复作业。
    let mut m = machine(State::Adrift);
    let retry = m.apply(user(UserAction::Retry));
    assert!(
        has(&retry.actions, &Action::BeginHaul),
        "人工重试才进恢复作业"
    );
    assert!(
        !has_any(&retry.actions, &["mount", "unmount"]),
        "清障与否由调度器查表决定，状态机不预判"
    );
}

#[test]
fn from_hauling() {
    let cases: Vec<(Event, State)> = vec![
        (Event::Teardown(TeardownOutcome::Cleared), State::Hauling),
        (Event::Teardown(TeardownOutcome::Failed), State::Adrift),
        (Event::Mount(MountOutcome::Ok), State::Hauling),
        (Event::Mount(MountOutcome::MountpointDirty), State::Snagged),
        (Event::Mount(MountOutcome::NoCredential), State::Snagged),
        (Event::Mount(MountOutcome::CredentialConflict), State::Snagged),
        (Event::Mount(MountOutcome::AuthRejected), State::Adrift),
        (Event::Mount(MountOutcome::Busy), State::Adrift),
        (
            Event::Mount(MountOutcome::Other("连接失败：错误码 53".into())),
            State::Adrift,
        ),
        // 挂在别处不是失败：退避重试不会有第二种结果，停在需处理等人决定。
        (
            Event::Mount(MountOutcome::Elsewhere("/Volumes/media pool".into())),
            State::Snagged,
        ),
        (probe(ProbeOutcome::Ok), State::Moored),
        (probe(ProbeOutcome::Hung), State::Adrift),
        (user(UserAction::Disable), State::Unmoored),
    ];
    for (event, want) in cases {
        let mut m = machine(State::Hauling);
        assert_eq!(m.apply(event.clone()).to, want, "Hauling + {:?}", event);
    }
}

#[test]
fn from_snagged_and_unmoored() {
    let snagged: Vec<(Event, State)> = vec![
        (user(UserAction::Retry), State::Hauling),
        (user(UserAction::Resolve), State::Hauling),
        (user(UserAction::Unmount), State::Unmoored),
        (user(UserAction::Disable), State::Unmoored),
    ];
    for (event, want) in snagged {
        let mut m = machine(State::Snagged);
        assert_eq!(m.apply(event.clone()).to, want, "Snagged + {:?}", event);
    }

    let unmoored: Vec<(Event, State)> = vec![
        (user(UserAction::Mount), State::Hauling),
        (user(UserAction::Enable), State::Hauling),
    ];
    for (event, want) in unmoored {
        let mut m = machine(State::Unmoored);
        assert_eq!(m.apply(event.clone()).to, want, "Unmoored + {:?}", event);
    }
}

// ── 八条不变量 ────────────────────────────────────────────────────────

#[test]
fn an_appearing_mount_probes_immediately() {
    let mut m = machine(State::Adrift);
    let outcome = m.apply(sys(SystemEvent::Appeared));
    assert_eq!(outcome.to, State::Adrift);
    assert_eq!(outcome.actions, vec![Action::ProbeNow]);
}

#[test]
fn stalled_states_have_no_automatic_out_edges() {
    let automatic = vec![
        probe(ProbeOutcome::Ok),
        probe(ProbeOutcome::HostDown),
        probe(ProbeOutcome::Hung),
        probe(ProbeOutcome::AuthRejected),
        probe(ProbeOutcome::ShareMissing),
        Event::Mount(MountOutcome::Ok),
        Event::Teardown(TeardownOutcome::Cleared),
        sys(SystemEvent::NetworkChanged),
        sys(SystemEvent::Resumed),
        sys(SystemEvent::Vanished),
        sys(SystemEvent::Appeared),
    ];
    for state in [State::Snagged, State::Unmoored] {
        for event in &automatic {
            let mut m = machine(state);
            let outcome = m.apply(event.clone());
            assert_eq!(outcome.to, state, "{:?} + {:?} 不该迁移", state, event);
            assert!(
                outcome.actions.is_empty(),
                "{:?} + {:?} 不该发动作，实际 {:?}",
                state,
                event,
                outcome.actions
            );
        }
    }
}

#[test]
fn moored_never_jumps_straight_to_hauling() {
    let events = vec![
        probe(ProbeOutcome::Ok),
        probe(ProbeOutcome::HostDown),
        probe(ProbeOutcome::Hung),
        probe(ProbeOutcome::AuthRejected),
        sys(SystemEvent::Vanished),
        sys(SystemEvent::NetworkChanged),
        sys(SystemEvent::Resumed),
        Event::Mount(MountOutcome::Ok),
        Event::Teardown(TeardownOutcome::Cleared),
    ];
    for event in events {
        let mut m = machine(State::Moored);
        assert_ne!(
            m.apply(event.clone()).to,
            State::Hauling,
            "Moored 不该直达 Hauling，必须先有失败判定（事件 {:?}）",
            event
        );
    }
}

#[test]
fn disconnected_state_never_touches_the_mount() {
    let failures = vec![
        probe(ProbeOutcome::HostDown),
        probe(ProbeOutcome::Hung),
        probe(ProbeOutcome::ShareMissing),
    ];
    for event in failures {
        let mut m = machine(State::Adrift);
        let outcome = m.apply(event.clone());
        assert!(
            !has_any(&outcome.actions, &["unmount", "mount", "haul"]),
            "断开期间不该发起拆卸或重挂，实际 {:?}",
            outcome.actions
        );
        assert!(
            has_any(&outcome.actions, &["defer"]),
            "应该只排下一次探针，实际 {:?}",
            outcome.actions
        );
    }
}

#[test]
fn teardown_failure_only_warns() {
    let mut m = machine(State::Hauling);
    let outcome = m.apply(Event::Teardown(TeardownOutcome::Failed));
    assert_eq!(outcome.to, State::Adrift);
    assert!(has_any(&outcome.actions, &["warn"]));
    assert!(
        !has_any(&outcome.actions, &["mount"]),
        "清障失败不能接着挂，更不能重试删除"
    );
}

#[test]
fn dirty_mountpoint_goes_to_snagged() {
    let mut m = machine(State::Hauling);
    let outcome = m.apply(Event::Mount(MountOutcome::MountpointDirty));
    assert_eq!(outcome.to, State::Snagged);
    assert!(!has_any(&outcome.actions, &["mount"]), "不得自行清理后重挂");
}

#[test]
fn a_missing_password_stops_instead_of_retrying_an_empty_credential() {
    let mut m = machine(State::Hauling);
    let outcome = m.apply(Event::Mount(MountOutcome::NoCredential));
    assert_eq!(outcome.to, State::Snagged, "没密码时自动重试没有意义");
    assert!(has_any(&outcome.actions, &["warn"]), "必须留下可读的原因");
    assert!(
        !has_any(&outcome.actions, &["mount"]),
        "不得退回系统身份再挂一次"
    );
}

#[test]
fn a_credential_conflict_is_not_treated_as_a_wrong_password() {
    let mut m = machine(State::Hauling);
    let outcome = m.apply(Event::Mount(MountOutcome::CredentialConflict));
    assert_eq!(outcome.to, State::Snagged, "先断开那条连接才有意义");
    assert!(has_any(&outcome.actions, &["warn"]), "必须留下可读的原因");
    assert!(
        !has_any(&outcome.actions, &["mount"]),
        "同一套凭据再试一次仍是同一个冲突"
    );
}

#[test]
fn mounted_is_not_usable_until_verified() {
    let mut m = machine(State::Hauling);
    let outcome = m.apply(Event::Mount(MountOutcome::Ok));
    assert_eq!(outcome.to, State::Hauling, "挂上了不等于能用");
    assert!(has(&outcome.actions, &Action::ProbeNow), "必须再探一次");

    // 验证失败：回到脱缆，计数继续累计，不能当成一次成功。
    let after = m.apply(probe(ProbeOutcome::HostDown));
    assert_eq!(after.to, State::Adrift);
    assert_eq!(m.fails(), 1);
}

#[test]
fn stalled_states_are_not_polled() {
    assert!(State::Moored.is_polled());
    assert!(State::Adrift.is_polled());
    assert!(State::Hauling.is_polled());
    assert!(!State::Snagged.is_polled());
    assert!(!State::Unmoored.is_polled());
}

#[test]
fn every_transition_carries_both_ends() {
    let mut m = machine(State::Moored);
    let outcome = m.apply(probe(ProbeOutcome::HostDown));
    assert_eq!(outcome.from, State::Moored);
    assert_eq!(outcome.to, State::Adrift);
}

// ── 数字 ──────────────────────────────────────────────────────────────

#[test]
fn backoff_follows_the_documented_sequence() {
    let policy = Policy::new(Interval::Secs15);
    let got: Vec<u64> = (1..=8).map(|n| policy.backoff(n).as_secs()).collect();
    assert_eq!(got, vec![15, 15, 30, 30, 30, 60, 60, 60], "1,1,2,2,2,4,4…");

    let thirty = Policy::new(Interval::Secs30);
    assert_eq!(thirty.backoff(1).as_secs(), 30);
    assert_eq!(thirty.backoff(6).as_secs(), 120);
}

#[test]
fn backoff_never_exceeds_four_times() {
    let policy = Policy::new(Interval::Secs15);
    for n in 1..20 {
        assert!(
            policy.backoff(n).as_secs() <= 60,
            "第 {} 次就超过 4 倍封顶：{:?}",
            n,
            policy.backoff(n)
        );
    }
}

#[test]
fn low_frequency_starts_at_twenty() {
    let policy = Policy::new(Interval::Secs15);
    assert_eq!(policy.backoff(19).as_secs(), 60, "第 19 次还在退避档");
    assert_eq!(policy.backoff(20).as_secs(), 300, "第 20 次转低频档");
    assert_eq!(policy.backoff(50).as_secs(), 300, "低频档不再放大");
}

#[test]
fn dropout_is_recorded_once_at_threshold() {
    let mut m = machine(State::Moored);
    m.apply(probe(ProbeOutcome::HostDown));

    let second = m.apply(probe(ProbeOutcome::HostDown));
    assert!(!has(&second.actions, &Action::Record(Timeline::Dropout)));

    let third = m.apply(probe(ProbeOutcome::HostDown));
    assert_eq!(m.fails(), 3);
    assert!(has(&third.actions, &Action::Record(Timeline::Dropout)), "第 3 次失败才记掉线");

    let fourth = m.apply(probe(ProbeOutcome::HostDown));
    assert!(
        !has(&fourth.actions, &Action::Record(Timeline::Dropout)),
        "同一轮只记一条，否则掉线次数会被灌成噪音"
    );
}

#[test]
fn auth_failures_use_their_own_slow_retry() {
    let mut m = machine(State::Moored);

    let first = m.apply(probe(ProbeOutcome::AuthRejected));
    assert_eq!(first.to, State::Adrift);
    assert_eq!(delay_of(&first.actions), Some(Duration::from_secs(60)));
    assert_eq!(m.fails(), 0, "认证失败不占普通失败的计数");

    let second = m.apply(probe(ProbeOutcome::AuthRejected));
    assert_eq!(second.to, State::Adrift);
    assert_eq!(delay_of(&second.actions), Some(Duration::from_secs(120)));

    let third = m.apply(probe(ProbeOutcome::AuthRejected));
    assert_eq!(third.to, State::Snagged, "第 3 次仍失败才停手");
}

#[test]
fn success_clears_both_counters() {
    let mut m = machine(State::Moored);
    m.apply(probe(ProbeOutcome::HostDown));
    m.apply(probe(ProbeOutcome::HostDown));
    assert_eq!(m.fails(), 2);

    m.apply(probe(ProbeOutcome::Ok));
    assert_eq!(m.fails(), 0);

    let mut m2 = machine(State::Moored);
    m2.apply(probe(ProbeOutcome::AuthRejected));
    assert_eq!(m2.auths(), 1);
    m2.apply(probe(ProbeOutcome::Ok));
    assert_eq!(m2.auths(), 0);
}

#[test]
fn wake_silence_delays_the_first_probe() {
    let mut m = machine(State::Adrift);
    m.apply(probe(ProbeOutcome::HostDown));
    let before = m.fails();

    let outcome = m.apply(sys(SystemEvent::Resumed));
    assert_eq!(outcome.to, State::Adrift);
    assert_eq!(
        delay_of(&outcome.actions),
        Some(Duration::from_secs(10)),
        "唤醒后必须等静默期，立刻探会得到一排假失败"
    );
    assert_eq!(m.fails(), 0, "静默期重置计数，但不制造新的失败");
    assert!(before > 0);
}

#[test]
fn network_change_probes_immediately() {
    let mut m = machine(State::Adrift);
    m.apply(probe(ProbeOutcome::HostDown));
    let outcome = m.apply(sys(SystemEvent::NetworkChanged));
    assert!(has(&outcome.actions, &Action::ProbeNow), "插网线是真的变了，立刻探");
    assert!(
        delay_of(&outcome.actions).is_none(),
        "不该排延迟，网络刚回来就是要马上确认"
    );
}

#[test]
fn recovery_with_missing_mount_goes_hauling() {
    let mut m = with_recorded_dropout(State::Adrift);
    let outcome = m.apply(probe_with(ProbeOutcome::Ok, false));
    assert_eq!(outcome.to, State::Hauling);
    assert!(has(&outcome.actions, &Action::BeginHaul));
    assert!(has(&outcome.actions, &Action::Record(Timeline::Recovered)));
}

/// 启动时健康的卷不算「恢复」。
///
/// 状态机从 `Adrift` 起步是为了不编造「已挂载」，代价是第一次探针成功看起来像一次恢复。
/// 两小时长跑里每启动一次就往时间线写一条假的「已恢复」——而这份文件的用途正是回答
/// 「昨晚三点断了几次」。没掉过，就没有恢复。
#[test]
fn a_healthy_start_is_not_a_recovery() {
    let mut m = machine(State::Adrift);
    let outcome = m.apply(probe_with(ProbeOutcome::Ok, true));
    assert_eq!(outcome.to, State::Moored);
    assert!(
        !has(&outcome.actions, &Action::Record(Timeline::Recovered)),
        "一次都没掉过，不该记恢复"
    );
}

/// 一次恢复只写一条：挂载后的验证探针成功，不是第二次恢复。
#[test]
fn one_recovery_is_written_once() {
    let mut m = with_recorded_dropout(State::Adrift);
    let hauling = m.apply(probe_with(ProbeOutcome::Ok, false));
    assert!(has(&hauling.actions, &Action::Record(Timeline::Recovered)));

    let mounted = m.apply(Event::Mount(MountOutcome::Ok));
    assert_eq!(mounted.to, State::Hauling, "挂上了还要再探一次才算数");
    let verified = m.apply(probe_with(ProbeOutcome::Ok, true));
    assert_eq!(verified.to, State::Moored);
    assert!(
        !has(&verified.actions, &Action::Record(Timeline::Recovered)),
        "同一次恢复写两条，时间线上就成了「掉了两次、回来两次」"
    );
}

/// 挂载超时与其余失败走同一条边，但要多留一条告警。
///
/// 走同一条边是因为后果一样：这次没挂上，退避重试。多一条告警是因为这一类现场最容易误读——
/// 挂载没有取消接口，上层报失败之后那条线程可能才把连接建起来。
#[test]
fn a_mount_timeout_fails_like_the_others_but_says_why() {
    let mut m = machine(State::Hauling);
    let outcome = m.apply(Event::Mount(MountOutcome::Timeout));

    assert_eq!(outcome.to, State::Adrift);
    assert!(
        delay_of(&outcome.actions).is_some(),
        "超时也是失败，退避照算"
    );
    assert!(
        has_any(&outcome.actions, &["warn"]),
        "日志里要能分清「服务器不回」与其余失败，实际动作：{:?}",
        outcome.actions
    );
}

/// 普通失败必须把原因写进时间线：界面上能看到的唯一线索就是这一行。
#[test]
fn a_plain_mount_failure_records_the_reason() {
    let mut m = machine(State::Hauling);
    let reason = "连接失败：错误码 53（找不到网络路径）";
    let outcome = m.apply(Event::Mount(MountOutcome::Other(reason.to_string())));

    assert_eq!(outcome.to, State::Adrift);
    assert!(
        outcome
            .actions
            .iter()
            .any(|action| matches!(action, Action::Warn(text) if text == reason)),
        "失败原因必须原样进 Warn，实际动作：{:?}",
        outcome.actions
    );
}

#[test]
fn disabling_while_mounted_still_unmounts() {
    let mut m = machine(State::Moored);
    let outcome = m.apply(user(UserAction::Disable));
    assert_eq!(outcome.to, State::Unmoored);
    assert!(has(&outcome.actions, &Action::PersistIntent(Intent::Unmounted)));
    assert!(
        has(&outcome.actions, &Action::ClearObstruction),
        "停用不等于卸载，还挂着就得先卸"
    );
}

#[test]
fn unmounting_while_mounted_actually_unmounts() {
    let mut m = machine(State::Moored);
    let outcome = m.apply(user(UserAction::Unmount));
    assert_eq!(outcome.to, State::Unmoored);
    assert!(has(&outcome.actions, &Action::PersistIntent(Intent::Unmounted)));
    assert!(
        has(&outcome.actions, &Action::ClearObstruction),
        "点卸载只写意图不拆卷，界面会先显示已卸载而盘符还在"
    );
}

// ── 手动挂载：自动路径不得绕过它 ───────────────────────────────────

/// `auto_mount=false` 的目标，服务器回来、卷不在，也不许自己进恢复作业。
/// 这条防的是界面上的「手动挂载」变成一个只影响首次播种的摆设：
/// 一旦自动路径绕过它，用户选了什么就不再有约束力。
#[test]
fn a_manual_target_is_probed_but_never_hauls_on_its_own() {
    let mut m = Machine::new(State::Adrift, Policy::new(Interval::Secs15).manual());
    let outcome = m.apply(probe_with(ProbeOutcome::Ok, false));
    assert_eq!(outcome.to, State::Adrift, "手动模式不许自己进恢复作业");
    assert!(
        !has(&outcome.actions, &Action::BeginHaul),
        "自动路径挂了卷，等于「手动挂载」没有约束力"
    );
    assert!(
        has_any(&outcome.actions, &["defer"]),
        "不挂不等于不探：还要按基础间隔继续看服务器在不在"
    );
}

/// 手动模式只关掉自动挂载，不关用户动作。点「立即挂载」仍要进恢复作业。
#[test]
fn a_manual_target_still_hauls_when_the_user_asks() {
    let mut m = Machine::new(State::Adrift, Policy::new(Interval::Secs15).manual());
    let outcome = m.apply(user(UserAction::Retry));
    assert_eq!(outcome.to, State::Hauling);
    assert!(has(&outcome.actions, &Action::BeginHaul));
}

/// 首次挂载成功没有掉线记录，也要在事件里留一条「已连接」，
/// 否则健康共享的「最近事件」永远是空的，用户看不到任何连接记录。
#[test]
fn a_first_successful_mount_is_recorded_as_connected() {
    let mut m = machine(State::Hauling);
    let outcome = m.apply(probe_with(ProbeOutcome::Ok, true));
    assert_eq!(outcome.to, State::Moored);
    assert!(has(
        &outcome.actions,
        &Action::Record(Timeline::Connected)
    ));
}

/// 挂在别处：告警里必须带上那个路径，否则界面只能说「需处理」，
/// 而用户真正要知道的是它现在挂在哪儿、该去哪个程序里退出它。
#[test]
fn elsewhere_names_the_foreign_mountpoint() {
    let mut m = machine(State::Hauling);
    let outcome = m.apply(Event::Mount(MountOutcome::Elsewhere(
        "/Volumes/media pool".into(),
    )));
    let warned = outcome.actions.iter().any(|action| match action {
        Action::Warn(reason) => reason.contains("/Volumes/media pool"),
        _ => false,
    });
    assert!(warned, "告警里要写出路径，实际：{:?}", outcome.actions);
}
