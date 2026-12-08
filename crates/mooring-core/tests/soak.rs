//! 两小时墙钟的模拟巡检：几秒钟跑完，验的不是「通不通」，是「会不会卡在某个状态」。
//!
//! 这里只驱动判定层。真实进程回收、真实挂载耗时、线程调度都不在范围内——那些要等调度器
//! 接上才能验，否则就是在假平台上扮演调度器，结论好看但没有意义。
//!
//! 用固定的伪随机序列，失败可复现：同一个种子跑出来的时间线与断言完全一致。
//!
//! 断言只有五条，都对准「卡住」这件事：
//! 1. 每轮恢复后必须真的回到已挂载，不许停在恢复作业里。
//! 2. 断开期间不许发拆卸或挂载动作（那会在服务器不在时白等两百秒）。
//! 3. 退避不许超过封顶值，否则一次离线会让恢复晚到无法接受。
//! 4. 卡住与解缆只能由用户动作离开——自动事件一律不许把它们带走。
//! 5. 两小时里五个状态都要被走到，否则这条测试覆盖的路径是残的。

use std::collections::BTreeSet;
use std::time::Duration;

use mooring_core::{
    Action, Event, Interval, Machine, MountOutcome, Observation, Policy, ProbeOutcome, State,
    SystemEvent, UserAction,
};

const INTERVAL: Interval = Interval::Secs15;
/// 与 `Interval::Secs15` 对应的时长。`Interval` 只对外暴露枚举，时长在这里自己写一份。
const BASE: Duration = Duration::from_secs(15);
const TWO_HOURS: Duration = Duration::from_secs(2 * 60 * 60);
/// 退避封顶 4 倍，基础间隔 15 秒 → 60 秒；低频档 5 分钟。两者取大。
const MAX_DELAY: Duration = Duration::from_secs(300);

fn probe(outcome: ProbeOutcome, mount_present: bool) -> Event {
    Event::Probe(Observation {
        outcome,
        mount_present,
    })
}

fn delay_of(actions: &[Action]) -> Option<Duration> {
    actions.iter().find_map(|action| match action {
        Action::ProbeAfter(delay) => Some(*delay),
        _ => None,
    })
}

fn destructive(actions: &[Action]) -> bool {
    actions
        .iter()
        .any(|action| matches!(action, Action::Mount | Action::ClearObstruction | Action::BeginHaul))
}

/// 线性同余，够用且不引依赖。
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }
}

