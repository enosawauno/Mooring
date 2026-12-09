//! 列出某个账号在服务器上可见的 SMB 共享。
//!
//! 这是用户点出来的一次性动作，不在巡检路径上：它要用刚输入、尚未落盘的密码，
//! 所以不能走 `Platform::probe`（那条路径只认钥匙串里已有的条目）。
//!
//! 密码不经过 argv：辅助进程从标准输入读四段，再用 `script` 分配 PTY 喂给
//! `smbutil view //user@host`。`script` 的输出只在本进程里解析，父进程只收到
//! 共享名；超时按进程组回收，避免 `smbutil` 留在后台。

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::proc::run_with_input;
use crate::proc::RunResult;

/// 扫描辅助进程的开关。由应用在拿单实例锁之前分流。
pub const HELPER_FLAG: &str = "--smb-list-helper";
/// 用户点一次最多等多久。超过就报超时，不让界面一直转。
pub const SCAN_TIMEOUT: Duration = Duration::from_secs(5);

const MOORING_HELPER: &str = "MOORING_HELPER";
const SCRIPT: &str = "/usr/bin/script";
const SMBUTIL: &str = "/usr/bin/smbutil";
const HELPER_AUTH: i32 = 3;
const HELPER_HOST: i32 = 4;
const HELPER_TIMEOUT: i32 = 5;

/// 扫描失败的类型。界面据此给不同文案，认证失败尤其不能混成“主机不可达”。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareError {
    AuthRejected,
    HostDown,
    Timeout,
    Other,
}

/// 交给辅助进程的三段，用 NUL 分隔：主机、用户名、密码。
pub fn helper_payload(host: &str, user: &str, password: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for part in [host, user, password] {
        out.extend_from_slice(part.as_bytes());
        out.push(0);
    }
    out
}

/// 把辅助进程读到的三段还原。空主机或空用户名直接判坏数据。
pub fn parse_payload(raw: &[u8]) -> Option<(String, String, String)> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut parts = text.split('\0');
    let host = parts.next()?.to_string();
    let user = parts.next()?.to_string();
    let password = parts.next()?.to_string();
    if host.is_empty() || user.is_empty() {
        return None;
    }
    Some((host, user, password))
}

/// 父进程侧：起辅助进程、喂凭据、收共享名。
///
/// 辅助进程自己也会在超时前回收 `script`；这里再兜一层，防它自己卡死。
pub fn list(
    host: &str,
    user: &str,
    password: &str,
    timeout: Duration,
) -> Result<Vec<String>, ShareError> {
    let helper = std::env::var_os(MOORING_HELPER).ok_or(ShareError::Other)?;
    let payload = helper_payload(host, user, password);
    let mut cmd = Command::new(helper);
    cmd.arg(HELPER_FLAG);

    match run_with_input(&mut cmd, &payload, timeout) {
        RunResult::Hung => Err(ShareError::Timeout),
        RunResult::Done {
            code,
            stdout,
            stderr,
        } => match code {
            0 => Ok(parse_names(&stdout)),
            HELPER_AUTH => Err(ShareError::AuthRejected),
            HELPER_HOST => Err(ShareError::HostDown),
            HELPER_TIMEOUT => Err(ShareError::Timeout),
            _ => {
                eprintln!("扫描辅助进程失败：{stderr}");
                Err(ShareError::Other)
            }
        },
    }
}

/// 辅助进程侧：读凭据，跑 `script` + `smbutil`，只把共享名写到标准输出。
pub fn run_helper() -> i32 {
    let mut raw = Vec::new();
    if std::io::stdin().read_to_end(&mut raw).is_err() {
        return 1;
    }
    let Some((host, user, password)) = parse_payload(&raw) else {
        return 1;
    };

    // 给父进程留一秒余量：辅助进程先杀自己的进程组，父进程再兜底杀辅助进程。
    let budget = SCAN_TIMEOUT.saturating_sub(Duration::from_secs(1));
    match run_script(&host, &user, &password, budget) {
        RunResult::Hung => HELPER_TIMEOUT,
        RunResult::Done {
            code,
            stdout,
            stderr,
        } => {
            let stdout = redact(&stdout, &password);
            let stderr = redact(&stderr, &password);
            match classify(code, &stdout, &stderr) {
                Ok(names) => {
                    for name in names {
                        println!("{name}");
                    }
                    0
                }
                Err(ShareError::AuthRejected) => HELPER_AUTH,
                Err(ShareError::HostDown) | Err(ShareError::Timeout) | Err(ShareError::Other) => {
                    HELPER_HOST
                }
            }
        }
    }
}

