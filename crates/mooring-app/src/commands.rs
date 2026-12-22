//! 命令：界面能做的全部事情。
//!
//! 只有三类：读快照、发动作、读已经落盘的东西。没有一条命令能让界面绕过状态机去
//! 直接挂载——界面看得到的状态和引擎认为的状态必须是同一份。

use std::sync::Arc;

use tauri::State;

use crate::dto::{
    DoctorView, FeedbackDraftInput, FeedbackLoaded, FeedbackOutcomeView, FeedbackPreviewView,
    HostSession, ShareLogRow, SnapshotView, Step, SyncCredentialHintView, SyncDetailView,
    SyncDirEntryView, SyncHostKeyView, SyncRunReportView, SyncSaveResult, SyncSnapshotView,
    SyncTaskDraft, TimelineView,
};
use crate::host::Host;
use crate::lock::Session;

// ── 同步任务 ──────────────────────────────────────────────────────

#[tauri::command]
pub fn sync_snapshot(host: State<'_, Arc<Host>>) -> SyncSnapshotView {
    host.sync_snapshot()
}

#[tauri::command]
pub fn sync_detail(host: State<'_, Arc<Host>>, id: String) -> SyncDetailView {
    host.sync_detail(&id)
}

#[tauri::command]
pub async fn sync_save(
    host: State<'_, Arc<Host>>,
    draft: SyncTaskDraft,
) -> Result<SyncSaveResult, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.sync_save(&draft))
        .await
        .map_err(|err| format!("保存同步任务失败：{err}"))?
}

#[tauri::command]
pub fn sync_remove(host: State<'_, Arc<Host>>, id: String) -> Result<(), String> {
    host.sync_remove(&id)
}

#[tauri::command]
pub fn sync_reorder(host: State<'_, Arc<Host>>, ids: Vec<String>) -> Result<(), String> {
    host.sync_reorder(&ids)
}

/// 按表单当前连接信息列出远端目录，供点选 NAS 远端路径（凭据只在本次调用内存里使用）。
#[tauri::command]
pub async fn sync_browse_remote(
    host: State<'_, Arc<Host>>,
    draft: crate::dto::SyncRemoteBrowseDraft,
) -> Result<crate::dto::SyncRemoteDirsView, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.sync_browse_remote(&draft))
        .await
        .map_err(|err| format!("读取远端目录失败：{err}"))?
}

/// 表单第一步的连通性检测：失败时把原因带回界面，成功才允许进入下一步。
#[tauri::command]
pub async fn sync_check_connection(
    host: State<'_, Arc<Host>>,
    draft: crate::dto::SyncRemoteBrowseDraft,
) -> Result<(), String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.sync_check_connection(&draft))
        .await
        .map_err(|err| format!("连接检测失败：{err}"))?
}

#[tauri::command]
pub async fn sync_trigger(
    host: State<'_, Arc<Host>>,
    id: String,
    preview_only: Option<bool>,
) -> Result<SyncRunReportView, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || {
        host.sync_trigger(&id, preview_only.unwrap_or(false))
    })
    .await
    .map_err(|err| format!("同步任务执行失败：{err}"))?
}

#[tauri::command]
pub async fn sync_confirm(
    host: State<'_, Arc<Host>>,
    id: String,
    policy: Option<String>,
    cutoff_ms: Option<u64>,
) -> Result<SyncRunReportView, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || {
        host.sync_confirm(&id, policy.as_deref(), cutoff_ms)
    })
    .await
    .map_err(|err| format!("同步任务执行失败：{err}"))?
}

#[tauri::command]
pub async fn sync_recheck(
    host: State<'_, Arc<Host>>,
    id: String,
) -> Result<SyncSaveResult, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let plan = host.sync_recheck(&id)?;
        Ok(SyncSaveResult {
            warning: None,
            conflict_groups: plan.collisions,
            conflict_renames: plan
                .renames
                .into_iter()
                .map(|item| crate::dto::SyncConflictRenameView {
                    from: item.from,
                    to: item.to,
                })
                .collect(),
            skipped_dirs: plan.skipped_dirs,
            task_id: id,
        })
    })
    .await
    .map_err(|err| format!("重新检测失败：{err}"))?
}

