//! 五态状态机。
//!
//! 只做判定，不做 I/O，也不看时钟：输入是事件，输出是「去哪个状态 + 该发什么动作」。
//! 时钟与线程留给调度器，这样迁移表可以逐格测，不必造真实网络。
//!
//! 两个状态停手但语义相反：`Snagged` 是出了事等处理，`Unmoored` 是用户自己不要了。
//! 两者都没有自动出边——把它们分开的全部价值就在这里，合成一个就会「用户刚弹出又被挂回去」。

use std::time::Duration;

use crate::platform::{MountOutcome, ProbeOutcome};

/// 五个状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// 已挂载且最近一次探针成功。
    Moored,
    /// 判定为不可用。只探针与退避，不动手。
    Adrift,
    /// 恢复阶段的作业中：先清障，再挂，再验证。
    Hauling,
    /// 卡住：认证被拒、挂载点非空这类需要人处理的原因。
    Snagged,
    /// 用户解缆或停用。
    Unmoored,
}

impl State {
    /// 是否参与巡检调度。`Snagged` 与 `Unmoored` 不参与，否则会在等用户处理时不停建会话。
    pub fn is_polled(self) -> bool {
        matches!(self, State::Moored | State::Adrift | State::Hauling)
    }
}

/// 巡检间隔。15/30 秒保留为具名档位，其余按用户填的秒数走；
/// 退避始终以实际秒数为基准，不依赖档位数量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    Secs15,
    Secs30,
    Custom(u64),
}

impl Interval {
    fn base_secs(self) -> u64 {
        match self {
            Interval::Secs15 => 15,
            Interval::Secs30 => 30,
            Interval::Custom(secs) => secs,
        }
    }
}

/// 累计失败多少次后转低频档。
const LOW_FREQUENCY_AFTER: u32 = 20;
/// 低频档的间隔。
const LOW_FREQUENCY_INTERVAL: Duration = Duration::from_secs(300);
/// 连续失败多少次才在时间线上记一条「掉线」。
pub const DROPOUT_THRESHOLD: u32 = 3;
/// 认证失败的重试间隔：60 / 120 / 180 秒，不跟随用户的 15/30 秒档。
const AUTH_DELAYS_SECS: [u64; 3] = [60, 120, 180];
/// 认证失败重试上限。到上限才进 `Snagged`。
const AUTH_ATTEMPTS: u32 = 3;
/// 唤醒之后的静默期：网卡与 DHCP 需要时间，立刻探必然全失败。
const WAKE_SILENCE: Duration = Duration::from_secs(10);

/// 退避与计数策略。判定用次数不用时长——睡眠期间不跑探针，按时长算会让一觉醒来全部变成长期离线。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub interval: Interval,
    /// 程序是否可以自己发起挂载。`false` 时探针照跑、状态照判，
    /// 但「服务器回来、卷不在」不再自动进恢复作业，只有用户动作能挂。
    pub auto_mount: bool,
}

impl Policy {
    pub fn new(interval: Interval) -> Self {
        Policy {
            interval,
            auto_mount: true,
        }
    }

    /// 关掉自动挂载：探针照跑，只有用户动作能挂。
    pub fn manual(self) -> Self {
        Policy {
            auto_mount: false,
            ..self
        }
    }

    /// 基础间隔。
    pub fn base(&self) -> Duration {
        Duration::from_secs(self.interval.base_secs())
    }

    /// 连续失败 `fails` 次后的下一次间隔：`1,1,2,2,2,4,4…`，封顶 4 倍。
    ///
    /// 达到低频档阈值后改成固定 5 分钟，不再继续放大——继续放大只会让「服务器回来了」
    /// 这件事被发现得更晚，而那时用户早就发现了。
    pub fn backoff(&self, fails: u32) -> Duration {
        if fails >= LOW_FREQUENCY_AFTER {
            return LOW_FREQUENCY_INTERVAL;
        }
        let multiplier: u64 = match fails {
            0..=2 => 1,
            3..=5 => 2,
            _ => 4,
        };
        Duration::from_secs(self.interval.base_secs() * multiplier)
    }

