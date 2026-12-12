//! 调度：唯一的时间源，以及把动作变成指令的地方。
//!
//! 这一层不做 I/O、不开线程、也不看真实时钟：时间由调用方以 `Tick` 传进来，出去的是一串
//! [`Command`]。所有「什么时候探下一次」的判断因此可以逐格测，不必等十五秒。
//!
//! 状态机只说要做什么，不说什么时候、能不能现在做。三件事在这里补齐：
//!
//! 每个目标同一时刻最多一个探针在途。在途时又到点了，不另起一个，而是把「上一个还没回来」
//! 本身当成一次失败投进去——否则一个卡在不可中断睡眠里的探针会让这个目标从此不再巡检。
//!
//! 动作进行中的目标不派探针，探针在途的目标不派动作。两者共用一条线程时，一次两分钟的
//! 强卸会把巡检拖停，界面上看起来像是网络断了，实际只是动作在等。
//!
//! 同一台主机上刚探过的结果在缓存窗内复用。一台 NAS 上挂五个共享时，错峰到点会让程序对
//! 同一台机器建五次会话，而它们的结果必然是同一个。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::platform::{Capacity, MountOutcome, ProbeOutcome, Target, UnmountOutcome};
use crate::state::{
    Action, Event, Intent, Machine, Observation, Policy, State, SystemEvent, TeardownOutcome,
    Timeline, UserAction,
};

/// 单调时间读数，单位毫秒。
///
/// 不用 `Instant`：它造不出来，测试就没法把时间拨到「三小时后」。不用 `SystemTime`：
/// 它对时、改时区、用户手动改表都会倒退，而退避依赖「只增不减」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tick(u64);

impl Tick {
    pub const ZERO: Tick = Tick(0);

    pub fn from_millis(ms: u64) -> Self {
        Tick(ms)
    }

    pub fn millis(self) -> u64 {
        self.0
    }

    /// 往后推。溢出时饱和——退避不会推到几万年之后，但也不该因此 panic。
    pub fn plus(self, span: Duration) -> Tick {
        Tick(self.0.saturating_add(span.as_millis().min(u64::MAX as u128) as u64))
    }

    /// 走到 `later` 还差多久。`later` 已经过去时返回零，不返回负数。
    pub fn until(self, later: Tick) -> Duration {
        Duration::from_millis(later.0.saturating_sub(self.0))
    }
}

/// 目标的序号。配置里第几个，就是几号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TargetId(pub usize);

/// 一个目标的配置，自己持有一份。
///
/// 平台的接口要借用视图（`Target<'_>`），配置得活得更久，所以两者分开：这里存，
/// 用的时候借出去。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    pub host: String,
    pub share: String,
    pub username: String,
    pub mountpoint: PathBuf,
}

impl Goal {
    pub fn target(&self) -> Target<'_> {
        Target {
            host: &self.host,
            share: &self.share,
            username: &self.username,
            mountpoint: &self.mountpoint,
        }
    }
}

/// 一条挂载事实，写进状态目录给外部程序读。
///
/// 它只回答「这条共享现在在不在挂载表里」，不参与任何判定——判定仍只看 `Slot`。
/// 外部程序按 `(host, share)` 匹配，不按挂载点：挂载点会变，身份不会。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountFact {
    pub host: String,
    pub share: String,
    pub mountpoint: PathBuf,
    pub mounted: bool,
}

/// 调度器发出的指令。它只说做什么，做与不做由执行层决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// 去探一次。同一个目标不会同时收到两条。
    Probe(TargetId),
    /// 去挂。
    Mount(TargetId),
    /// 去清障。
    Teardown(TargetId),
    /// 写时间线。
    Record(TargetId, Timeline),
    /// 告警。带原因原文，不只是静态字面量。
    Warn(TargetId, String),
    /// 落盘用户意图。
    Persist(TargetId, Intent),
}

/// 没给策略时的默认档。只在策略表短于目标表时兜底，正常配置不会走到。
const DEFAULT_POLICY: Policy = Policy {
    interval: crate::state::Interval::Secs15,
    auto_mount: true,
};

/// 缓存窗内复用的探针结论。默认 10 秒：比最短的基础间隔还短，所以最多省掉一轮。
const DEFAULT_CACHE_WINDOW: Duration = Duration::from_secs(10);

