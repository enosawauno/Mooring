//! 执行层：把调度器的指令变成线程。
//!
//! 这一层只做四件事：读表、发指令、收结果、等下一次到点。判断全在 [`Scheduler`] 里，
//! 这里没有一条 `if` 是在决定「该不该挂」。
//!
//! 三条并发约束落在这里：
//!
//! 探针有全局额度，同一台主机同时只放一个。额度不够的排到队里，不新开线程——一台 NAS 上
//! 挂五个共享时，同时开五个会话只会让五个一起变慢，而它们问的是同一件事。
//!
//! 动作与探针各自开线程。动作可能被一次强卸拖住两分钟以上（实测服务器不可达时更久），
//! 与探针共用线程时巡检会停摆，界面上看着像网络断了，实际只是动作在等。
//!
//! 界面只读快照。`snapshot` 拿锁取一份副本，不触发任何探测。

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::platform::{
    self, EventPoll, EventSource, MountEntry, MountOutcome, Platform, ProbeOutcome, UnmountOutcome,
    WatchEvent, PROBE_CONCURRENCY_GLOBAL,
};
use crate::scheduler::{Command, Entry, Goal, MountFact, Scheduler, TargetId, Tick};
use crate::state::{Intent, Policy, State, SystemEvent, Timeline, UserAction};

/// 记账：时间线、告警、用户意图。
///
/// 单写者，且放在执行层外面：写日志慢了不该拖住巡检。
///
/// 三个方法都收 [`Goal`] 而不是序号：落盘之后要能认出「这是哪个共享」，序号只在一份
/// 配置里有意义，写进文件就成了谜语。
pub trait Recorder: Send + Sync {
    fn timeline(&self, goal: &Goal, what: Timeline);
    fn warn(&self, goal: &Goal, reason: &str);
    fn intent(&self, goal: &Goal, intent: Intent);
    /// 一份供外部程序读的挂载事实。默认不写：只有落盘的实现关心它。
    fn mounts(&self, _facts: &[MountFact], _table_ok: bool) {}
}

/// 什么都不记。给还没接日志的调用方与测试用。
pub struct Silent;

impl Recorder for Silent {
    fn timeline(&self, _goal: &Goal, _what: Timeline) {}
    fn warn(&self, _goal: &Goal, _reason: &str) {}
    fn intent(&self, _goal: &Goal, _intent: Intent) {}
}

/// 工作线程回到主循环的消息。
enum Msg {
    Probe(TargetId, ProbeOutcome, u64),
    Mount(TargetId, MountOutcome),
    Teardown(TargetId, UnmountOutcome),
    User(TargetId, UserAction),
    System(SystemEvent),
    /// 把全部巡检目标立刻重探一遍。
    Recheck,
    Stop,
}

struct Ctx<P> {
    platform: Arc<P>,
    sched: Mutex<Scheduler>,
    recorder: Arc<dyn Recorder>,
    /// 下一枚挂载最早可以起跑的时刻。见 [`MOUNT_PACE`]。
    mount_slot: Mutex<Option<Instant>>,
    /// 挂载一直超时时的自愈记录：连着几次、上次重启代理是什么时候。
    heal: Mutex<Heal>,
}

/// 相邻两次挂载至少隔这么久。
///
/// 开机时所有目标同时到点，一股脑扑上去会把系统那边负责网络挂载的代理堵死——
/// 堵住之后每一次都超时，看上去就是「全都挂不上」。错开一秒多，代价可忽略。
const MOUNT_PACE: Duration = Duration::from_millis(1200);

/// 连续这么多次挂载超时，才怀疑是挂载代理僵住。
const HEAL_STREAK: u32 = 2;

/// 两次自愈之间至少隔这么久：重启代理会影响当前会话里别的挂载，不能连着做。
const HEAL_COOLDOWN: Duration = Duration::from_secs(600);

#[derive(Default)]
struct Heal {
    streak: u32,
    last: Option<Instant>,
}

/// 守望线程每次最多等这么久。
///
/// 比巡检周期短得多：事件是「提个醒」，慢两秒不改变结论。也不能太长——`Drop` 时线程要靠
/// 这个间隔回来看到停止标记，等十秒退出会让关闭看起来像卡住。
const WATCH_POLL: Duration = Duration::from_secs(2);

