//! `Platform` 契约：核心层认识平台的唯一入口。
//!
//! 只有六件事：探活、挂载、卸载、读挂载表、收平台事件、监听源目录变更。
//! 实现只在 `mooring-platform-*`，核心层不出现任何平台 API，也不 import 平台绑定 crate。
//!
//! 为什么全部是阻塞签名而不是 `async`：卸载可能被拖住两分钟以上，而巡检不能跟着停。
//! 把它们各自放在专用线程里、用硬超时兜住，比在同一个 reactor 上抢时间更容易做对；
//! 写成 `async` 会强迫整个执行模型跟着换。
//!
//! 超时由调用方传入，默认值见 [`timeout`]。平台层不得自己决定等多久——
//! 两端的差异只能体现在「怎么问」，不能体现在「问多久」。

use std::path::{Path, PathBuf};
use std::time::Duration;

/// 一次操作的目标：一个共享，以及它该挂在哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target<'a> {
    /// 主机名或地址。
    pub host: &'a str,
    /// 共享名。判「共享还在不在」必须用它，只看主机判不出来。
    pub share: &'a str,
    /// 账户名，不含密码。密码不进配置文件，也不进这个结构。
    pub username: &'a str,
    /// 挂载点路径。
    pub mountpoint: &'a Path,
}

/// 探活结果。分类直接对应状态机事件，上层不再做二次解释。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// 会话建立，且共享在服务器给出的清单里。
    Ok,
    /// 服务器明确拒绝认证。
    AuthRejected,
    /// 会话建立，但清单里没有该共享。
    ShareMissing,
    /// 连接被拒或立即失败。主机不在，不是服务的问题。
    HostDown,
    /// 到超时仍未返回，探针进程已回收。
    Hung,
}

/// 挂载结果。
///
/// 不再 `Copy`：失败原因是一段动态文本，复制语义在这里没有意义，调用方按需 clone。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MountOutcome {
    /// 挂载命令报成功。注意：这本身不可信，上层还要再验一次。
    Ok,
    /// 挂载时认证被拒。
    AuthRejected,
    /// 应用配了账号，却取不到这台服务器的密码。
    ///
    /// 这一格必须单独存在：取不到密码时若不传凭据，Windows 会拿当前登录的本机身份去连。
    /// 那既不是用户配的账号，也会和这台服务器上已达成的会话冲突，失败信息还会指向密码——
    /// 而用户填的密码可能完全正确。
    NoCredential,
    /// 这台服务器上已经有一条用别的凭据建立的连接。
    ///
    /// 一个登录会话里一台服务器只允许一套凭据，第二套会被客户端直接挡回，与密码对不对无关。
    /// 单独列出来是为了让用户看到「先断开那条」，而不是去改一个本来正确的密码。
    CredentialConflict,
    /// 挂载点被占用，或卷名冲突。
    Busy,
    /// 挂载点目录非空。上层据此停下等处理，平台层不得自行清理目录。
    MountpointDirty,
    /// 到时限还没回来。
    ///
    /// 与 [`Other`](Self::Other) 走同一条迁移，单独列出来只为可诊断：挂载没有取消接口，
    /// 到点我们先返回，那条线程还在原地跑，连接最后成没成得靠上层重新读表。日志里
    /// 「服务器不回」和「其余失败」混在一起，就没法回答「这次为什么没挂上」。
    Timeout,
    /// 同一台服务器上的这个共享，已经由别的程序挂在另一个路径上。
    ///
    /// 单独列出来，是因为它既不是「连不上」也不是「密码错」：数据是好的、能读，
    /// 只是不在我们给的那个挂载点。再挂一次系统只会回「已存在」，退避重试再多次
    /// 也不会有第二种结果——该做的是一眼看出它在哪儿，然后交给人决定谁管。
    Elsewhere(String),
    /// 其余失败，带上平台给出的原因。
    ///
    /// 必须是字符串而不是 `()`：这一格吞掉的正是「53 找不到网络路径」「1219 凭据冲突」
    /// 这类用户唯一能拿来排查的信息。分类不细没关系，把原文丢掉就等于让界面只能说
    /// 「失败了」，而用户问的是「为什么」。
    Other(String),
}

