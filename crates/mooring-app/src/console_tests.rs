use super::quiet;
use std::process::Command;

/// 压住控制台不能把子进程的输出也压掉：反馈上传全靠 curl 的 stdout 判结果。
#[test]
fn a_quiet_child_still_reports_its_output() {
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("cmd");
        command.args(["/c", "echo", "mooring"]);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("/bin/echo");
        command.arg("mooring");
        command
    };

    quiet(&mut command);
    let out = command.output().expect("子进程该能起来");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("mooring"),
        "输出被吞掉了：{:?}",
        out
    );
}