/// 引擎。持有主循环线程与守望线程，`Drop` 时都停掉。
pub struct Engine<P: Platform> {
    ctx: Arc<Ctx<P>>,
    tx: Sender<Msg>,
    handle: Option<JoinHandle<()>>,
    watch: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl<P: Platform + 'static> Engine<P> {
    /// 起一个引擎，立刻开始第一轮巡检。所有目标都按「该挂着」处理。
    pub fn start(
        platform: P,
        goals: Vec<Goal>,
        policy: Policy,
        recorder: Arc<dyn Recorder>,
    ) -> Self {
        let policies = vec![policy; goals.len()];
        Engine::build(platform, goals, policies, recorder, |_| Intent::Mounted, |_| None)
    }

    /// 起一个引擎，并沿用上次落盘的用户意图。
    ///
    /// 上次被用户解缆的目标不会参与巡检：不沿用意图的话，一次重启就会把所有手动弹出的
    /// 卷挂回去，看起来像程序在跟用户对着干。
    pub fn start_restored(
        platform: P,
        goals: Vec<Goal>,
        policy: Policy,
        recorder: Arc<dyn Recorder>,
        intents: &crate::store::Intents,
    ) -> Self {
        let policies = vec![policy; goals.len()];
        Engine::build(platform, goals, policies, recorder, |goal| intents.of(goal), |_| None)
    }

    /// 每个目标带自己的间隔档，并沿用上次落盘的意图。配置是逐目标写间隔的，走这条。
    pub fn start_with(
        platform: P,
        goals: Vec<Goal>,
        policies: Vec<Policy>,
        recorder: Arc<dyn Recorder>,
        intents: &crate::store::Intents,
    ) -> Self {
        Engine::build(platform, goals, policies, recorder, |goal| intents.of(goal), |_| None)
    }

    /// 同上，并带上各目标上一个引擎里停在哪个状态。
    ///
    /// 配置里改一条就要重建引擎，重建不等于所有目标都掉线了。没有这一格，健康目标会先
    /// 退回初态闪一下红，`Snagged` 还会被重新拖进巡检。
    pub fn start_with_prev(
        platform: P,
        goals: Vec<Goal>,
        policies: Vec<Policy>,
        recorder: Arc<dyn Recorder>,
        intents: &crate::store::Intents,
        prev: impl Fn(&Goal) -> Option<State>,
    ) -> Self {
        Engine::build(platform, goals, policies, recorder, |goal| intents.of(goal), prev)
    }

    fn build(
        platform: P,
        goals: Vec<Goal>,
        policies: Vec<Policy>,
        recorder: Arc<dyn Recorder>,
        intent: impl Fn(&Goal) -> Intent,
        prev: impl Fn(&Goal) -> Option<State>,
    ) -> Self {
        let ctx = Arc::new(Ctx {
            platform: Arc::new(platform),
            sched: Mutex::new(Scheduler::restore_with_prev(goals, policies, intent, prev)),
            recorder,
            mount_slot: Mutex::new(None),
            heal: Mutex::new(Heal::default()),
        });
        let (tx, rx) = channel();
        let work = Arc::clone(&ctx);
        let sender = tx.clone();
        let handle = thread::spawn(move || run(work, rx, sender));

        // 事件源在这里建、在线程里用：建的时候要 `&Platform`，而平台对象已经被包进
        // `Arc` 交给主循环了。放在外面建一次，省得守望线程再借一次平台。
        let stop = Arc::new(AtomicBool::new(false));
        let source = ctx.platform.watch();
        let watcher_stop = Arc::clone(&stop);
        let watcher_tx = tx.clone();
        let watch = thread::spawn(move || watch_loop(source, watcher_stop, watcher_tx));

        Engine {
            ctx,
            tx,
            handle: Some(handle),
            watch: Some(watch),
            stop,
        }
    }

    /// 界面用：一份快照，不触发探测。已删除的目标不在里面。
    pub fn snapshot(&self) -> Vec<Entry> {
        lock(&self.ctx.sched).snapshot()
    }