/// 两次「现在查一遍」之间的最小间隔。显示、聚焦、解锁会连着触发同一个动作。
const RECHECK_GAP: Duration = Duration::from_secs(10);

/// 启动后的头几轮探针。配置里的间隔可能是一千二百秒，开机第一探要是没通
/// （登录后网卡还没起来、NAS 还在启动），用户就得干等二十分钟才看到它连上。
/// 那几轮按下面的短间隔连查三次，三轮之后再回到配置的间隔。
///
/// 只对「一分钟以上」的间隔生效：15 秒、30 秒本来就不会让人等，头三探按配置走
/// 也慢不到哪去，再压成 5 秒只是把频率改成了用户没选的样子。
const WARMUP_ROUNDS: u32 = 3;
const WARMUP_INTERVAL: Duration = Duration::from_secs(5);
const WARMUP_TRIGGER: Duration = Duration::from_secs(60);

/// 一个目标的全部调度状态。
#[derive(Debug, Clone)]
struct Slot {
    machine: Machine,
    /// 下一次该探的时刻。`None` 表示不打算再探（停手或解缆）。
    next_probe: Option<Tick>,
    /// 探针在途。
    probing: bool,
    /// 挂载或清障在途。
    acting: bool,
    /// 上一次从挂载表看到的样子。挂载前要不要先清障，就按这个判。
    mounted: bool,
    /// 上一次从挂载表读到的容量。表没读到就是 `None`。
    capacity: Option<Capacity>,
    /// 从这个进程启动起，实际派出去的探针数。
    ///
    /// 光看状态分不出「一直在探、每次都成功」和「压根没探」——两小时长跑里这正是
    /// 最需要证明的一件事。
    probes: u32,
    /// 最近一次探针的结论。界面靠它说清「为什么不通」，而状态本身只有一个词。
    last: Option<ProbeOutcome>,
    /// 最近一次探针的墙钟耗时。探针没回来过（或结论来自缓存）时为 `None`。
    last_ms: Option<u64>,
    /// 最近一次挂载动作的结果。界面靠它区分「等用户点」与「点了但没挂上」。
    last_mount: Option<MountOutcome>,
    /// 启动后还剩几轮短间隔。归零之后完全按配置的间隔走。
    warmup: u32,
    /// 已经从配置里删掉。
    ///
    /// 槽位和 `goals` 里的那一条都留着，序号不动：`TargetId` 就是下标，删中间一条会让
    /// 后面所有编号前移，在途探针带着旧编号回来时会投到另一条目标身上。留一个空槽
    /// 只占几行内存，串号会改错别人的状态。
    retired: bool,
}

/// 调度器。一个进程一个。
#[derive(Debug)]
pub struct Scheduler {
    goals: Vec<Goal>,
    slots: Vec<Slot>,
    cache: HashMap<String, (Tick, ProbeOutcome)>,
    cache_window: Duration,
    /// 上一次「现在查一遍」的时刻，用来合并连着的几次触发。
    last_recheck: Option<Tick>,
}

impl Scheduler {
    /// 新调度器：每个目标都从「已被判定不可用」起步，并立刻探一次。
    ///
    /// 不从「已挂载」起步是有意的：启动时还没探过，说自己已挂载就是编。多花一轮探针换
    /// 「界面上不会先显示正常再打脸」，值得。
    pub fn new(goals: Vec<Goal>, policy: Policy) -> Self {
        Scheduler::restore(goals, policy, |_| Intent::Mounted)
    }

    /// 按用户上次的意图设初态。
    ///
    /// 解缆的目标直接落在 `Unmoored` 且不排探针：那是用户做的决定，不是故障，重启之后
    /// 不该由程序替他改回来。这条靠落盘的意图表守着，没有它，一次重启就会把所有手动
    /// 弹出的卷全部挂回去。
    pub fn restore(goals: Vec<Goal>, policy: Policy, intent: impl Fn(&Goal) -> Intent) -> Self {
        let policies = vec![policy; goals.len()];
        Scheduler::restore_with(goals, policies, intent)
    }

    /// 同上，但每个目标可以有自己的间隔档：配置里 `interval` 是逐目标写的。
    pub fn restore_with(
        goals: Vec<Goal>,
        policies: Vec<Policy>,
        intent: impl Fn(&Goal) -> Intent,
    ) -> Self {
        Self::restore_with_prev(goals, policies, intent, |_| None)
    }