    /// 认证失败第 `attempt` 次之后的间隔。超过上限时返回最后一个值，调用方本就不该再排了。
    pub fn auth_delay(&self, attempt: u32) -> Duration {
        let index = (attempt.saturating_sub(1) as usize).min(AUTH_DELAYS_SECS.len() - 1);
        Duration::from_secs(AUTH_DELAYS_SECS[index])
    }

    /// 唤醒之后第一轮探测的等待时长。
    pub fn wake_silence(&self) -> Duration {
        WAKE_SILENCE
    }
}

/// 探针带回的观测：结果，以及挂载表里现在还有没有这条路径。
///
/// 两件事必须一起看：服务器答了不等于卷还在，卷在也不等于能用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    pub outcome: ProbeOutcome,
    pub mount_present: bool,
}

/// 清障结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeardownOutcome {
    Cleared,
    Failed,
}

/// 用户的显式动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserAction {
    Unmount,
    Mount,
    Retry,
    Disable,
    Enable,
    /// 处理完阻塞原因（改了密码、清了挂载点）。
    Resolve,
}

/// 系统事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemEvent {
    /// 网络接口变化。网络是真的变了，立刻探能马上确认。
    NetworkChanged,
    /// 系统从睡眠唤醒。这条只能当提示，必须先等静默期。
    Resumed,
    /// 挂载表条目消失，且不是本方动作。
    Vanished,
    /// 挂载表里又出现了配置路径，且不是本方动作。
    Appeared,
}

/// 事件。四类来源分开，避免把平台返回的结果与人的操作混成一个枚举值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Probe(Observation),
    Mount(MountOutcome),
    Teardown(TeardownOutcome),
    User(UserAction),
    System(SystemEvent),
}

/// 用户意图。必须落盘跨重启保留，否则用户手动弹出的卷会被重新挂回去。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Mounted,
    Unmounted,
}

/// 需要写进时间线的事项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timeline {
    /// 连续失败达到阈值。界面在第一次失败时就已经是脱缆了，这条只用于统计「掉线次数」。
    Dropout,
    /// 从脱缆恢复到已挂载。
    Recovered,
    /// 卷挂上了、验证也通过，但此前没有掉线记录。首次挂载与手动挂载走这条，
    /// 让「连接成功」也能在事件里看见。
    Connected,
}

/// 迁移之后要做的事。状态机只说要做什么，不自己做。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// 立刻探一次。
    ProbeNow,
    /// 等这么久再探。
    ProbeAfter(Duration),
    /// 进入恢复作业：先查挂载表，路径还在就清障，不然直接挂。
    ///
    /// 拆成这一步是因为状态机不看挂载表——由调度器查完再投 `Teardown` 或 `Mount`。
    BeginHaul,
    /// 恢复期清障：卸载旧挂载。
    ClearObstruction,
    /// 发起挂载。
    Mount,
    /// 落盘用户意图。
    PersistIntent(Intent),
    /// 写时间线。
    Record(Timeline),
    /// 告警。只记录，不升级成重试删除。
    ///
    /// 带字符串而不是静态字面量：平台层拿到的错误原文必须能原样进时间线，
    /// 否则界面只能说「失败了」，用户问的却是「为什么」。
    Warn(String),
}

/// 一次迁移的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub from: State,
    pub to: State,
    pub actions: Vec<Action>,
}

/// 状态机本体。每个目标一个，不共享。
#[derive(Debug, Clone)]
pub struct Machine {
    state: State,
    policy: Policy,
    /// 连续失败次数，遇到成功清零。
    fails: u32,
    /// 连续认证失败次数，独立于 `fails`。
    auths: u32,
    /// 是否已经为这一轮失败记过「掉线」，避免每次失败都记一条。
    dropout_recorded: bool,
}

/// 单次批量执行的动作上限，防止规则写错导致一次事件引发无限动作。
const MAX_ACTIONS: usize = 8;

