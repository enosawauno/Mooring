//! 带硬超时的子进程执行。
//!
//! 探针、挂载、卸载都要跑外部命令，而这三个命令都会在服务器不回话时一直等。
//! 超时只能靠这里兜住：命令自己那套超时以分钟计，按它排巡检会一轮叠在上一轮身上。

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

/// 与 [`run_with_deadline`] 相同，但先把 `input` 写进子进程的标准输入再关掉它。
///
/// 用标准输入而不是命令行传东西：密码拼进 argv 会被 `ps` 与进程审计日志看见。
pub fn run_with_input(cmd: &mut Command, input: &[u8], timeout: Duration) -> RunResult {
    cmd.stdin(Stdio::piped());
    let cmd = cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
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

    if let Some(mut pipe) = child.stdin.take() {
        let payload = input.to_vec();
        // 单独一个线程写：写满缓冲区时主线程还要负责判超时与收尸。
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = pipe.write_all(&payload);
        });
    }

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
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            _ => {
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
