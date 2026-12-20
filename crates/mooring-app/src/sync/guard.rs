//! `--sync-engine-guard`：守护子进程，托管 rclone 引擎。
//!
//! 与 `--smb-*-helper` 同型，在单实例锁之前分流。Mooring 用 stdin 管道连它：
//! 第一行是 JSON 启动清单，之后的行是控制命令。管道 EOF（父进程退出/被杀）时
//! 结束引擎、删 htpasswd 与 engine.json。

use std::collections::BTreeMap;
use std::io::BufRead;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::htpasswd::remove_htpasswd;
use super::launch::parse_rc_port;
use super::record::{
    now_ms, remove_engine_record, write_engine_record, EngineRecord,
};

/// 从启动日志等 RC 端口的上限；超时即杀进程并重试。
pub const DEFAULT_PORT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GuardSpec {
    pub rclone: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub state_dir: String,
    pub htpasswd: String,
}

#[derive(Debug, Clone, Copy)]
pub struct GuardOptions {
    pub port_timeout: Duration,
}

impl Default for GuardOptions {
    fn default() -> Self {
        GuardOptions {
            port_timeout: DEFAULT_PORT_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardOutcome {
    pub port: u16,
    pub cleaned: bool,
    pub killed_engine: bool,
}

fn terminate(child: &mut Child) -> bool {
    match child.try_wait() {
        Ok(Some(_)) => false,
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            true
        }
    }
}

fn cleanup(spec: &GuardSpec, child: &mut Child) -> bool {
    let killed = terminate(child);
    remove_htpasswd(std::path::Path::new(&spec.htpasswd));
    remove_engine_record(std::path::Path::new(&spec.state_dir));
    killed
}

/// 守护主体：起引擎 → 等端口（超时杀）→ 写 engine.json → 读 stdin 至 stop/EOF → 回收。
pub fn run_guard<R: BufRead>(
    spec: GuardSpec,
    stdin: R,
    options: &GuardOptions,
) -> Result<GuardOutcome, String> {
    let state_dir = std::path::Path::new(&spec.state_dir);
    let mut command = Command::new(&spec.rclone);
    command
        .args(&spec.args)
        .envs(&spec.env)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    mooring_platform_win::process::quiet(&mut command);

    let mut child = command
        .spawn()
        .map_err(|err| format!("起不了 rclone 引擎：{err}"))?;

    let Some(stderr) = child.stderr.take() else {
        cleanup(&spec, &mut child);
        return Err("拿不到 rclone 的标准错误".to_string());
    };
    let (tx, rx) = mpsc::channel::<u16>();
    let log_thread = std::thread::spawn(move || {
        let reader = std::io::BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(port) = parse_rc_port(&line) {
                let _ = tx.send(port);
            }
        }
    });

    let deadline = Instant::now() + options.port_timeout;
    let port = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok(port) => break port,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                cleanup(&spec, &mut child);
                let _ = log_thread.join();
                return Err(format!(
                    "rclone 启动后 {} 毫秒内没有报告 RC 端口",
                    options.port_timeout.as_millis()
                ));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                cleanup(&spec, &mut child);
                let _ = log_thread.join();
                return Err("rclone 在报告 RC 端口前退出".to_string());
            }
        }
    };

    let guard_exe = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let record = EngineRecord {
        guard_pid: std::process::id(),
        engine_pid: child.id(),
        port,
        started_at: now_ms(),
        executable: spec.rclone.clone(),
        guard_executable: guard_exe,
    };
    write_engine_record(state_dir, &record)?;

    for line in stdin.lines().map_while(Result::ok) {
        if line.trim() == "stop" {
            break;
        }
    }

    let killed_engine = cleanup(&spec, &mut child);
    let _ = log_thread.join();
    Ok(GuardOutcome {
        port,
        cleaned: true,
        killed_engine,
    })
}

/// 从标准输入第一行读启动清单并运行守护。
pub fn run_from_stdin() -> i32 {
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut line = String::new();
    if let Err(err) = reader.read_line(&mut line) {
        eprintln!("同步引擎守护读不到启动清单：{err}");
        return 1;
    }
    let spec: GuardSpec = match serde_json::from_str(line.trim()) {
        Ok(spec) => spec,
        Err(err) => {
            eprintln!("同步引擎守护的启动清单不合法：{err}");
            return 1;
        }
    };
    match run_guard(spec, reader, &GuardOptions::default()) {
        Ok(_) => 0,
        Err(err) => {
            eprintln!("同步引擎守护退出：{err}");
            1
        }
    }
}