    /// 把一条目标从巡检里摘掉，其余目标的状态、计时、探测曲线一律不动。
    ///
    /// 直接改调度器、不走消息队列：配置里那条已经删了，排队等主循环的这段时间里
    /// 不该再为它建一次会话。在途结果按原编号回来时由调度器自己丢弃。
    pub fn retire(&self, id: TargetId) -> bool {
        lock(&self.ctx.sched).retire(id)
    }

    pub fn retired(&self, id: TargetId) -> bool {
        lock(&self.ctx.sched).retired(id)
    }

    /// 还在册的目标数（不含已删除）。
    pub fn active(&self) -> usize {
        lock(&self.ctx.sched).active()
    }

    /// 各目标此刻停在哪。换引擎时带过去，免得好好的目标先闪一下红。
    pub fn states(&self) -> Vec<(String, String, State)> {
        lock(&self.ctx.sched).states()
    }

    /// 用户动作：解缆、重试、停用、处理完阻塞。
    pub fn user(&self, id: TargetId, action: UserAction) {
        let _ = self.tx.send(Msg::User(id, action));
    }

    /// 把全部巡检目标立刻重探一遍。停手与解缆的目标不动。
    pub fn recheck_all(&self) {
        let _ = self.tx.send(Msg::Recheck);
    }

    /// 网络变化或系统唤醒。只当提示，判断仍然是重新探一遍。
    pub fn system(&self, event: SystemEvent) {
        let _ = self.tx.send(Msg::System(event));
    }
}

impl<P: Platform> Drop for Engine<P> {
    fn drop(&mut self) {
        // 先立停止标记再唤醒主循环：守望线程正卡在 `poll` 里，不立标记它要等满一个
        // `WATCH_POLL` 才回来。
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.tx.send(Msg::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.watch.take() {
            let _ = handle.join();
        }
    }
}

/// 守望线程：把平台事件翻成系统事件投进主循环。
///
/// 三种结果分开处理：有事件就投，`Idle` 继续等，`Closed` **直接退出线程**——那不是
/// 「暂时没事」，是「这个平台没有事件源」，留在这里空转只会白烧 CPU，而巡检本来就按周期跑。
fn watch_loop(source: Box<dyn EventSource>, stop: Arc<AtomicBool>, tx: Sender<Msg>) {
    while !stop.load(Ordering::Relaxed) {
        match source.poll(WATCH_POLL) {
            EventPoll::Event(event) => {
                // 卷消失不从这里走：事件源只知道「某个路径没了」，判定却要落到具体目标上，
                // 投一条全局事件会让所有目标一起被算作「卷不见了」。那条边由主循环比对
                // 挂载表得出来，比事件源准。
                let system = match event {
                    WatchEvent::NetworkChanged => SystemEvent::NetworkChanged,
                    WatchEvent::Resumed => SystemEvent::Resumed,
                    WatchEvent::VolumeVanished(_) => continue,
                };
                if tx.send(Msg::System(system)).is_err() {
                    return;
                }
            }
            EventPoll::Idle => {}
            EventPoll::Closed => return,
        }
    }
}

/// 主循环。
fn run<P: Platform + 'static>(ctx: Arc<Ctx<P>>, rx: Receiver<Msg>, tx: Sender<Msg>) {
    let start = Instant::now();
    let mut budget = Budget::default();
    let mut queued: VecDeque<TargetId> = VecDeque::new();
    let mut table: Option<Vec<MountEntry>> = None;
    let mut table_at: Option<Tick> = None;