/// 密码若被 PTY 回显，从送进分类器的文本里抹掉；否则密码里恰好含
/// `authentication` 这类词时，会把一次超时误判成凭据被拒。
fn redact(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "")
    }
}

/// 把 `script`/`smbutil` 的输出翻成共享名或错误。
///
/// `script` 把 stderr 合进了 PTY，所以两路一起看；认证失败必须优先于“进程非零退出”。
fn classify(code: i32, stdout: &str, stderr: &str) -> Result<Vec<String>, ShareError> {
    let combined = format!("{stdout}\n{stderr}");
    let lower = combined.to_ascii_lowercase();
    if lower.contains("authentication") || lower.contains("logon failure") {
        return Err(ShareError::AuthRejected);
    }
    if code != 0 {
        return Err(ShareError::HostDown);
    }
    let names = parse_shares(stdout);
    if names.is_empty()
        && (lower.contains("connection refused")
            || lower.contains("timed out")
            || lower.contains("no route"))
    {
        return Err(ShareError::HostDown);
    }
    Ok(names)
}

/// 从 `smbutil view` 的表格里取 Disk 类型的共享名。
///
/// 按表头 `Type` 的列位切分，不按空白切：共享名可以含空格，按空白切会把
/// `Emby Media` 切成两半。找不到表头时退回“名字 + 类型词”的匹配。
pub fn parse_shares(output: &str) -> Vec<String> {
    let lines: Vec<&str> = output.lines().collect();
    let type_col = lines.iter().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        if lower.contains("share") && lower.contains("type") {
            lower.find("type")
        } else {
            None
        }
    });

    let mut names = Vec::new();
    let mut started = type_col.is_none();
    for line in lines {
        let line = line.trim_end_matches('\r');
        if !started {
            let lower = line.to_ascii_lowercase();
            if lower.contains("share") && lower.contains("type") {
                started = true;
            }
            continue;
        }
        if line.trim().is_empty() || line.starts_with('-') {
            continue;
        }

        let parsed = if let Some(col) = type_col {
            let at = col.min(line.len());
            match (line.get(..at), line.get(at..)) {
                (Some(name), Some(kind)) => {
                    let kind = kind.trim_start();
                    if kind.starts_with("Disk")
                        || kind.starts_with("IPC")
                        || kind.starts_with("Printer")
                    {
                        (name.trim(), kind)
                    } else {
                        match split_by_type(line) {
                            Some(pair) => pair,
                            None => continue,
                        }
                    }
                }
                _ => match split_by_type(line) {
                    Some(pair) => pair,
                    None => continue,
                },
            }
        } else {
            match split_by_type(line) {
                Some(pair) => pair,
                None => continue,
            }
        };
        let (name, kind) = parsed;
        // `$` 结尾是隐藏/管理共享（ADMIN$、C$…）：用户在“选一个共享”时不会要它们，
        // 真要用隐藏共享仍可在输入框里手敲。
        if kind.starts_with("Disk")
            && !name.is_empty()
            && !name.ends_with('$')
            && !names.iter().any(|n| n == name)
        {
            names.push(name.to_string());
        }
    }
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names
}

/// 没有表头时的退路：找被空白包住的类型词，名字取它前面那段。
fn split_by_type(line: &str) -> Option<(&str, &str)> {
    let mut best: Option<(usize, &str)> = None;
    for kind in ["Disk", "IPC", "Printer"] {
        let mut from = 0;
        while let Some(pos) = line[from..].find(kind) {
            let at = from + pos;
            let before_ok = at > 0 && line.as_bytes()[at - 1].is_ascii_whitespace();
            let after = &line[at + kind.len()..];
            let after_ok = after.is_empty() || after.starts_with(char::is_whitespace);
            if before_ok && after_ok && best.map_or(true, |(old, _)| at < old) {
                best = Some((at, kind));
                break;
            }
            from = at + kind.len();
        }
    }
    best.map(|(at, _)| (line[..at].trim(), &line[at..]))
}

/// 父进程只收名字：辅助进程已经过滤过，这里只做去空行与排序。
fn parse_names(stdout: &str) -> Vec<String> {
    let mut names: Vec<String> = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names.dedup();
    names
}

