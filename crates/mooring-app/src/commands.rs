//! 命令：界面能做的全部事情。
//!
//! 只有三类：读快照、发动作、读已经落盘的东西。没有一条命令能让界面绕过状态机去
//! 直接挂载——界面看得到的状态和引擎认为的状态必须是同一份。

use std::sync::Arc;

use tauri::State;

use crate::dto::{
    DoctorView, FeedbackDraftInput, FeedbackLoaded, FeedbackOutcomeView, FeedbackPreviewView,
    SnapshotView, Step, TimelineRow,
};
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

/// 反馈页的初始数据：草稿、附件、待补传数量。
#[tauri::command]
pub fn feedback_load(host: State<'_, Arc<Host>>) -> FeedbackLoaded {
    let draft = host.feedback_draft().unwrap_or_default();
    FeedbackLoaded {
        kind: draft.kind,
        text: draft.text,
        include_logs: draft.include_logs,
        attachments: crate::feedback::package::draft_attachments_list(&host.state_dir),
        pending: host.feedback_pending(),
    }
}

/// 提交前看一眼将要带上的诊断信息。只读，不落盘。
#[tauri::command]
pub fn feedback_preview(
    host: State<'_, Arc<Host>>,
    include_logs: bool,
) -> FeedbackPreviewView {
    let context = host.feedback_context(include_logs);
    let (metadata_text, logs_text) = context.preview(include_logs);
    FeedbackPreviewView {
        metadata_text,
        logs_text,
    }
}

/// 打开系统文件选择器，返回用户选中的路径。
#[tauri::command]
pub fn feedback_pick_files() -> Vec<String> {
    crate::feedback::picker::pick()
}

#[tauri::command]
pub fn feedback_add_attachment(
    host: State<'_, Arc<Host>>,
    path: String,
) -> Result<crate::feedback::Attachment, String> {
    host.feedback_add_attachment(&path)
}

#[tauri::command]
pub fn feedback_remove_attachment(host: State<'_, Arc<Host>>, file_name: String) {
    host.feedback_remove_attachment(&file_name);
}

/// 只存正文与开关，附件留在草稿目录里。
#[tauri::command]
pub fn feedback_save_draft(
    host: State<'_, Arc<Host>>,
    draft: FeedbackDraftInput,
) -> Result<(), String> {
    host.feedback_save_draft(&draft.kind, &draft.text, draft.include_logs)
}

#[tauri::command]
pub fn feedback_clear(host: State<'_, Arc<Host>>) {
    host.feedback_clear();
}

/// 提交。打包与上传都可能拖几秒到几分钟，放到阻塞线程里跑，界面不跟着卡。
#[tauri::command]
pub async fn feedback_submit(
    host: State<'_, Arc<Host>>,
    kind: String,
    text: String,
    include_logs: bool,
) -> Result<FeedbackOutcomeView, String> {
    let host = Arc::clone(host.inner());
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        host.feedback_submit(&kind, &text, include_logs)
    })
    .await
    .map_err(|err| format!("提交任务没能完成：{err}"))??;

    Ok(FeedbackOutcomeView {
        uploaded: outcome.uploaded,
        remote_id: outcome.remote_id,
        local_id: outcome.id,
        package: outcome.package.display().to_string(),
        error: outcome.error,
        warning: outcome.warning,
    })
}

/// 手动补传一次还没送出去的包。
#[tauri::command]
pub async fn feedback_recover(
    host: State<'_, Arc<Host>>,
) -> Result<crate::feedback::Recover, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.feedback_recover())
        .await
        .map_err(|err| format!("补传任务没能完成：{err}"))
}

#[tauri::command]
pub fn feedback_reveal(host: State<'_, Arc<Host>>) -> Result<(), String> {
    host.feedback_reveal()
}

/// 主窗口的最小化。自绘标题栏用，Windows 上没有系统按钮可点。
#[tauri::command]
pub fn window_minimize(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.minimize();
    }
}

/// 无边框窗口的边缘缩放。方向由界面的 8 个热区给出，循环在 resize 模块里跑。
#[tauri::command]
pub fn window_resize(app: tauri::AppHandle, direction: String) {
    crate::resize::begin(&app, &direction);
}

/// 关闭按钮只收窗口，不退出进程：退出在托盘菜单里，巡检要继续跑。
#[tauri::command]
pub fn window_close(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.close();
    }
}