    loop {
        let now = tick_since(start);
        // 表最多每秒读一次。Windows 上读一次要起一个 PowerShell（约 300 毫秒），一轮里
        // 每条探针结果都读一遍，五个共享就是十次进程启动；而这张表只用来回答「还在不在」，
        // 比探针间隔短得多的陈旧无所谓。
        if table_at.map_or(true, |at| at.until(now) >= TABLE_MIN_INTERVAL) {
            table = ctx.platform.list_mounts();
            table_at = Some(now);
        }
        let mut work: VecDeque<Command> = round(&ctx, now, table.as_deref()).into();
        dispatch(&ctx, &tx, &mut work, &mut budget, &mut queued);
        publish(&ctx, table.is_some());

        let message = match wait(&ctx, &rx, tick_since(start)) {
            Woke::Stop => return,
            // 到点了，没有消息：回循环顶部再走一轮。
            Woke::Due => continue,
            Woke::Message(message) => message,
        };

        let now = tick_since(start);
        let commands = match message {
            Msg::Stop => return,
            Msg::Probe(id, outcome, millis) => {
                budget.release(&host_of(&ctx, id));
                lock(&ctx.sched).on_probe_timed(now, id, outcome, millis)
            }
            // 本方动作改的就是这张表，缓存必须当场作废：拿动作之前读到的那份去比，
            // 会得出「刚挂上的卷又不见了」，把目标一次一次送回脱缆。
            Msg::Mount(id, outcome) => {
                table = None;
                table_at = None;
                /* 同一次故障会连累所有目标：挂载代理僵住时，每个目标都按时超时。
                   连续两次超时就问平台要不要把它松开——只问一次，之后有冷却；
                   重启代理会影响当前会话里别的挂载，不能反复做。 */
                if matches!(outcome, MountOutcome::Timeout) && heal_due(&ctx) {
                    if let Some(done) = ctx.platform.revive_mount_agent() {
                        ctx.recorder.warn(&goal_of(&ctx, id), &done);
                    }
                }
                lock(&ctx.sched).on_mount(now, id, outcome)
            }
            Msg::Teardown(id, outcome) => {
                table = None;
                table_at = None;
                lock(&ctx.sched).on_teardown(now, id, outcome)
            }
            Msg::User(id, action) => lock(&ctx.sched).on_user(now, id, action),
            Msg::System(event) => lock(&ctx.sched).on_system_all(now, event),
            Msg::Recheck => {
                lock(&ctx.sched).recheck_all(now);
                Vec::new()
            }
        };
        work = commands.into();
        dispatch(&ctx, &tx, &mut work, &mut budget, &mut queued);
        publish(&ctx, table.is_some());
    }
}

/// 把当前挂载事实摊给外部程序读。锁只用来取一份副本，写盘在锁外。
fn publish<P: Platform>(ctx: &Ctx<P>, table_ok: bool) {
    let facts = lock(&ctx.sched).facts();
    ctx.recorder.mounts(&facts, table_ok);
}

/// 这一轮为什么醒了。
enum Woke {
    Message(Msg),
    /// 睡到了下一个到点时刻，没有消息。
    Due,
    Stop,
}

/// 睡到最近一个到点时刻，或者等到一条消息。
fn wait<P: Platform>(ctx: &Arc<Ctx<P>>, rx: &Receiver<Msg>, now: Tick) -> Woke {
    let span = match lock(&ctx.sched).next_wake() {
        // 还有得等：睡到那一刻，中间来消息也会醒。
        Some(at) if at > now => Some(now.until(at)),
        // 已经到点了：不睡，立刻再来一轮。
        Some(_) => Some(Duration::ZERO),
        // 没有谁在等探针：等消息，不再空转。
        None => None,
    };
    let received = match span {
        Some(span) => rx.recv_timeout(span),
        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
    };
    match received {
        Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => Woke::Stop,
        Err(RecvTimeoutError::Timeout) => Woke::Due,
        Ok(message) => Woke::Message(message),
    }
}