impl Machine {
    /// 从某个状态起步。重启后由挂载表与配置重建初值，所以起点是外部给的。
    pub fn new(state: State, policy: Policy) -> Self {
        Machine {
            state,
            policy,
            fails: 0,
            auths: 0,
            dropout_recorded: false,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn fails(&self) -> u32 {
        self.fails
    }

    pub fn auths(&self) -> u32 {
        self.auths
    }

    pub fn policy(&self) -> Policy {
        self.policy
    }

    /// 投递一个事件，拿到新状态与该做的事。
    pub fn apply(&mut self, event: Event) -> Outcome {
        let from = self.state;
        let mut actions = Vec::new();
        let to = self.next(event, &mut actions);
        debug_assert!(actions.len() <= MAX_ACTIONS, "一次事件引发的动作过多");
        self.state = to;
        Outcome { from, to, actions }
    }

    fn next(&mut self, event: Event, actions: &mut Vec<Action>) -> State {
        match (self.state, event) {
            // ── 已挂载 ──────────────────────────────────────────────
            (State::Moored, Event::Probe(obs)) => match obs.outcome {
                ProbeOutcome::Ok => {
                    self.reset_counts();
                    actions.push(Action::ProbeAfter(self.policy.base()));
                    State::Moored
                }
                ProbeOutcome::AuthRejected => {
                    // 认证失败不共用普通失败的退避：它撞的是账号锁定阈值。
                    self.auths += 1;
                    self.handle_auth(actions)
                }
                _ => {
                    self.fails = 1;
                    self.dropout_recorded = false;
                    actions.push(Action::ProbeAfter(self.policy.backoff(self.fails)));
                    State::Adrift
                }
            },
            (State::Moored, Event::System(SystemEvent::Vanished)) => {
                // 卷自己走了。重挂前必须先确认挂载点非空，那是进入恢复阶段之后的事。
                self.fails = 1;
                self.dropout_recorded = false;
                actions.push(Action::ProbeAfter(self.policy.backoff(self.fails)));
                State::Adrift
            }
            (State::Moored, Event::System(SystemEvent::NetworkChanged)) => {
                // 网络真的变了，立刻探，不改状态：每一次抖动都进脱缆会把「掉线次数」灌成噪音。
                actions.push(Action::ProbeNow);
                State::Moored
            }
            (State::Moored, Event::System(SystemEvent::Resumed)) => {
                self.reset_counts();
                actions.push(Action::ProbeAfter(self.policy.wake_silence()));
                State::Moored
            }
            (State::Moored, Event::User(UserAction::Unmount)) => {
                actions.push(Action::PersistIntent(Intent::Unmounted));
                // 卸载不是只写意图：卷还挂着就得真的拆，否则界面说已卸载、盘符还在。
                actions.push(Action::ClearObstruction);
                State::Unmoored
            }
            (State::Moored, Event::User(UserAction::Disable)) => {
                actions.push(Action::PersistIntent(Intent::Unmounted));
                // 停用不等于卸载：若还挂着，先卸。卸载失败由上层告警，不在这里判。
                actions.push(Action::ClearObstruction);
                State::Unmoored
            }

            // ── 脱缆 ────────────────────────────────────────────────
            (State::Adrift, Event::Probe(obs)) => match obs.outcome {
                ProbeOutcome::Ok => {
                    // 先记下「丢过没有」，再清计数——清完这个标记就没了。
                    //
                    // `Recovered` 只能跟在 `Dropout` 后面。否则每次启动，一个从来没掉过的
                    // 健康目标都会往时间线里写一条「已恢复」，那是它第一次被看见而已。
                    let lost = self.dropout_recorded;
                    self.reset_counts();
                    if lost {
                        actions.push(Action::Record(Timeline::Recovered));
                    }
                    if obs.mount_present {
                        // 服务器回来了、卷也还在：按迁移表直接回到已挂载。
                        actions.push(Action::ProbeAfter(self.policy.base()));
                        State::Moored
                    } else if self.policy.auto_mount {
                        // 服务器回来了但卷不见了，去挂。挂完还要再探一次才算恢复。
                        actions.push(Action::BeginHaul);
                        State::Hauling
                    } else {
                        // 手动模式：服务器在、卷不在，也不许自己挂。
                        // 仍按基础间隔继续探，否则「在不在线」就没人回答了。
                        actions.push(Action::ProbeAfter(self.policy.base()));
                        State::Adrift
                    }
                }
                ProbeOutcome::AuthRejected => {
                    self.auths += 1;
                    self.handle_auth(actions)
                }
                _ => {
                    self.fails += 1;
                    if self.fails >= DROPOUT_THRESHOLD && !self.dropout_recorded {
                        self.dropout_recorded = true;
                        actions.push(Action::Record(Timeline::Dropout));
                    }
                    actions.push(Action::ProbeAfter(self.policy.backoff(self.fails)));
                    State::Adrift
                }
            },
            (State::Adrift, Event::System(SystemEvent::Vanished)) => {
                // 计数不清零：卷消失不是恢复的证据。
                actions.push(Action::ProbeAfter(self.policy.backoff(self.fails.max(1))));
                State::Adrift
            }
            (State::Adrift, Event::System(SystemEvent::Appeared)) => {
                // 路径又出现了：先探一次。探通且卷在，就能直接回已挂载，不用等退避到点。
                actions.push(Action::ProbeNow);
                State::Adrift
            }
            (State::Adrift, Event::System(SystemEvent::Resumed)) => {
                self.reset_counts();
                actions.push(Action::ProbeAfter(self.policy.wake_silence()));
                State::Adrift
            }
            (State::Adrift, Event::System(SystemEvent::NetworkChanged)) => {
                actions.push(Action::ProbeNow);
                State::Adrift
            }
            (State::Adrift, Event::User(UserAction::Retry)) => {
                self.reset_counts();
                actions.push(Action::BeginHaul);
                State::Hauling
            }
            (State::Adrift, Event::User(UserAction::Unmount | UserAction::Disable)) => {
                actions.push(Action::PersistIntent(Intent::Unmounted));
                State::Unmoored
            }

            // ── 恢复作业中 ──────────────────────────────────────────
            (State::Hauling, Event::Teardown(TeardownOutcome::Cleared)) => {
                // 旧挂载清掉了，紧接着挂。
                actions.push(Action::Mount);
                State::Hauling
            }
            (State::Hauling, Event::Teardown(TeardownOutcome::Failed)) => {
                // 卸载失败只告警、回脱缆等下一轮。绝不升级成重试删除。
                actions.push(Action::Warn("清障失败，留在脱缆等待，不重试删除".into()));
                actions.push(Action::ProbeAfter(self.policy.backoff(self.fails.max(1))));
                State::Adrift
            }
            (State::Hauling, Event::Mount(MountOutcome::Ok)) => {
                // 挂上了不等于能用，必须再探一次才算恢复。
                actions.push(Action::ProbeNow);
                State::Hauling
            }
            (State::Hauling, Event::Mount(MountOutcome::MountpointDirty)) => {
                // 挂载点非空，重挂会遮蔽本地新文件。交给人处理。
                actions.push(Action::Warn("挂载点非空，需人工确认".into()));
                State::Snagged
            }
            (State::Hauling, Event::Mount(MountOutcome::NoCredential)) => {
                // 没有密码就没有可试的东西：自动重试只会把同一次空凭据重复一遍。
                actions.push(Action::Warn("这台服务器还没存密码，填好后再重试".into()));
                State::Snagged
            }
            (State::Hauling, Event::Mount(MountOutcome::CredentialConflict)) => {
                // 被挡的不是密码，是「这台服务器上已经有一套别的凭据」。
                actions.push(Action::Warn("这台服务器上已有别的凭据建立的连接，先断开它或改成同一个账号".into()));
                State::Snagged
            }
            (State::Hauling, Event::Mount(MountOutcome::AuthRejected)) => {
                self.auths += 1;
                self.handle_auth(actions)
            }
            (State::Hauling, Event::Mount(MountOutcome::Elsewhere(path))) => {
                // 同一共享已经由别的程序挂在别处：数据是好的，只是不在我们的挂载点。
                // 再挂一次系统只会回「已存在」，退避重试不会有第二种结果——停下等人决定。
                actions.push(Action::Warn(format!("已由别的程序挂在 {path}")));
                State::Snagged
            }
            (State::Hauling, Event::Mount(MountOutcome::Busy)) => {
                // 盘符或挂载点被占：退避照算，但必须留一行——否则界面看起来就是「什么都没发生」。
                self.fails += 1;
                actions.push(Action::Warn("挂载点或盘符被占用，下一轮再试".into()));
                actions.push(Action::ProbeAfter(self.policy.backoff(self.fails)));
                State::Adrift
            }
            (State::Hauling, Event::Mount(MountOutcome::Other(reason))) => {
                // 平台层带回来的原文直接进时间线：用户能看到的唯一线索就是它。
                self.fails += 1;
                actions.push(Action::Warn(reason));
                actions.push(Action::ProbeAfter(self.policy.backoff(self.fails)));
                State::Adrift
            }
            (State::Hauling, Event::Mount(MountOutcome::Timeout)) => {
                // 与上面同一条边：超时也是失败，退避照算。多一条告警是因为这一类的现场
                // 最容易误读——连接可能在本程序报失败之后才建起来，日志里得留下这个线索。
                self.fails += 1;
                actions.push(Action::Warn("挂载超时：服务器没有在时限内回应".into()));
                actions.push(Action::ProbeAfter(self.policy.backoff(self.fails)));
                State::Adrift
            }
            (State::Hauling, Event::Probe(obs)) => match obs.outcome {
                // 挂载后的验证探针成功，此时才算恢复完成。
                ProbeOutcome::Ok => {
                    // 同上：只有真的丢过才记恢复。上一步 `BeginHaul` 那条已经记过了，
                    // 这里再记一遍就是同一次恢复写两条。
                    let lost = self.dropout_recorded;
                    self.reset_counts();
                    if lost {
                        actions.push(Action::Record(Timeline::Recovered));
                    } else {
                        actions.push(Action::Record(Timeline::Connected));
                    }
                    actions.push(Action::ProbeAfter(self.policy.base()));
                    State::Moored
                }
                ProbeOutcome::AuthRejected => {
                    self.auths += 1;
                    self.handle_auth(actions)
                }
                _ => {
                    // 挂上了但不通。计数继续累计，别把它当成一次成功。
                    self.fails += 1;
                    actions.push(Action::ProbeAfter(self.policy.backoff(self.fails)));
                    State::Adrift
                }
            },
            (State::Hauling, Event::System(SystemEvent::Vanished)) => {
                // 自己的挂载没了：可能正是我们自己清的障，不当作外部原因。
                State::Hauling
            }
            (State::Hauling, Event::User(UserAction::Disable | UserAction::Unmount)) => {
                actions.push(Action::PersistIntent(Intent::Unmounted));
                State::Unmoored
            }

            // ── 卡住 ────────────────────────────────────────────────
            (State::Snagged, Event::User(UserAction::Retry | UserAction::Resolve)) => {
                self.reset_counts();
                actions.push(Action::BeginHaul);
                State::Hauling
            }
            (State::Snagged, Event::User(UserAction::Unmount | UserAction::Disable)) => {
                actions.push(Action::PersistIntent(Intent::Unmounted));
                State::Unmoored
            }

            // ── 解缆 ────────────────────────────────────────────────
            (State::Unmoored, Event::User(UserAction::Mount | UserAction::Enable)) => {
                actions.push(Action::PersistIntent(Intent::Mounted));
                actions.push(Action::BeginHaul);
                State::Hauling
            }

            // 其余组合都是「不该发生」或「刻意不动」：保持原状态，不发任何动作。
            // 尤其 Snagged 与 Unmoored 没有任何自动出边——只有用户动作能把它们带出去。
            _ => self.state,
        }
    }

    fn reset_counts(&mut self) {
        self.fails = 0;
        self.auths = 0;
        self.dropout_recorded = false;
    }

    /// 认证失败的统一去向：到上限停手，否则按 60 / 120 / 180 秒退避。
    ///
    /// 一次就停手会把刚重启的服务器永久卡住——那段时间认证本来就会失败，不是密码错。
    fn handle_auth(&self, actions: &mut Vec<Action>) -> State {
        if self.auths >= AUTH_ATTEMPTS {
            return State::Snagged;
        }
        actions.push(Action::ProbeAfter(self.policy.auth_delay(self.auths)));
        State::Adrift
    }
}