#[test]
fn two_hours_of_flapping_never_gets_stuck() {
    let mut machine = Machine::new(State::Moored, Policy::new(INTERVAL));
    let mut dice = Dice(2026);
    let mut elapsed = Duration::ZERO;
    let mut seen: BTreeSet<&'static str> = BTreeSet::new();
    let mut recoveries = 0;

    while elapsed < TWO_HOURS {
        // ── 健康期：几十秒到几分钟 ──────────────────────────────────
        let healthy = 4 + dice.below(16);
        for _ in 0..healthy {
            let outcome = machine.apply(probe(ProbeOutcome::Ok, true));
            assert_eq!(outcome.to, State::Moored, "健康探针不该让状态离开已挂载");
            assert!(!destructive(&outcome.actions), "健康期不该有任何破坏性动作");
            elapsed += BASE;
        }

        // ── 故障期：连续失败，只许探针与退避 ─────────────────────────
        let failures = 2 + dice.below(18);
        for _ in 0..failures {
            let outcome = machine.apply(probe(ProbeOutcome::HostDown, true));
            assert!(
                !destructive(&outcome.actions),
                "断开期间不许拆卸或挂载，实际动作：{:?}",
                outcome.actions
            );
            let delay = delay_of(&outcome.actions).unwrap_or(BASE);
            assert!(
                delay <= MAX_DELAY,
                "退避 {delay:?} 超过封顶，一次离线会把恢复推得太远"
            );
            elapsed += delay;
            seen.insert(name(outcome.to));
        }

        // ── 恢复：卷还在就直接回去，卷不在就要走完恢复作业 ───────────
        if dice.below(3) == 0 {
            let hauling = machine.apply(probe(ProbeOutcome::Ok, false));
            assert_eq!(hauling.to, State::Hauling, "卷不在时应当进恢复作业");
            seen.insert(name(hauling.to));

            // 挂上了不等于能用，必须再验一次才回已挂载。
            let mounted = machine.apply(Event::Mount(MountOutcome::Ok));
            assert_eq!(mounted.to, State::Hauling, "挂上之后还要再探一次");
            let verified = machine.apply(probe(ProbeOutcome::Ok, true));
            assert_eq!(verified.to, State::Moored, "验过之后必须回到已挂载");
        } else {
            let back = machine.apply(probe(ProbeOutcome::Ok, true));
            assert_eq!(back.to, State::Moored, "服务器回来、卷还在，应当直接回已挂载");
        }
        recoveries += 1;
        elapsed += BASE;

        // ── 偶尔来一次认证被拒：走慢速重试，三次之后停手等人 ─────────
        if dice.below(4) == 0 {
            let mut last = State::Moored;
            for _ in 0..3 {
                let outcome = machine.apply(probe(ProbeOutcome::AuthRejected, true));
                last = outcome.to;
                if let Some(delay) = delay_of(&outcome.actions) {
                    elapsed += delay;
                }
            }
            assert_eq!(last, State::Snagged, "三次认证失败之后必须停手");
            seen.insert(name(last));

            // 停手之后不许被任何自动事件带走。
            for automatic in [
                probe(ProbeOutcome::Ok, true),
                probe(ProbeOutcome::HostDown, true),
                Event::System(SystemEvent::Vanished),
            ] {
                let stuck = machine.apply(automatic);
                assert_eq!(stuck.to, State::Snagged, "卡住只能由用户动作解除");
            }

            // 用户点重试才继续。
            let retry = machine.apply(Event::User(UserAction::Retry));
            assert_eq!(retry.to, State::Hauling, "用户重试应当进恢复作业");
            let mounted = machine.apply(Event::Mount(MountOutcome::Ok));
            assert_eq!(mounted.to, State::Hauling);
            let verified = machine.apply(probe(ProbeOutcome::Ok, true));
            assert_eq!(verified.to, State::Moored);
            elapsed += BASE;
        }

        // ── 偶尔用户自己解缆再挂回来 ───────────────────────────────
        if dice.below(5) == 0 {
            let unmounted = machine.apply(Event::User(UserAction::Unmount));
            assert_eq!(unmounted.to, State::Unmoored);
            seen.insert(name(unmounted.to));

            // 解缆之后同样不许被自动事件带走。
            let wandering = machine.apply(probe(ProbeOutcome::Ok, true));
            assert_eq!(wandering.to, State::Unmoored, "用户解缆后不许自己挂回去");

            let remount = machine.apply(Event::User(UserAction::Mount));
            assert_eq!(remount.to, State::Hauling);
            let mounted = machine.apply(Event::Mount(MountOutcome::Ok));
            assert_eq!(mounted.to, State::Hauling);
            let verified = machine.apply(probe(ProbeOutcome::Ok, true));
            assert_eq!(verified.to, State::Moored);
            elapsed += BASE;
        }

        seen.insert(name(machine.state()));
    }

    assert!(
        recoveries >= 5,
        "两小时里应当经历多次掉线与恢复，实际 {recoveries} 次"
    );
    assert_eq!(
        seen.len(),
        5,
        "五个状态都要走到，未覆盖的是：{:?}",
        all_states().difference(&seen).collect::<Vec<_>>()
    );
}

fn name(state: State) -> &'static str {
    match state {
        State::Moored => "Moored",
        State::Adrift => "Adrift",
        State::Hauling => "Hauling",
        State::Snagged => "Snagged",
        State::Unmoored => "Unmoored",
    }
}

fn all_states() -> BTreeSet<&'static str> {
    [
        State::Moored,
        State::Adrift,
        State::Hauling,
        State::Snagged,
        State::Unmoored,
    ]
    .into_iter()
    .map(name)
    .collect()
}