#[tauri::command]
pub async fn sync_scan_host_keys(
    host: State<'_, Arc<Host>>,
    id: String,
) -> Result<Vec<SyncHostKeyView>, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.sync_scan_host_keys(&id))
        .await
        .map_err(|err| format!("扫描主机指纹失败：{err}"))?
}

#[tauri::command]
pub fn sync_confirm_host_keys(
    host: State<'_, Arc<Host>>,
    id: String,
    lines: Vec<String>,
) -> Result<(), String> {
    host.sync_confirm_host_keys(&id, &lines)
}

#[tauri::command]
pub fn sync_browse_dir(
    host: State<'_, Arc<Host>>,
    source: String,
    rel: Option<String>,
) -> Result<Vec<SyncDirEntryView>, String> {
    host.sync_browse_dir(&source, &rel.unwrap_or_default())
}

/// 同步表单回填用：这台主机存过凭据时给出用户名与“已有密码”标记，明文密码从不下发。
#[tauri::command]
pub fn sync_credential_hint(
    host: State<'_, Arc<Host>>,
    host_name: String,
) -> Option<SyncCredentialHintView> {
    host.sync_credential_hint(&host_name)
}

/// 同步表单历史输入：填过的主机、端口与各协议上次成功执行的端口，供新建任务提示与自动填写。
#[tauri::command]
pub fn sync_form_history(
    state: State<'_, Arc<Host>>,
) -> crate::dto::SyncFormHistoryView {
    state.sync_form_history()
}

/// 预览结果里的按规则排除文件数：单独异步计算，预览结果先返回不转圈等待。
#[tauri::command]
pub async fn sync_preview_excluded(
    host: State<'_, Arc<Host>>,
    id: String,
) -> Result<u64, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.sync_preview_excluded(&id))
        .await
        .map_err(|err| format!("统计排除文件失败：{err}"))?
}

/// 预览关闭或暂不执行：解除该任务的自动触发挂起。
#[tauri::command]
pub fn sync_preview_dismiss(state: State<'_, Arc<Host>>, id: String) {
    state.sync_preview_dismiss(&id);
}

/// 抓取 WebDAV 服务器证书（返回 PEM 与 SHA256 指纹），供用户确认信任该证书。
#[tauri::command]
pub async fn sync_scan_webdav_cert(
    host: State<'_, Arc<Host>>,
    host_name: String,
    port: u16,
) -> Result<crate::dto::SyncWebdavCertView, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.sync_scan_webdav_cert(&host_name, port))
        .await
        .map_err(|err| format!("读取 WebDAV 证书失败：{err}"))?
}

/// 保存用户确认的 WebDAV 服务器证书（只信任这一张，不跳过校验）。
#[tauri::command]
pub async fn sync_confirm_webdav_cert(
    host: State<'_, Arc<Host>>,
    host_name: String,
    port: u16,
    pem: String,
) -> Result<(), String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.sync_confirm_webdav_cert(&host_name, port, &pem))
        .await
        .map_err(|err| format!("保存 WebDAV 证书失败：{err}"))?
}

/// 弹系统文件夹选择框，给电脑端路径挑一个目录；取消返回空。
#[tauri::command]
pub async fn pick_sync_source_folder(initial: Option<String>) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::folder_picker::pick_folder(initial.as_deref())
    })
    .await
    .map_err(|err| format!("打开文件夹选择框失败：{err}"))?
}

// 自动分配位置的判据必须被外部测试文件锁住：判错一边就会悄悄改掉别人的路径。
#[cfg(all(test, target_os = "macos"))]
#[path = "commands_tests.rs"]
mod tests;

#[tauri::command]
pub fn snapshot(host: State<'_, Arc<Host>>) -> SnapshotView {
    host.snapshot()
}

#[tauri::command]
pub fn act(host: State<'_, Arc<Host>>, id: String, action: String) -> Result<(), String> {
    host.act(&id, &action)
}

/// 删除一条挂载。会真的去卸卷，所以放后台线程：服务器不在时那一步最长 15 秒，
/// 卡在命令线程上会把整个窗口一起冻住。返回值是「卷没卸掉」的原因，干净时为 `null`。
#[tauri::command]
pub async fn remove_target(
    host: State<'_, Arc<Host>>,
    id: String,
) -> Result<Option<String>, String> {
    let host = Arc::clone(&host);
    tauri::async_runtime::spawn_blocking(move || host.remove(&id))
        .await
        .map_err(|err| format!("删除时出错：{err}"))?
}