/// 卸载结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnmountOutcome {
    /// 命令成功，挂载已不在。
    Ok,
    /// 命令报了错，但挂载确实已经不在了。
    ///
    /// 这个分支必须单独存在：死挂载放到十分钟后再卸，命令会报
    /// `not currently mounted` 并返回非零，而挂载确实已经没了。
    /// 目标是「挂载不在」，不是「命令返回 0」。
    AlreadyGone,
    /// 到超时仍未返回。不是失败，也不能当成成功。
    Timeout,
    /// 其余失败。只记日志与告警，不重试删除。
    Failed,
}

impl UnmountOutcome {
    /// 是否已经达到「挂载不在」这个目标。
    pub fn is_success(self) -> bool {
        matches!(self, UnmountOutcome::Ok | UnmountOutcome::AlreadyGone)
    }
}

/// 挂载点的容量，单位字节。
///
/// 读不到就不带，**不给 0**：0 会被界面画成一个空圆环，看起来像「盘是空的」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    /// 总量。
    pub total: u64,
    /// 当前账户可用的余量。取 `bavail` 那一类，不取 `bfree`：后者含着 root 预留，
    /// 报给用户会比实际能用到的多。
    pub free: u64,
}

/// 挂载表里的一行。只描述看到的事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    /// 挂载点。
    pub mountpoint: PathBuf,
    /// 远端地址，原样保留服务器与共享的写法。
    pub source: String,
    /// 文件系统类型（`smbfs` / `nfs` / `apfs` …）。
    pub fs_type: String,
    /// 容量。平台这端没读到就是 `None`，读不到不等于 0。
    pub capacity: Option<Capacity>,
}

/// 从挂载表条目的 `source` 里认出「哪台服务器上的哪个共享」。
///
/// 两端的写法不一样：macOS 是 `//user@host:445/百分号编码名`，Windows 是 `\\host\share`。
/// 认出来才能回答「这个共享是不是已经被挂在别处了」——名字带空格、带中文时，
/// 逐字比字符串是比不上的。
pub fn remote_of(entry: &MountEntry) -> Option<(String, String)> {
    let source = entry.source.as_str();
    if let Some(rest) = source.strip_prefix("//") {
        // //user@host:445/share
        let rest = rest.split('@').last()?;
        let (host_port, share) = rest.split_once('/')?;
        let host = host_port.split(':').next()?.to_string();
        let share = percent_decode(share);
        if host.is_empty() || share.is_empty() {
            return None;
        }
        return Some((host.to_lowercase(), share.to_lowercase()));
    }
    if let Some(rest) = source.strip_prefix(r"\\") {
        // \host\share
        let (host, share) = rest.split_once('\\')?;
        if host.is_empty() || share.is_empty() {
            return None;
        }
        return Some((host.to_lowercase(), share.to_lowercase()));
    }
    None
}

/// 表里有没有「同一个 host+share、但不在我们那个挂载点」的条目。
///
/// 只认同一个共享：同一台服务器上的别的共享挂着不算冲突，它们各有各的挂载点。
pub fn elsewhere(mounts: &[MountEntry], host: &str, share: &str, own: &std::path::Path) -> Option<std::path::PathBuf> {
    let want = (host.to_lowercase(), share.to_lowercase());
    mounts
        .iter()
        .find(|entry| remote_of(entry).as_ref() == Some(&want) && entry.mountpoint != own)
        .map(|entry| entry.mountpoint.clone())
}

/// 只解 `%XX` 这一种：挂载表里的共享名由 NetFS 按 URL 规则编码，其余字符原样。
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(value) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 表里有没有这个挂载点。
///
/// 按分量比，但**只把查询路径的父目录解成真实路径**，最后一段按原样接回去。
///
/// 为什么不整条解：解整条要 `stat` 挂载点本身，而那正是死挂载上会卡在不可中断睡眠里的
/// 调用——一个巡检用的比较函数绝不能碰它。
///
/// 为什么必须解父目录：内核报的是真实路径，配置里写的常是软链那一条（`/var` 与
/// `/private/var` 这类）。按字符串比会判成「没挂载」，接着去挂一次，而它好好挂着。
pub fn mount_present(entries: &[MountEntry], mountpoint: &Path) -> bool {
    entry_at(entries, mountpoint).is_some()
}

