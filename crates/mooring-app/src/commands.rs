//! 命令：界面能做的全部事情。
//!
//! 只有三类：读快照、发动作、读已经落盘的东西。没有一条命令能让界面绕过状态机去
//! 直接挂载——界面看得到的状态和引擎认为的状态必须是同一份。

use std::sync::Arc;

use tauri::State;

use crate::dto::{DoctorView, SnapshotView, Step, TimelineRow};
use crate::host::Host;

#[tauri::command]
pub fn snapshot(host: State<'_, Arc<Host>>) -> SnapshotView {
    host.snapshot()
}

#[tauri::command]
pub fn act(host: State<'_, Arc<Host>>, id: String, action: String) -> Result<(), String> {
    host.act(&id, &action)
}

#[tauri::command]
pub fn timeline(host: State<'_, Arc<Host>>, limit: Option<usize>) -> Vec<TimelineRow> {
    host.timeline(limit.unwrap_or(50))
}

#[tauri::command]
pub fn diagnose(host: State<'_, Arc<Host>>, id: String) -> Result<DoctorView, String> {
    host.diagnose(&id)
}

#[tauri::command]
pub fn check(
    host: State<'_, Arc<Host>>,
    host_name: String,
    share: String,
    username: String,
) -> Vec<Step> {
    host.check(&host_name, &share, &username)
}

#[tauri::command]
pub fn open_target(host: State<'_, Arc<Host>>, id: String) -> Result<(), String> {
    host.open_target(&id)
}

#[tauri::command]
pub fn reveal(host: State<'_, Arc<Host>>) -> Result<(), String> {
    host.reveal_state_dir()
}

/// 面板比主窗口小得多，装不下共享详情与设置。面板上点「打开窗口」时叫主窗口出来。
///
/// 带 `view` 时把主窗口切到那一页：面板的空状态装不下表单，得让它跳过去。
#[tauri::command]
pub fn show_main(app: tauri::AppHandle, view: Option<String>) {
    use tauri::Manager;
    crate::show_main_window(&app);
    if let Some(view) = view {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.eval(&format!("location.hash = '#main/{view}'"));
        }
    }
}

/// 登录时是否自动启动。读的是系统里真实存在的那份配置，不是界面里的开关状态。
#[tauri::command]
pub fn login_state() -> bool {
    crate::login::enabled()
}

#[tauri::command]
pub fn set_login(on: bool) -> Result<(), String> {
    crate::login::set(on)
}

/// 表单里填的东西。字段名与界面上的输入框一一对应。
#[derive(serde::Deserialize)]
pub struct DraftInput {
    pub id: String,
    pub host: String,
    pub share: String,
    pub mountpoint: String,
    pub username: String,
    pub interval: u64,
    pub auto_mount: bool,
}

#[tauri::command]
pub fn add_target(host: State<'_, Arc<Host>>, draft: DraftInput) -> Result<(), String> {
    host.add_target(crate::config_write::Draft {
        id: draft.id,
        host: draft.host,
        share: draft.share,
        mountpoint: draft.mountpoint,
        username: draft.username,
        interval_secs: draft.interval,
        auto_mount: draft.auto_mount,
    })
}

#[tauri::command]
pub fn set_target_enabled(host: State<'_, Arc<Host>>, id: String, on: bool) -> Result<(), String> {
    host.set_target_enabled(&id, on)
}

/// 配置写完让引擎按新配置重来一遍，不重启进程。
#[tauri::command]
pub fn reload(host: State<'_, Arc<Host>>) -> Result<(), String> {
    host.reload()
}

/// 状态变化时要不要弹系统通知。写回配置再热重载，界面开关与文件不会说法不一。
#[tauri::command]
pub fn set_notify(host: State<'_, Arc<Host>>, on: bool) -> Result<(), String> {
    host.set_notify(on)
}

/// 记一条凭据。密码走内存，不落配置、不进日志。
#[tauri::command]
pub fn save_password(
    host: State<'_, Arc<Host>>,
    host_name: String,
    user: String,
    password: String,
) -> Result<(), String> {
    host.save_password(&host_name, &user, &password)
}

/// 哪些主机已经存过密码。界面打开设置页时才问，启动路径不问。
#[tauri::command]
pub fn password_hosts(host: State<'_, Arc<Host>>) -> Vec<String> {
    host.password_hosts()
}

/// 清掉某台服务器的凭据。
#[tauri::command]
pub fn forget_password(host: State<'_, Arc<Host>>, host_name: String) -> Result<(), String> {
    host.forget_password(&host_name)
}