/// 跑 `script`，把密码从标准输入喂给 PTY，超时按进程组回收。
fn run_script(host: &str, user: &str, password: &str, timeout: Duration) -> RunResult {
    use std::os::unix::process::CommandExt;
    use std::sync::mpsc;

    let mut cmd = Command::new(SCRIPT);
    cmd.args(["-q", "/dev/null", SMBUTIL, "view", &format!("//{user}@{host}")]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // 新进程组：超时杀 -pid，连 script 带 smbutil 一起收掉。
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return RunResult::Done {
                code: -1,
                stdout: String::new(),
                stderr: format!("无法启动 script：{err}"),
            }
        }
    };
    let pid = child.id() as i32;
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();

    // `script` 的输出必须边读边看：密码提示出现之前不能写密码，
    // 否则 PTY 会把密码回显在一行提示之前，smbutil 再等就永远等不到。
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    if let Some(out) = stdout {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut reader = std::io::BufReader::new(out);
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(Vec::new());
        });
    }

    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let mut sent = false;
    let mut status = None;
    loop {
        while let Ok(chunk) = rx.try_recv() {
            if !chunk.is_empty() {
                output.extend_from_slice(&chunk);
            }
        }
        if !sent && prompt_seen(&output) {
            if let Some(pipe) = stdin.as_mut() {
                let _ = pipe.write_all(format!("{password}\n").as_bytes());
                let _ = pipe.flush();
            }
            sent = true;
        }
        match child.try_wait() {
            Ok(Some(done)) => {
                status = Some(done);
                break;
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                kill_group(pid);
                let _ = child.wait();
                break;
            }
        }
    }

    // 收尾时再给读取线程一点时间；不 join，避免孙进程握着管道时把它拖住。
    let drain_until = Instant::now() + Duration::from_millis(100);
    while Instant::now() < drain_until {
        match rx.try_recv() {
            Ok(chunk) => {
                if !chunk.is_empty() {
                    output.extend_from_slice(&chunk);
                }
            }
            Err(mpsc::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
            Err(mpsc::TryRecvError::Disconnected) => break,
        }
    }

    let stdout = String::from_utf8_lossy(&output).into_owned();
    match status {
        Some(done) => RunResult::Done {
            code: done.code().unwrap_or(-1),
            stdout,
            stderr: String::new(),
        },
        None => RunResult::Hung,
    }
}

fn prompt_seen(output: &[u8]) -> bool {
    String::from_utf8_lossy(output)
        .to_ascii_lowercase()
        .contains("password")
}

fn kill_group(pid: i32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGKILL: i32 = 9;
    // 负 PID 表示整个进程组；script 与它拉起的 smbutil 在同一个组里。
    unsafe {
        kill(-pid, SIGKILL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_round_trips_three_parts() {
        let raw = helper_payload("nas.lan", "media-user", "p@ss word");
        assert_eq!(
            parse_payload(&raw),
            Some((
                "nas.lan".into(),
                "media-user".into(),
                "p@ss word".into()
            ))
        );
    }

    #[test]
    fn empty_host_is_rejected() {
        assert_eq!(parse_payload(b"\0user\0pass\0"), None);
    }

    #[test]
    fn listing_keeps_spaces_and_drops_non_disk() {
        let listing = "\
Password for user@host:\r
Share                     Type    Comments\r
--------------------------------------\r
TestRange                 Disk    test\r
Emby Media                Disk    media\r
IPC$                      IPC     Remote IPC\r
Printer1                  Printer printer\r
";
        assert_eq!(parse_shares(listing), vec!["Emby Media", "TestRange"]);
    }

    #[test]
    fn admin_shares_are_hidden_from_the_picker() {
        let listing = "\
Share                     Type    Comments\r
--------------------------------------\r
ADMIN$                    Disk    admin\r
C$                        Disk    admin\r
TestRange                 Disk    test\r
";
        assert_eq!(parse_shares(listing), vec!["TestRange"]);
    }

    #[test]
    fn a_name_that_contains_a_type_word_is_not_split() {
        let listing = "\
Share                     Type    Comments\r
--------------------------------------\r
My Disk Share             Disk    odd\r
";
        assert_eq!(parse_shares(listing), vec!["My Disk Share"]);
    }

    #[test]
    fn auth_failure_wins_over_exit_code() {
        let err = classify(
            1,
            "rejected the authentication",
            "",
        )
        .unwrap_err();
        assert_eq!(err, ShareError::AuthRejected);
    }

    #[test]
    fn a_clean_run_returns_names() {
        let listing = "\
Share                     Type    Comments\r
--------------------------------------\r
TestRange                 Disk    test\r
";
        assert_eq!(parse_shares(listing), vec!["TestRange"]);
        assert_eq!(classify(0, listing, "").unwrap(), vec!["TestRange"]);
    }

    #[test]
    fn no_shares_is_not_an_error() {
        let listing = "\
Share                     Type    Comments\r
--------------------------------------\r
";
        assert_eq!(classify(0, listing, "").unwrap(), Vec::<String>::new());
    }
}