/// 打开窗口/解锁后的全面重检。在线且已挂的跳过，没挂的按配置决定是否补挂。
#[tauri::command]
pub fn recheck(host: State<'_, Arc<Host>>) {
    host.recheck();
}

#[tauri::command]
pub fn share_log(
    host: State<'_, Arc<Host>>,
    id: String,
    limit: Option<usize>,
) -> Result<Vec<ShareLogRow>, String> {
    host.share_log(&id, limit.unwrap_or(50).clamp(1, 200))
}

#[tauri::command]
pub fn host_sessions(
    host: State<'_, Arc<Host>>,
    id: String,
) -> Result<Vec<HostSession>, String> {
    host.host_sessions(&id)
}

#[tauri::command]
pub fn clear_host_sessions(
    host: State<'_, Arc<Host>>,
    id: String,
) -> Result<Vec<HostSession>, String> {
    host.clear_host_sessions(&id)
}

/// 读时间线要把整份文件解析一遍，和诊断同一种风险：同步命令会占住主线程。
#[tauri::command]
pub async fn timeline(
    host: State<'_, Arc<Host>>,
    id: Option<String>,
    limit: Option<usize>,
) -> Result<TimelineView, String> {
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || host.timeline(id.as_deref(), limit.unwrap_or(50)))
        .await
        .map_err(|err| format!("时间线没能读出来：{err}"))
}

/// 诊断要等网络，不能放在主线程上跑：同步命令是在 IPC 回调里直接执行的，
/// 等待期间窗口既不重绘也不处理点击。
#[tauri::command]
pub async fn diagnose(host: State<'_, Arc<Host>>, id: String) -> Result<DoctorView, String> {
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || host.diagnose(&id))
        .await
        .map_err(|err| format!("诊断没能跑起来：{err}"))?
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

/// 扫描某个账号可见的共享。用户点出来的动作，密码只在这一次调用里走。
/// 放在阻塞线程：平台层可能要等几秒的超时，不能冻住每秒一次的界面快照。
#[tauri::command]
pub async fn scan_shares(
    host: State<'_, Arc<Host>>,
    host_name: String,
    username: String,
    password: String,
) -> Result<Vec<String>, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || host.scan_shares(&host_name, &username, &password))
        .await
        .map_err(|err| format!("扫描任务失败：{err}"))?
}

#[tauri::command]
pub fn window_controls(host: State<'_, Arc<Host>>) -> String {
    crate::config_write::window_controls(&host.config_path)
        .as_str()
        .to_string()
}

/// 改标题栏按钮样式；配置写不进去就报错，界面据此保留旧选项。
#[tauri::command]
pub fn set_window_controls(host: State<'_, Arc<Host>>, value: String) -> Result<(), String> {
    crate::config_write::set_window_controls(&host.config_path, &value)
}

#[tauri::command]
pub fn open_target(host: State<'_, Arc<Host>>, id: String) -> Result<(), String> {
    host.open_target(&id)
}

/// 把发布页交给系统浏览器。更新检查要验清单签名，那一步等依赖批下来再做。
#[tauri::command]
pub fn open_release(host: State<'_, Arc<Host>>) -> Result<(), String> {
    host.open_release()
}

/// 源码页地址写死在二进制里：前端只能请求「打开源码页」，不能传任意 URL。
const REPO_PAGE: &str = "https://github.com/enosawauno/Mooring";

#[tauri::command]
pub fn open_repo() -> Result<(), String> {
    crate::host_util::open_path(std::path::Path::new(REPO_PAGE))
}

#[tauri::command]
pub fn reveal(host: State<'_, Arc<Host>>) -> Result<(), String> {
    host.reveal_state_dir()
}