/// 一轮：看表、推进调度。
///
/// 表由调用方带进来而不是在这里读，因为读表是 I/O；带进来的那一份可能是几秒前的，
/// 用来判「还在不在」足够。一次读全表：分目标问会把同一次读取摊成 N 次。
fn round<P: Platform>(ctx: &Arc<Ctx<P>>, now: Tick, table: Option<&[MountEntry]>) -> Vec<Command> {
    let mut sched = lock(&ctx.sched);
    // 先取出来，再可变借用：闭包里不能再借 `sched`。
    let previous = sched.snapshot();
    let goals: Vec<_> = sched
        .goals()
        .iter()
        .map(|goal| (goal.mountpoint.clone(), goal.host.clone(), goal.share.clone()))
        .collect();
    let mounts: Vec<_> = goals.iter().map(|(path, _, _)| path.clone()).collect();
    // 容量与「在不在」同源：都来自这一份表。区别是前者整表扫一遍就够，后者要逐目标比。
    // 表读不到时一律传空，让槽位里的旧容量跟着清掉，不拿上一次的数继续画。
    let caps: Vec<_> = mounts
        .iter()
        .map(|path| table.and_then(|entries| platform::capacity_at(entries, path)))
        .collect();
    sched.set_capacity(&caps);
    let mut out = sched.on_table(now, |id| match table {
        // 比较规则走核心层那一份，不要在这里自己写 `==`：内核报的是真实路径，配置里写的
        // 常是软链那一条，直接比会把挂着的卷判成没挂，然后去挂一个已经挂着的挂载点。
        // 同时还必须比远端：盘符上挂着**别的共享**不算这个目标已挂。
        Some(entries) => platform::mount_present_for(
            entries,
            &goals[id.0].1,
            &goals[id.0].2,
            &goals[id.0].0,
        ),
        // 表读不到就不敢断言「不在」：那会把全绿判断成全掉，触发一轮重挂。
        None => previous[id.0].mounted,
    });
    out.extend(sched.tick(now));
    out
}

/// 把一趟指令跑掉。跑的过程中会产生新指令（挂完立刻要验证），所以是个队列而不是递归。
fn dispatch<P: Platform + 'static>(
    ctx: &Arc<Ctx<P>>,
    tx: &Sender<Msg>,
    work: &mut VecDeque<Command>,
    budget: &mut Budget,
    queued: &mut VecDeque<TargetId>,
) {
    while let Some(command) = work.pop_front() {
        match command {
            Command::Probe(id) => {
                let host = host_of(ctx, id);
                if budget.allow(&host) {
                    budget.take(&host);
                    spawn_probe(ctx, tx, id);
                } else {
                    queued.push_back(id);
                }
            }
            Command::Mount(id) => spawn_mount(ctx, tx, id),
            Command::Teardown(id) => spawn_teardown(ctx, tx, id),
            Command::Record(id, what) => ctx.recorder.timeline(&goal_of(ctx, id), what),
            Command::Warn(id, reason) => ctx.recorder.warn(&goal_of(ctx, id), &reason),
            Command::Persist(id, intent) => ctx.recorder.intent(&goal_of(ctx, id), intent),
        }
    }

    // 队列里的趁有额度放出去，保持原顺序：界面上的结果才按配置顺序回来。
    let mut still = VecDeque::new();
    while let Some(id) = queued.pop_front() {
        let host = host_of(ctx, id);
        if budget.allow(&host) {
            budget.take(&host);
            spawn_probe(ctx, tx, id);
        } else {
            still.push_back(id);
        }
    }
    *queued = still;
}

fn spawn_probe<P: Platform + 'static>(ctx: &Arc<Ctx<P>>, tx: &Sender<Msg>, id: TargetId) {
    let ctx = Arc::clone(ctx);
    let tx = tx.clone();
    thread::spawn(move || {
        let goal = lock(&ctx.sched).goal(id).clone();
        let started = Instant::now();
        let outcome = ctx.platform.probe(&goal.target(), platform::timeout::PROBE);
        // 耗时在这里量，不在调度器里：调度器不看时钟，而「3 ms」与「3 秒没回来」
        // 在界面上是两句不同的话。
        let millis = started.elapsed().as_millis() as u64;
        let _ = tx.send(Msg::Probe(id, outcome, millis));
    });
}

/// 记一次挂载超时，并回答「现在该试着松开挂载代理吗」。
///
/// 判据只有两条：连着超时到阈值、且距上次动手已经过了冷却。不猜代理死活——
/// 平台若发现没什么可做，会回 `None`，这里也不会再问第二遍。
fn heal_due(ctx: &Ctx<impl Platform>) -> bool {
    let mut heal = lock(&ctx.heal);
    heal.streak += 1;
    if heal.streak < HEAL_STREAK {
        return false;
    }
    if let Some(last) = heal.last {
        if last.elapsed() < HEAL_COOLDOWN {
            return false;
        }
    }
    heal.streak = 0;
    heal.last = Some(Instant::now());
    true
}

