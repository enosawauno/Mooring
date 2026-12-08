//! 事件源。
//!
//! 契约要求三种结果分开：`Event` / `Idle` / `Closed`。`Closed` 的含义是「这个平台没有
//! 事件源，调用方必须退化为纯轮询」，而不是「暂时没有事件」——混成一个，前者会让调用方
//! 永远等下去，后者会静默关掉事件驱动而没人发现。
//!
//! 这里没有用系统事件，而是**定期取一次接口快照做差分**。原因是可验证性：
//! `route -n monitor` 能启动，但它在本机安静等着的时候也什么都不输出，
//! 「网络真变化时会不会报」没法在不改动本机网络的前提下验。一个声称有事件源、实际从不报
//! 的实现，比明说没有事件源更坏。
//!
//! 快照只取三样：接口名、IPv4 地址、接口状态。故意不取 `ether`、`media` 与流量计数——
//! 前两个会随链路协商闪动，第三个每次都变；取进来就是每次都报「网络变了」，
//! 每报一次多一轮探针，把降级省下的成本全吃掉。
//!
//! **报不出的两类**：系统唤醒、卷被外部卸载。前者没有不打扰用户的取法；后者由调度器比对
//! 挂载表更直接。这两类继续靠巡检兜住——事件只是提示，漏了最多损失一个周期。

use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mooring_core::{EventPoll, EventSource, WatchEvent};

/// 绝对路径：PATH 里出现同名程序就会换掉判据。
const IFCONFIG: &str = "/sbin/ifconfig";

/// 两次快照之间的最小间隔。
///
/// 这是「反应多快」与「多久跑一次命令」的折中：间隔越小，网络变化被发现得越早，
/// 但一次 `poll` 里要多跑几次外部命令。取 5 秒——比 15 秒的巡检周期短一截，
/// 又不会让一次 30 秒的等待变成几十次进程启动。
const SLICE: Duration = Duration::from_secs(5);

/// 没有事件源时用的空实现。
pub struct NoEvents;

impl EventSource for NoEvents {
    fn poll(&self, _wait: Duration) -> EventPoll {
        EventPoll::Closed
    }
}

struct Inner {
    last: Option<Vec<String>>,
    /// 取不到快照之后就固定报 `Closed`，不再反复尝试一条走不通的路。
    dead: bool,
}

/// 靠接口快照差分产生「网络变了」提示的事件源。
pub struct InterfaceWatcher {
    command: PathBuf,
    inner: Mutex<Inner>,
}

impl InterfaceWatcher {
    pub fn new() -> Self {
        Self::with_command(IFCONFIG)
    }

    /// 换一个命令取快照。用来验「取不到快照时是否如实报 `Closed`」。
    pub fn with_command(command: impl Into<PathBuf>) -> Self {
        Self {
            command: command.into(),
            inner: Mutex::new(Inner {
                last: None,
                dead: false,
            }),
        }
    }

    /// 指定一份「上一次看到的快照」。
    ///
    /// 用来验变化发生时是否真会报事件——否则就得改动本机网络才能测到。
    pub fn starting_from(self, signature: Vec<String>) -> Self {
        if let Ok(mut inner) = self.inner.lock() {
            inner.last = Some(signature);
        }
        self
    }

    fn snapshot(&self) -> Option<Vec<String>> {
        let output = Command::new(&self.command).arg("-a").output().ok()?;
        if !output.status.success() {
            return None;
        }
        Some(signature(&String::from_utf8_lossy(&output.stdout)))
    }
}

impl Default for InterfaceWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl EventSource for InterfaceWatcher {
    fn poll(&self, wait: Duration) -> EventPoll {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if inner.dead {
            return EventPoll::Closed;
        }

        let deadline = Instant::now() + wait;
        loop {
            let current = match self.snapshot() {
                Some(current) => current,
                None => {
                    // 取不到快照就说明这条路走不通，如实报关闭，让调用方退化为纯轮询。
                    // 一直报 Idle 会让上层以为「事件源还在，只是暂时没事发生」。
                    inner.dead = true;
                    return EventPoll::Closed;
                }
            };

            match &inner.last {
                Some(last) if *last != current => {
                    inner.last = Some(current);
                    return EventPoll::Event(WatchEvent::NetworkChanged);
                }
                Some(_) => {}
                None => inner.last = Some(current),
            }

            let now = Instant::now();
            if now >= deadline {
                return EventPoll::Idle;
            }
            std::thread::sleep(SLICE.min(deadline - now));
        }
    }
}

/// 从 `ifconfig -a` 的输出里取出不会被突变干扰的部分。
///
/// 只留接口名、IPv4 地址、接口状态三样。`media` 与 `ether` 每次链路协商都可能变，
/// 流量计数则一直在变——把它们算进快照，等于每次都说「网络变了」。
pub fn signature(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = text
        .lines()
        .filter_map(|line| {
            if line.starts_with(char::is_whitespace) {
                let trimmed = line.trim();
                if trimmed.starts_with("inet ") || trimmed.starts_with("status:") {
                    return Some(trimmed.to_string());
                }
                return None;
            }
            // 接口名行形如 `en0: flags=8863<UP,...> mtu 1500`。
            let name = line.split(':').next().unwrap_or("").trim();
            if name.is_empty() {
                return None;
            }
            Some(format!("if:{name}"))
        })
        .collect();
    // 排序去掉「输出顺序变了」这种与实际状态无关的差异。
    parts.sort();
    parts
}
