//! rclone RC API 客户端：std 手写 loopback HTTP/1.1 + Basic auth。
//!
//! 只连 127.0.0.1；请求带 `Connection: close`，读完整个响应再解析，不处理长连接与分块。
//! 拒绝非 200 状态，响应缺字段时返回错误而不是默认值。

use std::fmt;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use mooring_cli::SyncBackend;
use serde_json::{json, Value};

use super::htpasswd::{base64_encode, RC_USER};
use super::launch::{connection_string, RemoteAuth};

/// RC 客户端的默认读写超时。
pub const RC_TIMEOUT: Duration = Duration::from_secs(10);
/// rclone job 状态里保留最近一次进度，只给这一层解析用；更久的状态由 Mooring 落盘。
pub const GROUP_PREFIX: &str = "job/";

/// 每次尝试独立一个统计分组：rclone 按分组名累积计数，重名会让上一轮（如预演）的数字
/// 叠进本轮，历史里就会出现两倍的文件数与字节数。
pub fn stats_group(task_id: &str, run_id: u64, attempt: u32) -> String {
    format!("{GROUP_PREFIX}{task_id}/{run_id}/{attempt}")
}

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
        let chunked = head.lines().any(|line| {
            let lower = line.to_ascii_lowercase();
            lower.starts_with("transfer-encoding:") && lower.contains("chunked")
        });
        let body = if chunked {
            decode_chunked(response_body)?
        } else {
            response_body.to_string()
        };
        serde_json::from_str(body.trim())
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

    pub fn start_copyfile(&self, request: &CopyFileRequest) -> Result<u64, RcError> {
        let value = self.call("operations/copyfile", &request.to_json())?;
        value
            .get("jobid")
            .and_then(Value::as_u64)
            .ok_or_else(|| RcError::Malformed("operations/copyfile 响应缺 jobid".to_string()))
    }

    pub fn job_status(&self, jobid: u64) -> Result<JobStatus, RcError> {
        let value = self.call("job/status", &json!({ "jobid": jobid }))?;
        Ok(JobStatus::from_value(&value))
    }

    pub fn stats(&self, group: &str) -> Result<SyncStats, RcError> {
        let endpoint = format!("core/stats?group={}", percent_encode(group));
        let value = self.call(&endpoint, &json!({}))?;
        Ok(SyncStats::from_value(&value))
    }
}

/// 解码 `Transfer-Encoding: chunked` 的响应体；Go 的 http 服务端在响应较大时会分块。
fn decode_chunked(raw: &str) -> Result<String, RcError> {
    let mut rest = raw;
    let mut out = String::new();
    loop {
        let Some(pos) = rest.find("\r\n") else {
            return Err(RcError::Malformed("分块响应缺少长度行".to_string()));
        };
        let hex = rest[..pos].split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16)
            .map_err(|_| RcError::Malformed("分块响应长度不是十六进制".to_string()))?;
        rest = &rest[pos + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size {
            return Err(RcError::Malformed("分块响应长度不足".to_string()));
        }
        out.push_str(&rest[..size]);
        rest = &rest[size..];
        if let Some(stripped) = rest.strip_prefix("\r\n") {
            rest = stripped;
        } else {
            return Err(RcError::Malformed("分块响应缺少分隔".to_string()));
        }
    }
    Ok(out)
}

/// 查询参数的最小 URL 编码：任务 id 允许任意字符，不能直接拼进请求行。
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// 单个冲突文件按目标端新名字复制：走 `operations/copyfile`，和主任务共用统计分组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyFileRequest {
    pub src_fs: String,
    pub src_remote: String,
    pub dst_fs: String,
    pub dst_remote: String,
    pub backend: SyncBackend,
    pub group: String,
}

impl CopyFileRequest {
    pub fn to_json(&self) -> Value {
        let mut config = json!({});
        if self.backend == SyncBackend::Smb {
            config["Inplace"] = json!(true);
        }
        json!({
            "srcFs": self.src_fs,
            "srcRemote": self.src_remote,
            "dstFs": self.dst_fs,
            "dstRemote": self.dst_remote,
            "_async": true,
            "_group": self.group,
            "_config": config
        })
    }
}

/// SMB 并行同步共用的连接总预算。Windows 客户端版入站 SMB 会话总上限约 20，任务连接池
/// 按并发持有会话，多线程上传的每个写流还要再占一条；本机其它挂载与别的机器也会占位，
/// 所以所有并行任务共用 8 条，留出足够空位避免被服务端拒连。
const SMB_SESSION_BUDGET: u8 = 8;