/// 面板比主窗口小得多，装不下共享详情与设置。面板上点「打开窗口」时叫主窗口出来。
///
/// 带 `view` 时把主窗口切到那一页：面板的空状态装不下表单，得让它跳过去。
#[tauri::command]
pub fn show_main(app: tauri::AppHandle, host: State<'_, Arc<Host>>, view: Option<String>) {
    use tauri::Manager;
    let was_visible = app
        .get_webview_window("main")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false);
    crate::show_main_window(&app);
    if !was_visible {
        // 从托盘或隐藏状态打开才算一次「开窗」；已经在屏幕上时重复点图标不再探一轮。
        host.recheck();
    }
    if let Some(view) = view {
        if let Some(window) = app.get_webview_window("main") {
            // add 是浮层不是页面：hash 只负责换页，浮层还要显式叫一次；
            // 同一页上重复点托盘图标时 hash 不变，单靠 hashchange 不会触发。
            let script = if view == "add" {
                "location.hash = '#main/add'; if (window.__mooringOpenAdd) window.__mooringOpenAdd();"
                    .to_string()
            } else {
                format!("location.hash = '#main/{view}'")
            };
            let _ = window.eval(&script);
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
    pub name: String,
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
        name: draft.name,
        host: draft.host,
        share: draft.share,
        mountpoint: draft.mountpoint,
        username: draft.username,
        interval_secs: draft.interval,
        auto_mount: draft.auto_mount,
    })
}

#[derive(serde::Serialize)]
pub struct ConnectResult {
    /// 给界面提示用的挂载点写法。配置里存的是平台层认的那个形式（Windows 盘符带冒号），
    /// 界面不显示冒号；留空时这里是后端分配的那个。
    pub mountpoint: String,
    /// 配置已写入但热重载失败时的告警；成功为 None。
    pub warning: Option<String>,
}

/// 挂载点留空时由后端分配：用户不该为了「挂到哪」去学两端的路径写法。
///
/// **位置被占就报错，绝不改名。** 配置里的路径是对外承诺：别的程序按它找文件，
/// 悄悄换成 `-1` 等于把承诺改了，那边会当文件不存在。空目录可以复用——挂载本来
/// 就要建出这个目录，空壳和新建的没有区别。
#[cfg(target_os = "macos")]
fn automatic_mountpoint(share: &str, id: &str) -> Result<String, String> {
    let raw = if share.trim().is_empty() {
        id.trim()
    } else {
        share.trim()
    };
    let cleaned: String = raw
        .chars()
        .map(|ch| if matches!(ch, '/' | '\\' | ':') { '-' } else { ch })
        .collect();
    let name = cleaned.trim();
    let name = if name.is_empty() || name == "." || name == ".." {
        "share"
    } else {
        name
    };

    // 不往 /Volumes 放：那里归 root，普通进程建不了目录，挂载会卡在第一步。
    // 放在家目录下一个固定的根：用户能写、找得到，也不用记 /Volumes 的规矩。
    let base = default_root().join(name);

    // 「是不是已经被挂上了」只能问挂载表：那张表是 getfsstat 带 NOWAIT 取的，不会阻塞。
    pick_mountpoint(&base, mooring_platform_mac::mounts::read().as_deref())
}

/// 留空时挂载点的根目录。
///
/// 取不到 HOME 才退到 `/Users/Shared`：那里所有用户可写，代价是路径不像自己的。
/// 这个名字同时写进界面提示，改一处就要改另一处。
const DEFAULT_ROOT: &str = "MooringMount";

#[cfg(target_os = "macos")]
fn default_root() -> std::path::PathBuf {
    match std::env::var_os("HOME") {
        Some(home) => std::path::PathBuf::from(home).join(DEFAULT_ROOT),
        None => std::path::Path::new("/Users/Shared").join(DEFAULT_ROOT),
    }
}

/// 按挂载表与目录内容判定 `base` 能不能当挂载点。
///
/// 挂载表是 `None` 表示读不到，一律拒绝：在不知道这里有没有挂着卷的情况下去读目录，
/// 踩上死挂载会一直等在内核里，添加共享就卡住了。宁可让人自己填一个。
#[cfg(target_os = "macos")]
fn pick_mountpoint(
    base: &std::path::Path,
    entries: Option<&[mooring_core::MountEntry]>,
) -> Result<String, String> {
    let Some(entries) = entries else {
        return Err(format!(
            "读不到挂载表，没法判断 {} 有没有被占用；请在「挂载点」里自己填一个空目录",
            base.display()
        ));
    };
    if mooring_platform_mac::mounts::mount_present(entries, base) || !path_is_free(base) {
        return Err(format!(
            "{} 已经被占用，自动分配不会替你改路径。请在「挂载点」里填一个空目录，或先把它清空。",
            base.display()
        ));
    }
    Ok(base.display().to_string())
}