/// 排队领一个起跑时刻：相邻两次挂载至少隔 [`MOUNT_PACE`]。
///
/// 等在这里的是挂载线程自己，主循环不受影响；代价是这一枚挂载晚一两秒开始，
/// 换来的是不会在开机那一刻把所有挂载同时砸给系统。
fn pace_mount(ctx: &Ctx<impl Platform>) {
    let now = Instant::now();
    let mut slot = lock(&ctx.mount_slot);
    let start = match *slot {
        Some(at) if at > now => at,
        _ => now,
    };
    *slot = Some(start + MOUNT_PACE);
    drop(slot);
    if start > now {
        std::thread::sleep(start - now);
    }
}

fn spawn_mount<P: Platform + 'static>(ctx: &Arc<Ctx<P>>, tx: &Sender<Msg>, id: TargetId) {
    let ctx = Arc::clone(ctx);
    let tx = tx.clone();
    thread::spawn(move || {
        pace_mount(&ctx);
        let goal = lock(&ctx.sched).goal(id).clone();
        /* 先看表：同一个共享是不是已经被别的程序挂在别处了。
           是的话连挂载命令都不发——系统只会回「已存在」，而挂上去的那份数据其实是好的，
           该做的是把路径报上去，让人决定谁管它。这条检查在挂载之前，所以不会多建会话。 */
        let foreign = ctx
            .platform
            .list_mounts()
            .and_then(|mounts| platform::elsewhere(&mounts, &goal.host, &goal.share, &goal.mountpoint));
        if let Some(path) = foreign {
            let _ = tx.send(Msg::Mount(id, MountOutcome::Elsewhere(path.display().to_string())));
            return;
        }
        let outcome = ctx.platform.mount(&goal.target(), platform::timeout::MOUNT);
        let _ = tx.send(Msg::Mount(id, outcome));
    });
}

fn spawn_teardown<P: Platform + 'static>(ctx: &Arc<Ctx<P>>, tx: &Sender<Msg>, id: TargetId) {
    let ctx = Arc::clone(ctx);
    let tx = tx.clone();
    thread::spawn(move || {
        let mountpoint = lock(&ctx.sched).goal(id).mountpoint.clone();
        let outcome = ctx.platform.unmount(&mountpoint, platform::timeout::UNMOUNT);
        let _ = tx.send(Msg::Teardown(id, outcome));
    });
}

fn host_of<P: Platform>(ctx: &Arc<Ctx<P>>, id: TargetId) -> String {
    lock(&ctx.sched).goal(id).host.clone()
}

fn goal_of<P: Platform>(ctx: &Arc<Ctx<P>>, id: TargetId) -> Goal {
    lock(&ctx.sched).goal(id).clone()
}

/// 锁糖。毒化只可能来自某个线程 panic，那已经说明有更严重的问题；
/// 但在这里 panic 会让整个巡检停摆，所以恢复继续用。
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 挂载表最多这么久读一次。比最短的巡检间隔短一个数量级，够用。
const TABLE_MIN_INTERVAL: Duration = Duration::from_secs(1);

/// 探针额度：全局上限，同一台主机同时只放一个。
///
/// 每主机一个不是保守，是实测：同一台主机上两个并发会话会让两边都变慢，
/// 而它们拿到的结论必然相同。
#[derive(Default)]
struct Budget {
    running: usize,
    hosts: HashSet<String>,
}

impl Budget {
    fn allow(&self, host: &str) -> bool {
        self.running < PROBE_CONCURRENCY_GLOBAL && !self.hosts.contains(host)
    }

    fn take(&mut self, host: &str) {
        self.running += 1;
        self.hosts.insert(host.to_string());
    }

    fn release(&mut self, host: &str) {
        self.running = self.running.saturating_sub(1);
        self.hosts.remove(host);
    }
}

fn tick_since(start: Instant) -> Tick {
    Tick::from_millis(start.elapsed().as_millis() as u64)
}