/// 按任务并发上限把 SMB 连接预算分给每个任务：不同任务各拼各的连接串、各建连接池，
/// 合起来不能超过总预算，否则多任务并发时仍会把对端会话打满。
pub fn smb_budget_per_task(max_parallel_tasks: usize) -> u8 {
    let tasks = max_parallel_tasks.clamp(1, 4) as u8;
    (SMB_SESSION_BUDGET / tasks).max(2)
}

/// 一次 `sync/copy` 请求。v1 只做单向 copy。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRequest {
    pub task_id: String,
    pub src_fs: String,
    pub dst_fs: String,
    pub backend: SyncBackend,
    pub dry_run: bool,
    pub transfers: u8,
    pub smb_budget: u8,
    pub ignore_existing: bool,
    pub max_age_ns: Option<u64>,
    pub filter_rules: Vec<String>,
    pub group: String,
}

impl CopyRequest {
    /// 目标端用按任务现拼的连接字符串，不再引用命名 remote；凭据只以 obscure 形式进请求体。
    pub fn from_task(
        task: &mooring_cli::SyncTask,
        state_dir: &Path,
        auth: &RemoteAuth,
        dry_run: bool,
        filter_rules: Vec<String>,
    ) -> Result<Self, String> {
        Ok(CopyRequest {
            task_id: task.id.clone(),
            src_fs: task.source.display().to_string(),
            dst_fs: connection_string(task, state_dir, auth)?,
            backend: task.backend,
            dry_run,
            transfers: task.transfers,
            smb_budget: SMB_SESSION_BUDGET,
            ignore_existing: false,
            max_age_ns: None,
            filter_rules,
            group: format!("{GROUP_PREFIX}{}", task.id),
        })
    }

    pub fn with_group(mut self, group: impl Into<String>) -> Self {
        self.group = group.into();
        self
    }

    pub fn with_smb_budget(mut self, budget: u8) -> Self {
        self.smb_budget = budget;
        self
    }

    /// 不覆盖目标已有的同名文件：只传目标没有的新增。
    pub fn with_ignore_existing(mut self, ignore: bool) -> Self {
        self.ignore_existing = ignore;
        self
    }

    /// 只传输源端修改时间晚于 `当前时间 - max_age_ns` 的文件。
    pub fn with_max_age_ns(mut self, max_age_ns: Option<u64>) -> Self {
        self.max_age_ns = max_age_ns;
        self
    }

    pub fn to_json(&self) -> Value {
        // WebDAV 服务端在并发认证下会把部分请求回成 401；单传输单检查避免撞这个路径。
        // 重试 401 无法区分凭据被拒与瞬时拒绝，会把账号推向锁定，所以不在这里重试。
        let (transfers, checkers) = match self.backend {
            SyncBackend::Webdav => (1, 1),
            SyncBackend::Smb => {
                let budget = self.smb_budget.clamp(2, SMB_SESSION_BUDGET);
                let transfers = self.transfers.clamp(1, budget - 1);
                (transfers, budget - transfers)
            }
            SyncBackend::Sftp => (self.transfers, 8),
        };
        let mut config = json!({
            "DryRun": self.dry_run,
            "Transfers": transfers,
            "Checkers": checkers
        });
        if self.ignore_existing {
            config["IgnoreExisting"] = json!(true);
        }
        if self.backend == SyncBackend::Smb {
            // 大文件多线程上传每个写流各持一条 SMB 会话，会把连接数再乘上流数。
            config["MultiThreadStreams"] = json!(1);
            // SMB 写 .partial 再改名，会在目标被索引/杀毒等句柄短暂占用时被服务端判成共享冲突；
            // 直接写正式文件名，跳过这次改名。
            if !self.dry_run {
                config["Inplace"] = json!(true);
            }
        }
        let mut filter = json!({ "FilterRule": self.filter_rules });
        if let Some(max_age_ns) = self.max_age_ns {
            filter["MaxAge"] = json!(max_age_ns);
        }
        json!({
            "srcFs": self.src_fs,
            "dstFs": self.dst_fs,
            "_async": true,
            "_group": self.group,
            "createEmptySrcDirs": true,
            "_config": config,
            "_filter": filter
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobStatus {
    pub finished: bool,
    pub success: bool,
    pub error: String,
}

impl JobStatus {
    pub fn from_value(value: &Value) -> Self {
        JobStatus {
            finished: value.get("finished").and_then(Value::as_bool).unwrap_or(false),
            success: value.get("success").and_then(Value::as_bool).unwrap_or(false),
            error: value.get("error").and_then(Value::as_str).unwrap_or("").to_string(),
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