/// 空目录或不存在才算空着。只读目录项，不对它做 `stat`/`statfs`。
///
/// 只有挂载表确认「这里没有挂着卷」之后才允许调用：压在死挂载上的目录读起来
/// 会卡在内核里，没有超时。
#[cfg(target_os = "macos")]
fn path_is_free(path: &std::path::Path) -> bool {
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_none(),
        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
    }
}

/// 挂载点必须能建出来。这一步在写配置之前做：建不出来就报清楚，别让目标进了配置
/// 之后才以「脱缆」的形式表现出来——那会把权限问题伪装成网络问题。
#[cfg(target_os = "macos")]
fn ensure_mountpoint(path: &str) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|err| {
        format!(
            "挂载点建不出来：{path}（{err}）。/Volumes 归系统所有，普通进程写不进去；\
             留空会用 ~/MooringMount/ 下的目录。"
        )
    })
}

#[cfg(not(target_os = "macos"))]
fn ensure_mountpoint(_path: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn automatic_mountpoint(_share: &str, _id: &str) -> Result<String, String> {
    // 跳过 A/B（软驱位）与 C/D（系统盘常见位置），从 Z 往下找。
    for code in (b'E'..=b'Z').rev() {
        let letter = code as char;
        if !mooring_platform_win::connect::is_taken(letter) {
            return Ok(format!("{letter}:"));
        }
    }
    Err("没有空闲盘符了，请在「挂载点」里自己填一个".to_string())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn automatic_mountpoint(share: &str, _id: &str) -> Result<String, String> {
    Ok(format!("/mnt/{share}"))
}

/// 自动分配的路径撞上已有目标时往后加序号。
///
/// 只改**这一次要新建的**路径：配置里已经写下的路径不动；手动填的路径也不动，
/// 撞了仍然报错——那是用户明确写下来的承诺，不能替他改名。
fn free_mountpoint(base: &str, used: &[(String, String)], except_id: Option<&str>) -> String {
    #[cfg(target_os = "macos")]
    {
        let norm = |p: &str| {
            p.trim()
                .trim_end_matches(['/', '\\'])
                .to_ascii_lowercase()
        };
        let taken: Vec<String> = used
            .iter()
            .filter(|(id, _)| Some(id.as_str()) != except_id)
            .map(|(_, path)| norm(path))
            .collect();
        if !taken.iter().any(|path| path == &norm(base)) {
            return base.to_string();
        }
        for n in 2..100 {
            let candidate = format!("{}-{n}", base.trim_end_matches('/'));
            if !taken.iter().any(|path| path == &norm(&candidate)) {
                return candidate;
            }
        }
    }
    let _ = (used, except_id);
    base.to_string()
}

/// 添加共享的完整动作：先存密码，再写配置，最后热重载。
///
/// 放在阻塞线程里跑：热重载要等旧引擎的在途探针收尾，最长几秒；同步命令会把这
/// 几秒连同界面上的加载环一起冻住。返回 warning 表示配置已写入但重载失败，界面
/// 据此关掉弹窗并告警，而不是让用户再点一次、写进重复的 id。
#[tauri::command]
pub async fn connect_share(
    host: State<'_, Arc<Host>>,
    draft: DraftInput,
    password: String,
) -> Result<ConnectResult, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let mountpoint = if draft.mountpoint.trim().is_empty() {
            let base = automatic_mountpoint(&draft.share, &draft.id)?;
            free_mountpoint(&base, &crate::config_write::used_mountpoints(&host.config_path), Some(&draft.id))
        } else {
            crate::config_write::normalize_mountpoint(&draft.mountpoint)
        };
        ensure_mountpoint(&mountpoint)?;

        if !password.is_empty() {
            host.save_password(&draft.host, &draft.username, &password)?;
        } else {
            host.align_credential_user(&draft.host, &draft.username)?;
        }
        host.add_target(crate::config_write::Draft {
            id: draft.id,
            name: draft.name,
            host: draft.host,
            share: draft.share,
            mountpoint: mountpoint.clone(),
            username: draft.username,
            interval_secs: draft.interval,
            auto_mount: draft.auto_mount,
        })?;

        let mut result = ConnectResult {
            mountpoint: crate::config_write::display_mountpoint(&mountpoint),
            warning: None,
        };
        if let Err(err) = host.reload() {
            result.warning = Some(format!("配置已写入，但热重载失败：{err}"));
        }
        Ok(result)
    })
    .await
    .map_err(|err| format!("连接任务失败：{err}"))?
}

