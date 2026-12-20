//! 目标可达性表：TCP connect 硬超时 3 秒，表项 TTL 30 秒全任务共用；
//! 连续 3 次失败告警一次，成功后计数清零。

use std::collections::BTreeMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
pub const HOST_TTL_MS: u64 = 30_000;
pub const WARN_AFTER_FAILURES: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachOutcome {
    pub reachable: bool,
    /// 这一轮是否真的做了探测（没有复用表项）。
    pub probed: bool,
    /// 连续失败达到阈值的那一刻为真，只报一次。
    pub warn_unreachable: bool,
}

#[derive(Debug, Clone)]
struct Entry {
    checked_at_ms: u64,
    reachable: bool,
    consecutive_failures: u32,
    warned: bool,
}

#[derive(Debug, Default)]
pub struct HostReachability {
    entries: BTreeMap<(String, u16), Entry>,
}

impl HostReachability {
    pub fn new() -> Self {
        HostReachability::default()
    }

    /// 查询或探测一台主机的可达性。`now_ms` 是调用方时钟，便于单测拨表。
    pub fn check(
        &mut self,
        host: &str,
        port: u16,
        now_ms: u64,
        probe: &mut dyn FnMut(&str, u16) -> bool,
    ) -> ReachOutcome {
        let key = (host.trim().to_ascii_lowercase(), port);
        if let Some(entry) = self.entries.get(&key) {
            if now_ms.saturating_sub(entry.checked_at_ms) < HOST_TTL_MS {
                return ReachOutcome {
                    reachable: entry.reachable,
                    probed: false,
                    warn_unreachable: false,
                };
            }
        }

        let reachable = probe(host, port);
        let entry = self.entries.entry(key).or_insert(Entry {
            checked_at_ms: 0,
            reachable: false,
            consecutive_failures: 0,
            warned: false,
        });
        entry.checked_at_ms = now_ms;
        entry.reachable = reachable;
        if reachable {
            entry.consecutive_failures = 0;
            entry.warned = false;
            return ReachOutcome {
                reachable: true,
                probed: true,
                warn_unreachable: false,
            };
        }
        entry.consecutive_failures += 1;
        let warn = entry.consecutive_failures >= WARN_AFTER_FAILURES && !entry.warned;
        if warn {
            entry.warned = true;
        }
        ReachOutcome {
            reachable: false,
            probed: true,
            warn_unreachable: warn,
        }
    }
}

/// 真实的 TCP 连接探测，3 秒硬超时。
///
/// DNS 解析与连接都放在独立线程里，主调方只等 `timeout`；解析卡住时也不阻塞调用方。
pub fn probe_tcp(host: &str, port: u16, timeout: Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let target = host.to_string();
    std::thread::spawn(move || {
        let reachable = (target.as_str(), port)
            .to_socket_addrs()
            .map(|addresses| {
                addresses
                    .into_iter()
                    .any(|address| TcpStream::connect_timeout(&address, timeout).is_ok())
            })
            .unwrap_or(false);
        let _ = tx.send(reachable);
    });
    rx.recv_timeout(timeout).unwrap_or(false)
}