/// 这个挂载点上是不是**目标那个共享**。
///
/// 只比挂载点会把「W: 上挂着旧的 Test」当成「personal_folder 已挂上」：改了共享名之后，
/// 界面报已系泊、引擎不去重挂，资源管理器里却还是另一个共享——挂载看起来对，内容不是那份。
/// 远端读不出来时按「在」算：宁可维持现状，也不要因为解不出来把挂着的判成没挂，触发一轮重挂。
pub fn mount_present_for(
    entries: &[MountEntry],
    host: &str,
    share: &str,
    mountpoint: &Path,
) -> bool {
    let Some(entry) = entry_at(entries, mountpoint) else {
        return false;
    };
    match remote_of(entry) {
        Some(remote) => remote == (host.to_lowercase(), share.to_lowercase()),
        None => true,
    }
}

/// 挂载点当下的容量。表里没有这条、或这端没读到，都返回 `None`。
///
/// 与 `mount_present` 共用一条匹配规则：两处各写一份，迟早会在软链那条路径上分叉。
pub fn capacity_at(entries: &[MountEntry], mountpoint: &Path) -> Option<Capacity> {
    entry_at(entries, mountpoint).and_then(|entry| entry.capacity)
}

fn entry_at<'a>(entries: &'a [MountEntry], mountpoint: &Path) -> Option<&'a MountEntry> {
    let want = normalize(mountpoint);
    let want: Vec<_> = want.components().collect();
    entries
        .iter()
        .find(|entry| entry.mountpoint.components().eq(want.iter().copied()))
}

fn normalize(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => match parent.canonicalize() {
            Ok(parent) => parent.join(name),
            // 解不开就按原样比：宁可判「没挂」也不要凭空造一条路径出来。
            Err(_) => path.to_path_buf(),
        },
        // 根目录，或以 `..` 结尾这类没有最后一段的路径。
        _ => path.to_path_buf(),
    }
}

/// 平台事件。三类来源对应三种会改变判定的外部动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// 网络接口变化：插拔网线、切换 Wi-Fi、VPN 起落。
    NetworkChanged,
    /// 系统从睡眠唤醒。
    ///
    /// 这条只能当提示，不能当证据：唤醒瞬间网卡与地址往往还没就绪，
    /// 立刻去探会得到一排假失败。
    Resumed,
    /// 挂载表条目消失，且不是本方动作。
    VolumeVanished(PathBuf),
}

/// 事件源的一次轮询结果。
///
/// 三态而不是 `Option`：得把「这一段时间没有事件」和「这个平台根本没有事件源」分开。
/// 混成一个 `None`，前者会退化成永久阻塞，后者会退化成静默关掉事件驱动。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventPoll {
    /// 收到了一个事件。
    Event(WatchEvent),
    /// 等了 `wait` 没有事件，继续等。
    Idle,
    /// 没有事件源，或已关闭。上层必须退化为纯轮询，并在界面上标出来。
    Closed,
}

/// 平台事件源。
///
/// 实现可以是回调、通道或子进程输出，但对外只能是这一种形状：调用方给等待上限，
/// 拿回三态结果。这样一个线程就能同时服务事件与轮询兜底，不必依赖事件一定到达。
pub trait EventSource: Send {
    /// 最多等 `wait`。
    fn poll(&self, wait: Duration) -> EventPoll;
}

/// 目录事件源的一次轮询结果。
///
/// 与 [`EventPoll`] 分开：网络监听拿不到事件源可以退化为轮询，目录监听不行——
/// 建不起来就是「实时不可用」，必须显式上报，不能伪装成「暂时没事」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirPoll {
    /// 等了 `wait` 没有事件，继续等。
    Idle,
    /// 某目录变更，事件只标脏目录；合并与防抖由上层做。
    Dirty(PathBuf),
    /// 缓冲区溢出或事件丢失，上层标整任务脏，不做增量。
    Overflow,
    /// 监听端关闭或监听目录消失，上层标「实时不可用」并告警停用。
    Closed,
}

/// 目录事件源：一任务一条，只报变更，不合并、不计时。
pub trait DirEventSource: Send {
    /// 最多等 `wait`。
    fn poll(&self, wait: Duration) -> DirPoll;
}

/// 目录监听建立失败。
///
/// 用独立的错误类型而不是返回一个永远 `Closed` 的源：建不起来却假装能监听，
/// 会让「实时」任务静默变成不触发。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchError(pub String);