/// 编辑一条已有的连接。密码留空表示不改，不能顺手清掉。
#[tauri::command]
pub async fn update_share(
    host: State<'_, Arc<Host>>,
    draft: DraftInput,
    password: String,
) -> Result<ConnectResult, String> {
    let host = Arc::clone(host.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let mountpoint = if draft.mountpoint.trim().is_empty() {
            let base = automatic_mountpoint(&draft.share, &draft.id)?;
            free_mountpoint(&base, &crate::config_write::used_mountpoints(&host.config_path), Some(&draft.id))
        } else {
            crate::config_write::normalize_mountpoint(&draft.mountpoint)
        };
        ensure_mountpoint(&mountpoint)?;

        if !password.is_empty() {
            host.save_password(&draft.host, &draft.username, &password)?;
        } else {
            host.align_credential_user(&draft.host, &draft.username)?;
        }
        host.update_target(crate::config_write::Draft {
            id: draft.id,
            name: draft.name,
            host: draft.host,
            share: draft.share,
            mountpoint: mountpoint.clone(),
            username: draft.username,
            interval_secs: draft.interval,
            auto_mount: draft.auto_mount,
        })?;

        let mut result = ConnectResult {
            mountpoint: crate::config_write::display_mountpoint(&mountpoint),
            warning: None,
        };
        if let Err(err) = host.reload() {
            result.warning = Some(format!("配置已保存，但热重载失败：{err}"));
        }
        Ok(result)
    })
    .await
    .map_err(|err| format!("保存连接失败：{err}"))?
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

