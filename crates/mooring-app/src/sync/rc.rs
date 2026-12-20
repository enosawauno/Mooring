//! rclone RC API 客户端：std 手写 loopback HTTP/1.1 + Basic auth。
//!
//! 只连 127.0.0.1；请求带 `Connection: close`，读完整个响应再解析，不处理长连接与分块。
//! 拒绝非 200 状态，响应缺字段时返回错误而不是默认值。

use std::fmt;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::{json, Value};

use super::htpasswd::{base64_encode, RC_USER};
use super::launch::REMOTE_NAME;

/// RC 客户端的默认读写超时。
pub const RC_TIMEOUT: Duration = Duration::from_secs(10);
/// rclone job 状态里保留最近一次进度，只给这一层解析用；更久的状态由 Mooring 落盘。
pub const GROUP_PREFIX: &str = "job/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RcError {
    Io(String),
    Malformed(String),
    Status(u16, String),
}

impl fmt::Display for RcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RcError::Io(text) => write!(f, "RC 连接失败：{text}"),
            RcError::Malformed(text) => write!(f, "RC 响应不合法：{text}"),
            RcError::Status(code, body) => write!(f, "RC 返回 {code}：{body}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RcClient {
    port: u16,
    user: String,
    password: String,
    timeout: Duration,
}

impl RcClient {
    pub fn new(port: u16, password: impl Into<String>) -> Self {
        RcClient {
            port,
            user: RC_USER.to_string(),
            password: password.into(),
            timeout: RC_TIMEOUT,
        }
    }

    pub fn with_timeout(port: u16, password: impl Into<String>, timeout: Duration) -> Self {
        RcClient {
            port,
            user: RC_USER.to_string(),
            password: password.into(),
            timeout,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn call(&self, endpoint: &str, body: &Value) -> Result<Value, RcError> {
        let payload =
            serde_json::to_vec(body).map_err(|err| RcError::Malformed(err.to_string()))?;
        let auth = base64_encode(format!("{}:{}", self.user, self.password).as_bytes());
        let header = format!(
            "POST /{endpoint} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Basic {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.port,
            auth,
            payload.len()
        );
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut stream =
            TcpStream::connect_timeout(&addr, self.timeout).map_err(|err| RcError::Io(err.to_string()))?;
        let _ = stream.set_read_timeout(Some(self.timeout));
        let _ = stream.set_write_timeout(Some(self.timeout));
        stream
            .write_all(header.as_bytes())
            .map_err(|err| RcError::Io(err.to_string()))?;
        stream
            .write_all(&payload)
            .map_err(|err| RcError::Io(err.to_string()))?;
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|err| RcError::Io(err.to_string()))?;
        let text = String::from_utf8_lossy(&raw);
        let Some((head, response_body)) = text.split_once("\r\n\r\n") else {
            return Err(RcError::Malformed("响应没有头部分隔符".to_string()));
        };
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| RcError::Malformed("响应没有状态码".to_string()))?;
        if status != 200 {
            return Err(RcError::Status(status, response_body.trim().to_string()));
        }
        serde_json::from_str(response_body.trim())
            .map_err(|err| RcError::Malformed(format!("响应不是 JSON：{err}")))
    }

    pub fn version(&self) -> Result<Value, RcError> {
        self.call("core/version", &json!({}))
    }

    pub fn options_info(&self) -> Result<Value, RcError> {
        self.call("options/info", &json!({}))
    }

    pub fn quit(&self) -> Result<Value, RcError> {
        self.call("core/quit", &json!({}))
    }

    pub fn set_bwlimit(&self, rate: &str) -> Result<Value, RcError> {
        self.call("core/bwlimit", &json!({ "rate": rate }))
    }

    pub fn start_copy(&self, request: &CopyRequest) -> Result<u64, RcError> {
        let value = self.call("sync/copy", &request.to_json())?;
        value
            .get("jobid")
            .and_then(Value::as_u64)
            .ok_or_else(|| RcError::Malformed("sync/copy 响应缺 jobid".to_string()))
    }

    pub fn job_status(&self, jobid: u64) -> Result<JobStatus, RcError> {
        let value = self.call("job/status", &json!({ "jobid": jobid }))?;
        Ok(JobStatus::from_value(&value))
    }

    pub fn stats(&self, group: &str) -> Result<SyncStats, RcError> {
        let endpoint = format!("core/stats?group={group}");
        let value = self.call(&endpoint, &json!({}))?;
        Ok(SyncStats::from_value(&value))
    }
}

/// 一次 `sync/copy` 请求。v1 只做单向 copy。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRequest {
    pub task_id: String,
    pub src_fs: String,
    pub dst_fs: String,
    pub dry_run: bool,
    pub transfers: u8,
    pub filter_rules: Vec<String>,
}

impl CopyRequest {
    pub fn from_task(task: &mooring_cli::SyncTask, dry_run: bool, filter_rules: Vec<String>) -> Self {
        CopyRequest {
            task_id: task.id.clone(),
            src_fs: task.source.display().to_string(),
            dst_fs: format!("{REMOTE_NAME}:{}", task.path),
            dry_run,
            transfers: task.transfers,
            filter_rules,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "srcFs": self.src_fs,
            "dstFs": self.dst_fs,
            "_async": true,
            "_group": format!("{GROUP_PREFIX}{}", self.task_id),
            "_config": {
                "DryRun": self.dry_run,
                "Transfers": self.transfers,
                "Checkers": 8,
                "createEmptySrcDirs": true
            },
            "_filter": { "FilterRule": self.filter_rules }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobStatus {
    pub finished: bool,
    pub success: bool,
    pub error: String,
    pub exit_code: Option<i32>,
}

impl JobStatus {
    pub fn from_value(value: &Value) -> Self {
        JobStatus {
            finished: value.get("finished").and_then(Value::as_bool).unwrap_or(false),
            success: value.get("success").and_then(Value::as_bool).unwrap_or(false),
            error: value.get("error").and_then(Value::as_str).unwrap_or("").to_string(),
            exit_code: value
                .get("exitCode")
                .and_then(Value::as_i64)
                .map(|code| code as i32),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SyncStats {
    pub bytes: u64,
    pub total_bytes: u64,
    pub speed: f64,
    pub transfers: u64,
    pub total_transfers: u64,
    pub errors: u64,
    pub checks: u64,
    pub total_checks: u64,
    pub elapsed_ms: u64,
}

impl SyncStats {
    pub fn from_value(value: &Value) -> Self {
        let num = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
        let elapsed = value.get("elapsedTime").and_then(Value::as_f64).unwrap_or(0.0);
        SyncStats {
            bytes: num("bytes"),
            total_bytes: num("totalBytes"),
            speed: value.get("speed").and_then(Value::as_f64).unwrap_or(0.0),
            transfers: num("transfers"),
            total_transfers: num("totalTransfers"),
            errors: num("errors"),
            checks: num("checks"),
            total_checks: num("totalChecks"),
            elapsed_ms: (elapsed * 1000.0) as u64,
        }
    }
}