    /// 同上，但允许带上「这些目标上一次是什么状态」。
    ///
    /// 配置里多一条共享就要整机重建时，没有这一格，所有健康目标都会先退回初态，界面上
    /// 一片红再逐个变绿；`Snagged` 更糟——它本该只有用户动作能离开，重建会把它重新拖进
    /// 巡检，等于替用户把「停手等人」改成了「继续自动试」。
    pub fn restore_with_prev(
        goals: Vec<Goal>,
        policies: Vec<Policy>,
        intent: impl Fn(&Goal) -> Intent,
        prev: impl Fn(&Goal) -> Option<State>,
    ) -> Self {
        let slots = goals
            .iter()
            .enumerate()
            .map(|(index, goal)| {
                let policy = policies.get(index).copied().unwrap_or(DEFAULT_POLICY);
                // 意图优先：意图表说是解缆，就停在解缆，哪怕上一个引擎还停在已挂载。
                let state = match intent(goal) {
                    Intent::Unmounted => State::Unmoored,
                    Intent::Mounted => prev(goal).unwrap_or(State::Adrift),
                };
                Slot {
                    machine: Machine::new(state, policy),
                    // 不参与巡检的状态不能排探测，否则「停手等人」会被改回自动重试。
                    next_probe: if state.is_polled() { Some(Tick::ZERO) } else { None },
                    probing: false,
                    acting: false,
                    mounted: false,
                    capacity: None,
                    probes: 0,
                    last: None,
                    last_ms: None,
                    last_mount: None,
                    // 参与巡检、且配置的间隔长到会让人干等，才有「开机头几轮」。
                    warmup: if state.is_polled() && policy.base() > WARMUP_TRIGGER {
                        WARMUP_ROUNDS
                    } else {
                        0
                    },
                    retired: false,
                }
            })
            .collect();
        Scheduler {
            goals,
            slots,
            cache: HashMap::new(),
            cache_window: DEFAULT_CACHE_WINDOW,
            last_recheck: None,
        }
    }

    /// 改缓存窗。只给测试用：默认值是按基础间隔定的，不开放成配置项。
    pub fn with_cache_window(mut self, window: Duration) -> Self {
        self.cache_window = window;
        self
    }

    pub fn goals(&self) -> &[Goal] {
        &self.goals
    }

    pub fn goal(&self, id: TargetId) -> &Goal {
        &self.goals[id.0]
    }

    pub fn state(&self, id: TargetId) -> State {
        self.slots[id.0].machine.state()
    }

    pub fn fails(&self, id: TargetId) -> u32 {
        self.slots[id.0].machine.fails()
    }

    pub fn mounted(&self, id: TargetId) -> bool {
        self.slots[id.0].mounted
    }

    pub fn next_probe(&self, id: TargetId) -> Option<Tick> {
        self.slots[id.0].next_probe
    }

    /// 这个目标手上有活在跑。执行层据此决定要不要排队。
    pub fn is_busy(&self, id: TargetId) -> bool {
        self.slots[id.0].probing || self.slots[id.0].acting
    }

    /// 把一条目标从巡检里摘掉。序号与其它槽位一律不动。
    ///
    /// 在途的探针与动作不取消：它们回来时按原编号进 `on_probe` / `on_mount`，
    /// 那边认得出「已经删了」，直接丢弃（挂载例外，见 `on_mount`）。
    /// 返回 `false` 表示没有这条，或已经摘过了。
    pub fn retire(&mut self, id: TargetId) -> bool {
        let Some(slot) = self.slots.get_mut(id.0) else {
            return false;
        };
        if slot.retired {
            return false;
        }
        slot.retired = true;
        slot.next_probe = None;
        true
    }

    /// 这条是否已经摘掉。越界的编号一律按「已摘掉」算：调用方拿到的旧编号不会
    /// 因为配置换了而突然指向一条仍然活着的目标。
    pub fn retired(&self, id: TargetId) -> bool {
        self.slots.get(id.0).map_or(true, |slot| slot.retired)
    }

    /// 还在册的目标数。界面与「最后一条」判断都按它，不按 `goals.len()`——
    /// 后者把摘掉的也算进去。
    pub fn active(&self) -> usize {
        self.slots.iter().filter(|slot| !slot.retired).count()
    }

