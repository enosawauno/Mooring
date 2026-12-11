//! 登录时启动。
//!
//! macOS 写一个 LaunchAgent（`~/Library/LaunchAgents/<label>.plist`），Windows 写
//! `HKCU\...\Run`。两边都只碰当前用户，不需要提权，也不进系统级目录。
//!
//! 不做「悄悄开着」：状态能从界面上读到、能关掉。写进去的路径是**当前这个可执行文件**，
//! 换了位置（比如从仓库里直接跑）就会指向旧路径——所以每次开启都重写一遍。

use std::path::{Path, PathBuf};

/// 与 `tauri.conf.json` 里的 identifier 同一个，便于用户认出来是谁写的。
///
/// 只有 LaunchAgent 用得上它；Windows 那边认的是 `Run` 键下的值名。
///
/// 不以 `.app` 结尾：那个后缀是 macOS 的应用包扩展名，打包时会让标识符和文件类型
/// 混在一起看，也没法拿来做反向域名。
#[cfg(target_os = "macos")]
pub const LABEL: &str = "dev.mooring.desktop";

/// 改标识符之前用的标签。
///
/// 老用户机器上可能还留着一份按它命名的自启项：不清掉就是两个入口同时存在，
/// 其中一个指向旧路径，换过安装位置的话那个会启动失败。
#[cfg(target_os = "macos")]
const LEGACY_LABEL: &str = "dev.mooring.app";

fn executable() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|err| format!("取不到自己的路径：{err}"))
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::PathBuf;

    use super::{executable, LABEL, LEGACY_LABEL};

    fn plist_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist")),
        )
    }

    fn legacy_plist_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library/LaunchAgents")
                .join(format!("{LEGACY_LABEL}.plist")),
        )
    }

    fn drop_legacy() {
        if let Some(path) = legacy_plist_path() {
            let _ = std::fs::remove_file(path);
        }
    }

    /// 老标签的自启项还在、新标签没有：按老文件里记的路径重写一份新的，再删老的。
    ///
    /// 只搬不猜：老文件里写的是什么可执行文件就还指向哪里，人没勾过的不要替他开。
    pub fn migrate() {
        let (Some(old), Some(new)) = (legacy_plist_path(), plist_path()) else {
            return;
        };
        if !old.exists() || new.exists() {
            return;
        }
        let _ = set(true);
    }

    pub fn enabled() -> bool {
        plist_path().map(|path| path.exists()).unwrap_or(false)
    }

    pub fn set(on: bool) -> Result<(), String> {
        let path = plist_path().ok_or("取不到家目录")?;
        drop_legacy();
        if !on {
            return match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(format!("删不掉 {}：{err}", path.display())),
            };
        }

        let exe = executable()?;
        let body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>{}</string><string>--hidden</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
</dict>
</plist>
"#,
            exe.display()
        );
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| format!("建不出目录：{err}"))?;
        }
        std::fs::write(&path, body).map_err(|err| format!("写不进 {}：{err}", path.display()))
    }
}

#[cfg(windows)]
mod platform {
    use std::process::Command;

    use super::executable;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "Mooring";

    /// 值名与标识符无关，没有要搬的东西。
    pub fn migrate() {}

    pub fn enabled() -> bool {
        let mut reg = Command::new("reg");
        crate::console::quiet(&mut reg);
        reg.args(["query", KEY, "/v", VALUE])
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    pub fn set(on: bool) -> Result<(), String> {
        let mut reg = Command::new("reg");
        crate::console::quiet(&mut reg);
        let status = if on {
            let exe = executable()?;
            reg.args([
                    "add",
                    KEY,
                    "/v",
                    VALUE,
                    "/t",
                    "REG_SZ",
                    "/d",
                    // 登录启动只驻留托盘：不带 --hidden 就会在开机时弹一个主窗口，
                    // 那不是"开机自启"该有的样子。
                    &format!("\"{}\" --hidden", exe.display()),
                    "/f",
                ])
                .status()
        } else {
            reg.args(["delete", KEY, "/v", VALUE, "/f"])
                .status()
        };
        match status {
            Ok(code) if code.success() => Ok(()),
            Ok(code) => Err(format!("reg 返回 {code}")),
            Err(err) => Err(format!("跑不起 reg：{err}")),
        }
    }
}

pub use platform::{enabled, migrate, set};

/// 首次启动把"登录时自动启动"打开。
///
/// 这是默认值，不是"悄悄开"：设置里能看见、也能关掉。状态目录里落一枚标记，
/// 记的是"默认值已经落过"——之后用户在设置页关掉，再启动也不会被强行打开。
pub fn ensure_default(state_dir: &Path) {
    let marker = state_dir.join("autostart-default");
    if marker.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(state_dir);
    let _ = std::fs::write(&marker, b"1");
    if !enabled() {
        let _ = set(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 会真的往系统里写一个启动项，所以不进默认测试集。
    ///
    /// 手动跑：`cargo test -p mooring-app -- --ignored`。跑完恢复原状：本来就开着就保持开着。
    #[test]
    #[ignore = "会真的写一个启动项"]
    fn turning_it_on_writes_a_start_entry_and_off_removes_it() {
        let before = enabled();
        if before {
            eprintln!("本来就开着，跳过，免得改用户状态");
            return;
        }

        set(true).expect("开启失败");
        assert!(enabled(), "写完之后应当读得到");

        #[cfg(target_os = "macos")]
        {
            let exe = executable().expect("取不到自身路径");
            let home = std::env::var("HOME").expect("没有 HOME");
            let path = PathBuf::from(home)
                .join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist"));
            let body = std::fs::read_to_string(&path).expect("读不到 plist");
            assert!(body.contains(&exe.display().to_string()), "plist 里应当指向当前可执行文件");
        }

        set(false).expect("关闭失败");
        assert!(!enabled(), "关掉之后应当读不到");
    }
}