impl std::fmt::Display for WatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WatchError {}

/// 平台能力。实现方只允许出现在 `mooring-platform-mac` 与 `mooring-platform-win`。
pub trait Platform: Send + Sync {
    /// 新建一次短会话，只读共享清单，不做任何文件操作。
    ///
    /// 不要用「读一下挂载点」替代：SMB 连接半死时，文件操作会从缓存里返回成功，
    /// 连容量数字都和断开前一模一样，照着它判会把死挂载判成健康。
    ///
    /// 返回 `Hung` 意味着到现在还没答，进程必须已经被回收——留着它，下次巡检还会撞上同一个卡住的调用。
    fn probe(&self, target: &Target<'_>, timeout: Duration) -> ProbeOutcome;

    /// 挂载。调用前必须确认挂载点目录为空，非空就返回 [`MountOutcome::MountpointDirty`]。
    fn mount(&self, target: &Target<'_>, timeout: Duration) -> MountOutcome;

    /// 卸载。只在恢复阶段调用：探针已确认服务器可达、而挂载表里仍留着这条路径。
    ///
    /// 断开期间不要调：服务器不可达时它会等会话收干净，实测两百秒仍未返回，
    /// 换来的只是一个卡住的线程；而挂载通常自己就消失了。
    fn unmount(&self, mountpoint: &Path, timeout: Duration) -> UnmountOutcome;

    /// 读挂载表。只回答「在不在」，不回答「通不通」。
    ///
    /// 返回 `None` 表示表没读出来。读不到时不能返回空列表——「读不到」和「没挂载」
    /// 在调用方看来必须可区分，否则一次读取失败会被当成「全部掉了」而触发一轮重挂。
    ///
    /// 实现必须是纯状态读取：不得产生网络 I/O，也不得让调用方等在无响应的挂载上。
    fn list_mounts(&self) -> Option<Vec<MountEntry>>;

    /// 挂载一直超时、而探针是通的时，判断是不是平台自己这边的挂载代理僵住了，
    /// 顺手把它松开。返回一句人话（说明做了什么），`None` 表示不归平台管或已经放弃。
    ///
    /// 为什么放在平台层：卡住的是系统组件（有的机器上负责网络挂载的那个代理会僵死），
    /// 核心层不该知道它叫什么、怎么重启。
    fn revive_mount_agent(&self) -> Option<String> {
        None
    }

    /// 事件源。拿不到事件的平台返回一个永远 `Closed` 的源，不要返回 `None`，
    /// 也不要假装能收到事件——降级成纯轮询是允许的，假装有能力不行。
    fn watch(&self) -> Box<dyn EventSource>;

    /// 监听一个源目录的变更。建立失败返回 `Err`，不许降级成轮询或返回永远关闭的源。
    ///
    /// 默认回答「这端不支持」：没实现的平台必须显式报错，上层据此把任务标成
    /// 「实时不可用」并告警停用，而不是让它悄悄永远不触发。
    fn watch_directory(&self, path: &Path) -> Result<Box<dyn DirEventSource>, WatchError> {
        let _ = path;
        Err(WatchError("这个平台没有目录事件源".to_string()))
    }
}

/// 默认超时与并发上限。
///
/// 数值来自两端实测：健康探针最慢 369 ms，自然超时 60 秒；卸载在服务器可达时 13 ms、
/// 不可达时两百秒不返回。调用方可以覆盖，但不该随手调大——这些数防的是「一轮巡检
/// 叠在上一轮身上」。
pub mod timeout {
    use std::time::Duration;

    /// 探活。健康最慢样本的八倍，自然超时的二十分之一。
    pub const PROBE: Duration = Duration::from_secs(3);
    /// 挂载。
    pub const MOUNT: Duration = Duration::from_secs(30);
    /// 卸载。
    pub const UNMOUNT: Duration = Duration::from_secs(15);
}

/// 探针并发上限：全局与每主机。
///
/// 每主机只允许一个，是因为断连期间进程会卡在不可中断睡眠里，
/// 按固定间隔继续 fork 只会累积，最后耗尽进程资源。
pub const PROBE_CONCURRENCY_GLOBAL: usize = 4;
/// 同一主机同时只允许一个探针在途。
pub const PROBE_CONCURRENCY_PER_HOST: usize = 1;