    /// 最早的下一次探针时刻。执行层用它决定睡多久。
    ///
    /// 只算参与巡检的目标：停手与解缆的目标不排探针，否则会在等用户处理时不停建会话。
    pub fn next_wake(&self) -> Option<Tick> {
        self.slots
            .iter()
            .filter(|slot| !slot.retired)
            .filter(|slot| slot.machine.state().is_polled())
            .filter_map(|slot| slot.next_probe)
            .min()
    }

    /// 到点的目标。按配置顺序给，界面上的顺序才不会跳。
    pub fn due(&self, now: Tick) -> Vec<TargetId> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.retired)
            .filter(|(_, slot)| slot.machine.state().is_polled())
            .filter(|(_, slot)| !slot.acting)
            .filter(|(_, slot)| match slot.next_probe {
                Some(at) => at <= now,
                None => false,
            })
            .map(|(index, _)| TargetId(index))
            .collect()
    }

    /// 挂载表的这一轮观测。
    ///
    /// 一次给全表，不是一个目标一个目标问：读表本来就只有一次，分目标问会把同一次读取
    /// 摊成 N 次。顺带在这里认「条目自己消失了」——本方的挂载动作在途时不算，那是我们
    /// 自己拆的。
    pub fn on_table(&mut self, now: Tick, present: impl Fn(TargetId) -> bool) -> Vec<Command> {
        let mut out = Vec::new();
        for index in 0..self.slots.len() {
            if self.slots[index].retired {
                continue;
            }
            let id = TargetId(index);
            let seen = present(id);
            let was = self.slots[index].mounted;
            self.slots[index].mounted = seen;
            if was && !seen && !self.slots[index].acting {
                out.extend(self.apply(id, Event::System(SystemEvent::Vanished), now));
            } else if !was && seen && !self.slots[index].acting {
                out.extend(self.apply(id, Event::System(SystemEvent::Appeared), now));
            }
        }
        out
    }

    /// 记下这一轮从挂载表读到的容量。
    ///
    /// 与 `on_table` 分开传，是因为两者来源不同：在不在必须逐目标判，容量本来就是整表一次
    /// 读完的。表读不到时调用方传空，槽位里的旧值随之清掉——拿上一次的容量继续画，
    /// 盘上发生了什么就再没人知道了。
    pub fn set_capacity(&mut self, caps: &[Option<Capacity>]) {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            slot.capacity = caps.get(index).copied().flatten();
        }
    }

    /// 走一轮：把到点的目标推进到「探针已发出」或「本轮不必探」。
    pub fn tick(&mut self, now: Tick) -> Vec<Command> {
        let mut out = Vec::new();
        for id in self.due(now) {
            let index = id.0;
            if self.slots[index].probing {
                // 上一个还没回来。不另起一个，把「没回来」当成一次失败投进去：
                // 一个卡在不可中断睡眠里的探针否则会让这个目标从此不再被巡检。
                // `probing` 保持为真——那一个确实还压在那儿，再起一个只会越积越多。
                let mounted = self.slots[index].mounted;
                out.extend(self.observe(id, ProbeOutcome::Hung, mounted, now));
                continue;
            }
            /* 开机头几轮不许用缓存：那几轮要的就是「现在到底通不通」。
               缓存窗十秒比短间隔还长，用缓存顶上等于把上一轮的失败再记一次，
               三轮变成两轮真探，失败计数还多记一遍。 */
            let cache = if self.slots[index].warmup > 0 {
                None
            } else {
                self.cached(id, now)
            };
            match cache {
                Some(outcome) => {
                    let mounted = self.slots[index].mounted;
                    out.extend(self.observe(id, outcome, mounted, now));
                }
                None => self.dispatch_probe(id, now, &mut out),
            }
        }
        out
    }

    /// 探针回来了。
    pub fn on_probe(&mut self, now: Tick, id: TargetId, outcome: ProbeOutcome) -> Vec<Command> {
        if self.retired(id) {
            // 删掉之后才回来的：只把在途标记收掉，结论与缓存都不再更新。
            if let Some(slot) = self.slots.get_mut(id.0) {
                slot.probing = false;
            }
            return Vec::new();
        }
        if let Some(slot) = self.slots.get_mut(id.0) {
            slot.probing = false;
        }
        self.cache
            .insert(self.goals[id.0].host.clone(), (now, outcome));
        let mounted = self.slots[id.0].mounted;
        self.observe(id, outcome, mounted, now)
    }

    /// 探针回来了，并带上墙钟耗时。
    ///
    /// 结论与 [`Self::on_probe`] 完全一样，多记一个毫秒数：界面上「延迟 3 ms」与
    /// 「3 秒没回来」是两件事，而状态只有一个词。耗时来自执行层的计时，不在这里算，
    /// 调度器不看时钟。
    pub fn on_probe_timed(
        &mut self,
        now: Tick,
        id: TargetId,
        outcome: ProbeOutcome,
        millis: u64,
    ) -> Vec<Command> {
        if self.retired(id) {
            return self.on_probe(now, id, outcome);
        }
        if let Some(slot) = self.slots.get_mut(id.0) {
            slot.last_ms = Some(millis);
        }
        self.on_probe(now, id, outcome)
    }

    /// 挂载回来了。`Ok` 只是「命令报成功」，验证探针由状态机随后发出。
    pub fn on_mount(&mut self, now: Tick, id: TargetId, outcome: MountOutcome) -> Vec<Command> {
        if self.retired(id) {
            self.slots[id.0].acting = false;
            /* 删除之后才挂上的卷：删除那一步已经卸过一次，这里再拆一次。
               不这么做，一条在删除瞬间正在进行的挂载会在之后把卷建起来，界面里没有它，
               访达里却有——正是「删了还在」的另一种写法。失败就不是卷，不必动。 */
            return if outcome == MountOutcome::Ok {
                vec![Command::Teardown(id)]
            } else {
                Vec::new()
            };
        }
        self.slots[id.0].acting = false;
        let mounted = outcome == MountOutcome::Ok;
        self.slots[id.0].last_mount = Some(outcome.clone());
        if mounted {
            self.slots[id.0].mounted = true;
        }
        self.apply(id, Event::Mount(outcome), now)
    }

    /// 清障回来了。超时与失败一律算没清掉：目标没达成，不能报成功。
    pub fn on_teardown(&mut self, now: Tick, id: TargetId, outcome: UnmountOutcome) -> Vec<Command> {
        if self.retired(id) {
            self.slots[id.0].acting = false;
            return Vec::new();
        }
        self.slots[id.0].acting = false;
        if outcome.is_success() {
            self.slots[id.0].mounted = false;
        }
        self.apply(id, Event::Teardown(teardown_of(outcome)), now)
    }

    /// 用户动作。
    pub fn on_user(&mut self, now: Tick, id: TargetId, action: UserAction) -> Vec<Command> {
        self.apply(id, Event::User(action), now)
    }

    /// 现在就查一遍：把参与巡检的目标的探期拨到现在。
    ///
    /// 同时丢掉缓存：这是明确要的一次重新检测，拿十秒前的结论糊弄过去，
    /// 等于窗口打开时仍显示旧的判断。只动探期，不动退避计数与状态——
    /// 重置计数会让同一段断线在时间线上记成两次。`Snagged` 与 `Unmoored`
    /// 不在巡检里，自然不动：它们只能由用户动作离开。
    ///
    /// 在途的探针与动作一律跳过：把它们的到点时刻提前，等于把「还没回来」判成失败，
    /// 动作在途时还会让主循环每圈空转。它们本来就会各自回一个新鲜结论。
    pub fn recheck_all(&mut self, now: Tick) {
        if self
            .last_recheck
            .map_or(false, |at| at.until(now) < RECHECK_GAP)
        {
            return;
        }
        let mut touched = false;
        for index in 0..self.slots.len() {
            if self.slots[index].retired
                || !self.slots[index].machine.state().is_polled()
                || self.slots[index].probing
                || self.slots[index].acting
            {
                continue;
            }
            self.slots[index].next_probe = Some(now);
            self.cache.remove(&self.goals[index].host);
            touched = true;
        }
        // 一个都没排到（全在途/全停手）就不算用过这次窗口：解锁那一刻不该被首轮探针吞掉。
        if touched {
            self.last_recheck = Some(now);
        }
    }

    /// 系统事件，只投给一个目标。
    pub fn on_system(&mut self, now: Tick, id: TargetId, event: SystemEvent) -> Vec<Command> {
        self.apply(id, Event::System(event), now)
    }

    /// 系统事件，投给所有目标。网络变化与唤醒属于这类。
    pub fn on_system_all(&mut self, now: Tick, event: SystemEvent) -> Vec<Command> {
        let mut out = Vec::new();
        for index in 0..self.slots.len() {
            out.extend(self.apply(TargetId(index), Event::System(event), now));
        }
        out
    }

    /// 给外部读的挂载事实。`mounted` 来自挂载表，不来自状态机。
    pub fn facts(&self) -> Vec<MountFact> {
        self.goals
            .iter()
            .zip(&self.slots)
            .filter(|(_, slot)| !slot.retired)
            .map(|(goal, slot)| MountFact {
                host: goal.host.clone(),
                share: goal.share.clone(),
                mountpoint: goal.mountpoint.clone(),
                mounted: slot.mounted,
            })
            .collect()
    }

    /// 各目标此刻停在哪，按 `(主机, 共享)` 对齐。换引擎时带过去用，界面不读它。
    ///
    /// 摘掉的目标不再带过去：换引擎的调用方按这张表恢复「上次停在哪」，
    /// 里面不该出现一条已经删掉的共享。
    pub fn states(&self) -> Vec<(String, String, State)> {
        self.goals
            .iter()
            .zip(&self.slots)
            .filter(|(_, slot)| !slot.retired)
            .map(|(goal, slot)| (goal.host.clone(), goal.share.clone(), slot.machine.state()))
            .collect()
    }

    /// 给界面看的一份快照。只读，不触发任何探测。
    ///
    /// 摘掉的目标不出现在里面。带上 `id`：宿主按下标把这条对回配置，
    /// 中间挖空一个槽位时后面的行不会整体错位。
    pub fn snapshot(&self) -> Vec<Entry> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.retired)
            .map(|(index, slot)| Entry {
                id: TargetId(index),
                state: slot.machine.state(),
                fails: slot.machine.fails(),
                auths: slot.machine.auths(),
                mounted: slot.mounted,
                capacity: slot.capacity,
                next_probe: slot.next_probe,
                busy: slot.probing || slot.acting,
                probes: slot.probes,
                last: slot.last,
                last_ms: slot.last_ms,
                last_mount: slot.last_mount.clone(),
            })
            .collect()
    }

    /// 缓存窗内同一台主机的结论。
    ///
    /// 判的是「这条结论有多旧」，不是「离下次到点还有多久」。写反了会把一小时前的成功
    /// 一直当成刚发生的，界面永远显示正常。
    fn cached(&self, id: TargetId, now: Tick) -> Option<ProbeOutcome> {
        let (at, outcome) = *self.cache.get(&self.goals[id.0].host)?;
        if at.until(now) <= self.cache_window {
            Some(outcome)
        } else {
            None
        }
    }

    fn dispatch_probe(&mut self, id: TargetId, now: Tick, out: &mut Vec<Command>) {
        if self.slots[id.0].probing {
            return;
        }
        // 动作在途时先记下来，等动作回来再探：两者共用一条线程时，一次两分钟的强卸
        // 会把巡检拖停，看上去像网络断了，实际只是动作在等。
        if self.slots[id.0].acting {
            self.slots[id.0].next_probe = Some(now);
            return;
        }
        self.slots[id.0].probing = true;
        // 在途期间也要有下一个时刻：探针线程万一回不来，到点才能靠「还没回来」告警。
        // 开机头几轮用短间隔，免得一次没回来就要等到下一个十分钟才发现。
        let base = {
            let slot = &self.slots[id.0];
            let base = slot.machine.policy().base();
            if slot.warmup > 0 {
                base.min(WARMUP_INTERVAL)
            } else {
                base
            }
        };
        self.slots[id.0].next_probe = Some(now.plus(base));
        self.slots[id.0].probes = self.slots[id.0].probes.saturating_add(1);
        out.push(Command::Probe(id));
    }

    /// 把一次探针结论投进状态机，再把动作翻成指令。
    fn observe(
        &mut self,
        id: TargetId,
        outcome: ProbeOutcome,
        mounted: bool,
        now: Tick,
    ) -> Vec<Command> {
        if self.retired(id) {
            return Vec::new();
        }
        // 界面要回答「为什么不通」。状态只有一个词，原因得单独留一份，否则面板上只能写
        // 「脱缆」三个字，用户还得自己猜是名字解析、端口还是凭据。
        self.slots[id.0].last = Some(outcome);
        // 一个真实结论算一轮开机短间隔。探针没回来（Hung）也照样算：
        // 那已经是一次确凿的失败，再按短间隔补三轮只是让它更慢地安静下来。
        self.slots[id.0].warmup = self.slots[id.0].warmup.saturating_sub(1);
        self.apply(
            id,
            Event::Probe(Observation {
                outcome,
                mount_present: mounted,
            }),
            now,
        )
    }

    /// 投事件、翻指令、更新下一次探针时刻。三条路径共用，免得有一处漏掉时间。
    fn apply(&mut self, id: TargetId, event: Event, now: Tick) -> Vec<Command> {
        if self.retired(id) {
            // 删掉的目标不再产生任何动作：在途事件、系统广播、用户点击都到此为止。
            return Vec::new();
        }
        let outcome = self.slots[id.0].machine.apply(event);
        let mut out = Vec::new();

        for action in outcome.actions {
            match action {
                Action::ProbeNow => self.dispatch_probe(id, now, &mut out),
                Action::ProbeAfter(span) => {
                    /* 开机头几轮压到 5 秒：配置是一千二百秒时，第一探失败就要等到二十分钟后。
                       认证失败除外——那是密码错，5 秒连试三次既没用，也像在拿人家服务器试口令；
                       状态机给的 60/120/180 秒本来就是为了让它慢下来。 */
                    let quick = {
                        let slot = &self.slots[id.0];
                        slot.warmup > 0 && !matches!(slot.last, Some(ProbeOutcome::AuthRejected))
                    };
                    let span = if quick { span.min(WARMUP_INTERVAL) } else { span };
                    self.slots[id.0].next_probe = Some(now.plus(span));
                }
                Action::BeginHaul => {
                    out.push(self.begin_action(id));
                }
                Action::ClearObstruction => {
                    self.slots[id.0].acting = true;
                    out.push(Command::Teardown(id));
                }
                Action::Mount => {
                    self.slots[id.0].acting = true;
                    out.push(Command::Mount(id));
                }
                Action::PersistIntent(intent) => out.push(Command::Persist(id, intent)),
                Action::Record(what) => out.push(Command::Record(id, what)),
                Action::Warn(reason) => out.push(Command::Warn(id, reason)),
            }
        }

        // 停手与解缆的目标不再排探针。不清掉的话 `next_wake` 会一直指着过去，
        // 执行层就会空转到下一次用户动作。
        if !self.slots[id.0].machine.state().is_polled() {
            self.slots[id.0].next_probe = None;
        }
        out
    }

    /// 恢复作业的第一步：路径还在就先清障，不在就直接挂。
    ///
    /// 用上一次看到的样子判，可能已经过时。过时的代价是可控的：多挂一次会撞上「挂载点
    /// 非空」自动停手，多拆一次会得到「本来就不在」。反过来先问一遍再决定，就是把一次
    /// 读取摊成两次，换不来更准的答案——两次之间一样会变。
    fn begin_action(&mut self, id: TargetId) -> Command {
        self.slots[id.0].acting = true;
        self.slots[id.0].next_probe = None;
        if self.slots[id.0].mounted {
            Command::Teardown(id)
        } else {
            Command::Mount(id)
        }
    }
}

/// 清障结果归一：只要不是「已经不在」或「成功了」，都算没清掉。
fn teardown_of(outcome: UnmountOutcome) -> TeardownOutcome {
    if outcome.is_success() {
        TeardownOutcome::Cleared
    } else {
        TeardownOutcome::Failed
    }
}

/// 界面用的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: TargetId,
    pub state: State,
    pub fails: u32,
    pub auths: u32,
    pub mounted: bool,
    /// 挂载表里读到的容量。表没读到、或平台这端还没接，就是 `None`。
    pub capacity: Option<Capacity>,
    pub next_probe: Option<Tick>,
    pub busy: bool,
    /// 从进程启动起派出去过几次探针。用来分辨「一直探、每次都好」与「压根没探」。
    pub probes: u32,
    /// 最近一次探针的结论。还没探过时为 `None`。
    pub last: Option<ProbeOutcome>,
    /// 最近一次探针的耗时（毫秒）。结论来自缓存或还没探过时为 `None`。
    pub last_ms: Option<u64>,
    /// 最近一次挂载动作的结果。还没挂过时为 `None`。
    pub last_mount: Option<MountOutcome>,
}
