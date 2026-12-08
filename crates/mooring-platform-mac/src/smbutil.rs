//! 探针：新建一次短会话，只读共享清单。
//!
//! 为什么不是「读一下挂载点」：连接半死时文件操作会从缓存里返回成功，容量数字都和断开前
//! 一模一样。为什么不是「连 445 端口」：服务停掉之后端口仍在监听，TCP 照样连得上。
//!
//! 超时必须是硬性的：客户端自己的自然超时可达六十秒，按它排巡检会一轮叠在上一轮身上。

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mooring_core::{ProbeOutcome, Target};

/// 绝对路径：PATH 里出现同名程序就会换掉判据。
const SMBUTIL: &str = "/usr/bin/smbutil";

/// 共享清单里可能出现的类型词。
///
/// 共享名可以含空格，所以不能按列切分——只能认「名字之后紧跟类型词」，
/// 否则 `SN` 会把 `SN 640` 也当成自己。
const SHARE_TYPES: [&str; 3] = ["Disk", "IPC", "Printer"];

/// 一次子进程执行的结果。
pub enum RunResult {
    Done {
        code: i32,
        stdout: String,
        stderr: String,
    },
    /// 到点未返回，进程已被回收。
    Hung,
}

/// 探活。
///
/// `-N` 不弹密码框，会在有匹配条目时静默使用钥匙串里的凭据；没有条目就失败，
/// 因此这条路径在无人值守时不会挂住等输入。
pub fn probe(target: &Target<'_>, timeout: Duration) -> ProbeOutcome {
    let url = format!("//{}@{}", target.username, target.host);
    let mut cmd = Command::new(SMBUTIL);
    cmd.args(["view", "-N", &url]);

    match run_with_deadline(&mut cmd, timeout) {
        RunResult::Hung => ProbeOutcome::Hung,
        RunResult::Done {
            code,
            stdout,
            stderr,
        } => classify(code, &stdout, &stderr, target.share),
    }
}

/// 把一次执行的输出翻译成探针结论。
///
/// 认证与「主机不可达」在这里分开，因为前者会走慢速重试、后者只累计失败次数；
/// 混在一起会让密码错的目标被当成断线一直重试，撞上账号锁定阈值。
pub fn classify(code: i32, stdout: &str, stderr: &str, share: &str) -> ProbeOutcome {
    if code == 0 {
        if share_listed(stdout, share) {
            ProbeOutcome::Ok
        } else {
            ProbeOutcome::ShareMissing
        }
    } else if stderr.to_ascii_lowercase().contains("authentication") {
        ProbeOutcome::AuthRejected
    } else {
        // 连接被拒、主机不可达、客户端自己放弃，在判定上是同一件事：没答。
        ProbeOutcome::HostDown
    }
}

/// 共享清单里有没有这个共享。
///
/// 两种接受形：整行就是名字，或名字后面紧跟一个类型词。后者是为了兼容含空格的共享名，
/// 同时不把 `SN 640` 记到 `SN` 头上。
pub fn share_listed(listing: &str, share: &str) -> bool {
    let want = share.trim();
    if want.is_empty() {
        return false;
    }
    listing.lines().any(|line| {
        let line = line.trim_end();
        if line.trim() == want {
            return true;
        }
        let Some(rest) = line.strip_prefix(want) else {
            return false;
        };
        let rest = rest.trim_start();
        SHARE_TYPES.iter().any(|kind| {
            rest.strip_prefix(kind)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
        })
    })
}

/// 跑一个子进程，最多等 `timeout`，到点杀掉。
///
/// 输出由两个线程各自抽干：只 wait 不读，管道写满时子进程会阻塞在写上，
/// 于是「等它结束」变成「等一个永远不会结束的进程」。
pub fn run_with_deadline(cmd: &mut Command, timeout: Duration) -> RunResult {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return RunResult::Done {
                code: -1,
                stdout: String::new(),
                stderr: format!("无法启动子进程：{err}"),
            }
        }
    };

    let out = drain(child.stdout.take());
    let errs = drain(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let mut status = None;
    loop {
        match child.try_wait() {
            Ok(Some(done)) => {
                status = Some(done);
                break;
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                // 到点、或者问不到状态：杀掉收尸，绝不留给下一轮。
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }

    let stdout = out.join().unwrap_or_default();
    let stderr = errs.join().unwrap_or_default();
    match status {
        Some(done) => RunResult::Done {
            code: done.code().unwrap_or(-1),
            stdout,
            stderr,
        },
        None => RunResult::Hung,
    }
}

fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<String> {
    let mut pipe = pipe;
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut handle) = pipe.take() {
            let _ = handle.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}