/// 拖拽排序：先按界面给的顺序写回配置，再重载引擎——快照的顺序跟着配置走，
/// 不重载的话下一轮轮询会把行按旧顺序画回去。
#[tauri::command]
pub fn reorder_targets(host: State<'_, Arc<Host>>, ids: Vec<String>) -> Result<(), String> {
    crate::config_write::reorder(&host.config_path, &ids)?;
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

/// 粘贴进来的一张图：网页拿不到路径，只能把字节（base64）交上来。
#[tauri::command]
pub fn feedback_add_attachment_bytes(
    host: State<'_, Arc<Host>>,
    name: String,
    data: String,
) -> Result<crate::feedback::Attachment, String> {
    crate::feedback::import_pasted_attachment(&host.state_dir, &name, &data)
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

/// 菜单栏面板：鼠标移开就收。只收面板，不影响主窗口与巡检。
#[tauri::command]
pub fn hide_panel(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(panel) = app.get_webview_window("panel") {
        let _ = panel.hide();
    }
}

/// 关闭按钮只收窗口，不退出进程：退出在托盘菜单里，巡检要继续跑。
#[tauri::command]
pub fn window_close(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.close();
    }
}

/// 锁屏设置对界面的答复：磁盘上设过几位，以及这一次启动要不要拦人。
#[derive(serde::Serialize)]
pub struct LockStateView {
    /// 设过的位数。`None` 表示没设过，设置页据此显示「设置密码」。
    pub length: Option<usize>,
    /// 启动时要不要停在输入框。本次运行已经解过就为 `false`：主窗口与菜单栏面板
    /// 是两个独立的前端上下文，各自启动时都会来问一遍，一边解开之后另一边不该再拦。
    pub ask: bool,
}

/// 锁屏密码设过没有、几位，以及这一次要不要拦。
#[tauri::command]
pub fn screen_lock(host: State<'_, Arc<Host>>, session: State<'_, Session>) -> LockStateView {
    let length = crate::lock::length(&host.state_dir);
    LockStateView {
        ask: length.is_some() && !session.is_open(),
        length,
    }
}

/// 有没有恢复码。旧版本的锁文件没有这一段，界面据此决定要不要显示「忘记密码」。
#[tauri::command]
pub fn screen_lock_recovery(host: State<'_, Arc<Host>>) -> bool {
    crate::lock::has_recovery(&host.state_dir)
}

/// 设锁的结果：位数，以及**只在这一次**交出去的恢复码明文。
#[derive(serde::Serialize)]
pub struct LockSetView {
    pub length: usize,
    pub recovery: String,
}

impl From<(usize, String)> for LockSetView {
    fn from((length, recovery): (usize, String)) -> Self {
        Self { length, recovery }
    }
}

/// 锁解开的广播。前端 bridge 里同名，改一处要改两处。
pub const LOCK_OPEN_EVENT: &str = "mooring-lock-open";

/// 把「这次运行已经解开」记下来，并且只在这个状态真的翻转时广播一次。
///
/// 主窗口与菜单栏面板是两个独立的前端上下文：一边解开之后，另一边还停在输密码那一屏，
/// 用户得再输一遍才看得见共享列表。广播是为了让两个窗口同时进。
fn announce_unlocked(app: &tauri::AppHandle, session: &Session) {
    use tauri::Emitter;
    if session.open() {
        let _ = app.emit(LOCK_OPEN_EVENT, ());
    }
}

/// 设锁屏密码，返回位数与新生成的恢复码。只认 4 位与 6 位，其余当场拒绝。
#[tauri::command]
pub fn set_screen_lock(
    app: tauri::AppHandle,
    host: State<'_, Arc<Host>>,
    session: State<'_, Session>,
    code: String,
) -> Result<LockSetView, String> {
    let view = crate::lock::set(&host.state_dir, &code).map(LockSetView::from)?;
    // 刚把密码定下来的人当然知道它，这一次运行不必再问一遍。
    announce_unlocked(&app, &session);
    Ok(view)
}

#[tauri::command]
pub fn check_screen_lock(
    app: tauri::AppHandle,
    host: State<'_, Arc<Host>>,
    session: State<'_, Session>,
    code: String,
) -> Result<bool, String> {
    let ok = crate::lock::verify(&host.state_dir, &code)?;
    if ok {
        announce_unlocked(&app, &session);
    }
    Ok(ok)
}

/// 用恢复码重设密码。校验与写入是同一步，前端拿不到「已验过」的中间状态。
#[tauri::command]
pub fn reset_screen_lock(
    app: tauri::AppHandle,
    host: State<'_, Arc<Host>>,
    session: State<'_, Session>,
    recovery: String,
    code: String,
) -> Result<LockSetView, String> {
    let view = crate::lock::reset_with_recovery(&host.state_dir, &recovery, &code)
        .map(LockSetView::from)?;
    announce_unlocked(&app, &session);
    Ok(view)
}

/// 把恢复码交给用户挑的位置保存。返回写入路径；取消时 `None`。
#[tauri::command]
pub fn save_recovery_file(body: String) -> Result<Option<String>, String> {
    crate::save_file::save_text("MooringRecoveryCode.txt", &body)
}

/// 取消锁屏。下次启动直接进，不再问密码。
#[tauri::command]
pub fn clear_screen_lock(
    app: tauri::AppHandle,
    host: State<'_, Arc<Host>>,
    session: State<'_, Session>,
) -> Result<(), String> {
    crate::lock::clear(&host.state_dir)?;
    // 锁文件已经删了，还停在输密码那一屏的窗口要跟着进。
    announce_unlocked(&app, &session);
    Ok(())
}


#[cfg(all(test, target_os = "macos"))]
mod mountpoint_tests {
    use super::free_mountpoint;

    fn used(id: &str, path: &str) -> (String, String) {
        (id.to_string(), path.to_string())
    }

    #[test]
    fn a_free_auto_path_is_used_as_is() {
        assert_eq!(
            free_mountpoint("/Users/x/mountmate/media", &[], None),
            "/Users/x/mountmate/media"
        );
    }

    #[test]
    fn a_taken_auto_path_gets_the_next_number() {
        let taken = vec![used("a", "/Users/x/mountmate/同步目录")];
        assert_eq!(
            free_mountpoint("/Users/x/mountmate/同步目录", &taken, Some("b")),
            "/Users/x/mountmate/同步目录-2"
        );
    }

    #[test]
    fn numbering_skips_paths_already_taken() {
        let taken = vec![
            used("a", "/Users/x/mountmate/同步目录"),
            used("b", "/Users/x/mountmate/同步目录-2"),
        ];
        assert_eq!(
            free_mountpoint("/Users/x/mountmate/同步目录", &taken, Some("c")),
            "/Users/x/mountmate/同步目录-3"
        );
    }

    #[test]
    fn editing_a_target_does_not_avoid_its_own_path() {
        let taken = vec![used("a", "/Users/x/mountmate/同步目录")];
        assert_eq!(
            free_mountpoint("/Users/x/mountmate/同步目录", &taken, Some("a")),
            "/Users/x/mountmate/同步目录"
        );
    }
}
