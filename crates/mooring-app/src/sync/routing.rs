//! 按协议选择 WebDAV 端口：默认 5006 不可达时回退到协议约定的回退端口。
//!
//! 只对默认端口做探测与回退；用户手填的自定义端口保持原样，避免把未知端口改写。

use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use mooring_cli::SyncBackend;

pub const PROBE_TIMEOUT: Duration = Duration::from_millis(600);

/// 纯决策：默认端口可达就用默认端口，否则若回退端口可达则回退，都不可达保留原端口。
pub fn choose_port(backend: SyncBackend, port: u16, reachable: &dyn Fn(u16) -> bool) -> u16 {
    let Some(fallback) = backend.fallback_port() else {
        return port;
    };
    if port != backend.default_port() {
        return port;
    }
    if reachable(port) {
        return port;
    }
    if reachable(fallback) {
        return fallback;
    }
    port
}

pub fn effective_port(backend: SyncBackend, host: &str, port: u16) -> u16 {
    choose_port(backend, port, &|candidate| tcp_reachable(host, candidate))
}

fn tcp_reachable(host: &str, port: u16) -> bool {
    let host = host.trim();
    if host.is_empty() {
        return false;
    }
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, PROBE_TIMEOUT).is_ok() {
            return true;
        }
    }
    false
}
