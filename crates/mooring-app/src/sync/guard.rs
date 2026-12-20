//! `--sync-engine-guard`：守护子进程，托管 rclone 引擎。
//!
//! 与 `--smb-*-helper` 同型，在单实例锁之前分流。Mooring 用 stdin 管道连它：
//! 第一行是 JSON 启动清单，之后的行是控制命令。管道 EOF（父进程退出/被杀）时
//! 结束引擎（有 RC 密码时先 `core/quit`，2 秒超时再杀）、删 htpasswd 与 engine.json。

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::htpasswd::remove_htpasswd;
use super::launch::parse_rc_port;
use super::rc::RcClient;
use super::record::{
    now_ms, reclaim_stale_engine, remove_engine_record, terminate_pid, write_engine_record,
    EngineRecord, SystemProbe,
};

/// 从启动日志等 RC 端口的上限；超时即杀进程并重试。
pub const DEFAULT_PORT_TIMEOUT: Duration = Duration::from_secs(5);
/// 引擎的原始 JSON 日志；每次守护启动清空，供执行层读取失败与认证事件。
pub const ENGINE_LOG_FILE: &str = "engine-log.jsonl";
const QUIT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardSpec {
    pub rclone: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub state_dir: String,
    pub htpasswd: String,
    /// RC 的临时密码（明文只在内存/管道里），用于停止时发 `core/quit`。
    #[serde(default)]
    pub rc_password: Option<String>,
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

enum Control {
    Stop,
    Eof,
}

fn force_terminate(child: &mut Child) -> bool {
    match child.try_wait() {
        Ok(Some(_)) => false,
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            true
        }
    }
}

/// 只清自己的文件：engine.json 若已被另一个仍在运行的守护接管（dev 重启时旧守护
/// 晚于新守护退出），它写下的记录与新 htpasswd 属于新引擎，旧守护不能顺手删掉。
fn cleanup_files(spec: &GuardSpec, state_dir: &Path) {
    let owned = match super::record::read_engine_record(state_dir) {
        Some(record) => record.guard_pid == std::process::id(),
        None => true,
    };
    if !owned {
        return;
    }
    remove_htpasswd(Path::new(&spec.htpasswd));
    remove_engine_record(state_dir);
}

fn stop_child(spec: &GuardSpec, port: u16, child: &mut Child) -> bool {
    if let Some(password) = &spec.rc_password {
        let client = RcClient::with_timeout(port, password.clone(), QUIT_TIMEOUT);
        let _ = client.quit();
        let deadline = Instant::now() + QUIT_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return false,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => break,
            }
        }
    }
    force_terminate(child)
}

/// 守护主体：回收到期旧记录 → 起引擎 → 等端口（超时杀）→ 写 engine.json
/// → 读 stdin 至 stop/EOF 或引擎自己退出 → 回收并清理。
pub fn run_guard<R: BufRead + Send + 'static>(
    spec: GuardSpec,
    stdin: R,
    options: &GuardOptions,
) -> Result<GuardOutcome, String> {
    let state_dir = PathBuf::from(&spec.state_dir);
    let _ = std::fs::create_dir_all(&state_dir);
    let started_at = now_ms();
    let _ = reclaim_stale_engine(&state_dir, &SystemProbe, &|pid| terminate_pid(pid));
    let log_path = state_dir.join(ENGINE_LOG_FILE);
    let _ = std::fs::write(&log_path, b"");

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
        force_terminate(&mut child);
        cleanup_files(&spec, &state_dir);
        return Err("拿不到 rclone 的标准错误".to_string());
    };
    let (tx, rx) = mpsc::channel::<u16>();
    let log_path_thread = log_path.clone();
    let log_thread = std::thread::spawn(move || {
        let mut sink = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path_thread)
            .ok();
        let reader = std::io::BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(file) = sink.as_mut() {
                let _ = writeln!(file, "{line}");
            }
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
                force_terminate(&mut child);
                cleanup_files(&spec, &state_dir);
                let _ = log_thread.join();
                return Err(format!(
                    "rclone 启动后 {} 毫秒内没有报告 RC 端口",
                    options.port_timeout.as_millis()
                ));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                force_terminate(&mut child);
                cleanup_files(&spec, &state_dir);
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
        started_at,
        executable: spec.rclone.clone(),
        guard_executable: guard_exe,
    };
    if let Err(err) = write_engine_record(&state_dir, &record) {
        force_terminate(&mut child);
        cleanup_files(&spec, &state_dir);
        let _ = log_thread.join();
        return Err(err);
    }

    let (ctrl_tx, ctrl_rx) = mpsc::channel::<Control>();
    std::thread::spawn(move || {
        for line in stdin.lines().map_while(Result::ok) {
            if line.trim() == "stop" {
                let _ = ctrl_tx.send(Control::Stop);
                return;
            }
        }
        let _ = ctrl_tx.send(Control::Eof);
    });

    let mut child_exited = false;
    loop {
        match ctrl_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Control::Stop) | Ok(Control::Eof) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Ok(Some(_)) = child.try_wait() {
            child_exited = true;
            break;
        }
    }

    let killed_engine = if child_exited {
        false
    } else {
        stop_child(&spec, port, &mut child)
    };
    cleanup_files(&spec, &state_dir);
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
    let mut reader = std::io::BufReader::new(stdin);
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
