//! 托盘壳的入口：一个常驻进程、一个托盘图标、两个窗口。
//!
//! 窗口只做两件事：读快照、发动作。真正的判断在 `mooring-core`，挂载在 `mooring-platform-*`。
//! 关窗口不是退出——菜单栏图标还在，巡检还在跑；退出只有菜单里那一条。

#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod commands;
mod config_write;
mod console;
mod diagnose;
mod dto;
mod feedback;
mod folder_picker;
mod host;
mod host_sessions;
mod host_util;
mod instance;
mod lock;
mod login;
mod notify;
mod reclaim;
mod resize;
mod save_file;
mod secrets;
mod sync;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

use host::Host;

/// 面板宽度。与界面里的 `.panel` 同宽，改一处要改两处。
const PANEL_WIDTH: f64 = 380.0;

/// 面板高度。弹窗定位要用它算上边缘，与 `build_windows` 里的高度保持一致。
const PANEL_HEIGHT: f64 = 560.0;

/// 状态目录。与意图表、单实例锁同一处，用户找得到也清得掉。
fn state_dir() -> PathBuf {
    mooring_cli::state_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// 第二个实例留给正在跑的那个实例的请求：把主窗口抬出来。
///
/// 单实例锁只保证「不会有两个引擎同时写意图表」，但如果第二个实例什么都不做就退出，
/// 用户点了快捷方式或安装器的「打开」会**毫无反应**——看起来就是程序坏了。留一张纸条，
/// 让已经在跑的那个把窗口抬起来，是这条路上最省事也最不容易出错的通信方式。
/// 启动时要不要亮窗。
///
/// 发布版：带 `--hidden` 才隐藏，其余按「用户点了图标」处理，直接亮主窗。
/// 调试版：一律隐藏。`cargo tauri dev` 每次文件变动都会重编并重启进程，
/// 这里跟着亮窗的话，改一行代码就弹一次窗口。要看界面用 `MOORING_DEV_SHOW`
/// 显式点名，那条路不走这个判断。
fn starts_hidden(args: impl Iterator<Item = String>, debug: bool) -> bool {
    debug || args.into_iter().any(|arg| arg == "--hidden")
}

fn show_request_path(dir: &Path) -> PathBuf {
    dir.join("show.request")
}

/// 有新请求返回 true，并把请求内容记进 `seen`。用内容而不是修改时间：
/// 文件系统的时间粒度可能是 1 秒，连续两次点击会看不出差别。
fn take_show_request(path: &Path, seen: &mut String) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    if text.is_empty() || text == *seen {
        return false;
    }
    *seen = text;
    true
}

fn write_show_request(dir: &Path) {
    let stamp = format!(
        "{} {}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(show_request_path(dir), stamp);
}

/// 每秒看一眼请求文件。轮询而不是监听：一个文件、一个线程，两端行为一致，
/// 出问题也只需要看这个文件在不在。
fn spawn_show_watcher(app: AppHandle, dir: PathBuf) {
    thread::spawn(move || {
        let path = show_request_path(&dir);
        let mut seen = std::fs::read_to_string(&path).unwrap_or_default();
        loop {
            thread::sleep(Duration::from_millis(700));
            if take_show_request(&path, &mut seen) {
                show_main_window(&app);
            }
        }
    });
}

/// 辅助进程的主体：从标准输入读四段，调 NetFS，按约定返回退出码。
///
/// 退出码：0 挂上了，3 凭据被拒，1 其它。父进程照它分类，不做文本解析。
#[cfg(target_os = "macos")]
fn smb_helper() -> i32 {
    use std::io::Read;

    let mut raw = Vec::new();
    if std::io::stdin().read_to_end(&mut raw).is_err() {
        eprintln!("辅助进程读不到标准输入");
        return 1;
    }
    let Some((url, user, password, mountpoint)) =
        mooring_platform_mac::mount::parse_payload(&raw)
    else {
        eprintln!("辅助进程收到的参数不完整");
        return 1;
    };

    match mooring_platform_mac::netfs::mount_with_credentials(
        &url,
        std::path::Path::new(&mountpoint),
        &user,
        &password,
    ) {
        mooring_platform_mac::netfs::Mounted::Ok => 0,
        mooring_platform_mac::netfs::Mounted::AuthRejected => 3,
        mooring_platform_mac::netfs::Mounted::Failed(code) => {
            eprintln!("NetFS 返回 {code}");
            1
        }
    }
}

/// 拿单实例锁。锁文件放在状态目录里，和意图表同一处，用户找得到也清得掉。
fn single_instance(dir: &Path) -> Option<instance::Guard> {
    let _ = std::fs::create_dir_all(dir);
    instance::acquire(&dir.join("instance.lock"))
}

/// 调试构建启动时留一条记录：谁、什么时候、哪个二进制。
///
/// 提交门禁据此判断「改完之后有没有重启过 dev」。只记真正拿到单实例锁的那个进程——
/// 第二个实例会立刻退出，让它改写记录等于把证据换成一次没跑完的启动。
/// 落点是源码树的 `target/tmp`，不放状态目录：这份记录属于构建，不属于用户配置。
#[cfg(debug_assertions)]
fn record_dev_session() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join("target/tmp");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let text = serde_json::json!({
        "pid": std::process::id(),
        "at": at,
        "exe": exe.display().to_string(),
    });
    let _ = std::fs::write(dir.join("dev-session.json"), format!("{text}\n"));
}

fn main() {
    // 同步引擎守护子进程：第一行读启动清单，托管 rclone 并在 stdin EOF 时回收。
    // 必须在拿锁、建窗口之前分流，否则会去抢单实例锁，还会弹出一个界面。
    if std::env::args().any(|arg| arg == "--sync-engine-guard") {
        std::process::exit(sync::guard::run_from_stdin());
    }

    // 共享扫描辅助进程：读标准输入里的主机/用户名/密码，跑 script + smbutil，
    // 只把共享名写回标准输出。必须在拿锁、建窗口之前分流。
    #[cfg(target_os = "macos")]
    if std::env::args().any(|arg| arg == mooring_platform_mac::shares::HELPER_FLAG) {
        std::process::exit(mooring_platform_mac::shares::run_helper());
    }

    // 带凭据挂载的辅助进程：平台层 spawn 的就是这个二进制，凭据从标准输入进来。
    // 必须在拿锁、建窗口之前分流，否则会去抢单实例锁，还会弹出一个界面。
    #[cfg(target_os = "macos")]
    if std::env::args().any(|arg| arg == mooring_platform_mac::mount::HELPER_FLAG) {
        std::process::exit(smb_helper());
    }

    /* 诊断用：把窗口那一份快照原样打到标准输出，然后退出。
       界面说「还没有共享」而引擎在写盘时，要分清是数据没有，还是界面没拿到——
       这一条给的就是界面此刻会拿到的东西，不必再猜。 */
    if std::env::args().any(|arg| arg == "--dump-snapshot") {
        let host = Host::boot();
        match serde_json::to_string_pretty(&host.snapshot()) {
            Ok(text) => println!("{text}"),
            Err(err) => eprintln!("快照打不出来：{err}"),
        }
        std::process::exit(0);
    }

    // 登录项带 --hidden：开机只驻留托盘。手动启动（快捷方式、安装器的「打开」）不带参数，
    // 直接把主窗口亮出来——启动一个什么都没有的进程是说不通的。
    //
    // 调试构建反过来：默认不亮窗。`cargo tauri dev` 在每次文件变动后都会重编并重启进程，
    // 若照发布版的口径「无参数就亮主窗」，改一行代码就弹一次窗口，连改几次就是连弹几次。
    // 要看界面必须显式给 MOORING_DEV_SHOW（main / settings / feedback / add / panel）。
    let hidden = starts_hidden(std::env::args(), cfg!(debug_assertions));
    let dir = state_dir();

    // 平台层要 spawn「自己」去带凭据挂载，但它不知道自己装在哪儿。由这里告诉它。
    #[cfg(target_os = "macos")]
    if let Ok(exe) = std::env::current_exe() {
        std::env::set_var("MOORING_HELPER", exe);
    }

    // 锁要在引擎之前拿：第二个实例连启动都不该启动，否则两边会互相覆盖意图表。
    let Some(single) = single_instance(&dir) else {
        // 已经在跑：把「抬窗口」的请求留给它，然后自己退出。
        if !hidden {
            write_show_request(&dir);
        }
        match instance::owner(&dir.join("instance.lock")) {
            Some(pid) => eprintln!("Mooring 已经在运行（pid {pid}），已请它把窗口抬出来"),
            None => eprintln!("Mooring 已经在运行，已请它把窗口抬出来"),
        }
        // 必须是 exit 而不是 return：return 之后仍有若干析构与运行时收尾，
        // 而窗口一旦建起来就不再有「这台机器上只有一个实例」这回事。
        std::process::exit(0);
    };
    /* 锁必须活到进程结束。flock 绑的是文件描述符，描述符一关锁就没了，
       而进程还在跑——那一刻第二个实例就能拿到锁，于是两个界面共用同一份意图表，
       其中一个还没有引擎（界面停在「还没有共享」）。等到 main 返回太侥幸：
       编译器有权提前结束它，进程被信号杀掉也不会走 Drop。 */
    std::mem::forget(single);

    // 建窗口之前再核一次归属：锁文件记的 pid 不是我们，说明锁已经丢了，
    // 这时再开一个界面就是那个「没有引擎的空窗口」。
    if let Some(pid) = instance::owner(&dir.join("instance.lock")) {
        if pid != std::process::id() {
            eprintln!("单实例锁已经不在本进程手上（现在是 pid {pid}），退出");
            std::process::exit(0);
        }
    }

    // 记录放在锁之后：到这里才确定本次启动会活下来。
    #[cfg(debug_assertions)]
    record_dev_session();

    let watcher_dir = dir.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .manage(Arc::new(Host::boot()))
        .manage(lock::Session::new())
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::window_controls,
            commands::set_window_controls,
            commands::act,
            commands::remove_target,
            commands::recheck,
            commands::timeline,
            commands::share_log,
            commands::host_sessions,
            commands::clear_host_sessions,
            commands::diagnose,
            commands::check,
            commands::scan_shares,
            commands::open_target,
            commands::open_release,
            commands::open_repo,
            commands::reveal,
            commands::show_main,
            commands::login_state,
            commands::set_login,
            commands::add_target,
            commands::connect_share,
            commands::update_share,
            commands::set_target_enabled,
            commands::reload,
            commands::reorder_targets,
            commands::set_notify,
            commands::save_password,
            commands::forget_password,
            commands::password_hosts,
            commands::feedback_load,
            commands::feedback_preview,
            commands::feedback_pick_files,
            commands::feedback_add_attachment,
            commands::feedback_add_attachment_bytes,
            commands::feedback_remove_attachment,
            commands::feedback_save_draft,
            commands::feedback_clear,
            commands::feedback_submit,
            commands::feedback_recover,
            commands::feedback_reveal,
            commands::hide_panel,
            commands::window_minimize,
            commands::window_close,
            commands::window_resize,
            commands::screen_lock,
            commands::screen_lock_recovery,
            commands::set_screen_lock,
            commands::check_screen_lock,
            commands::reset_screen_lock,
            commands::save_recovery_file,
            commands::clear_screen_lock,
            commands::sync_snapshot,
            commands::sync_detail,
            commands::sync_save,
            commands::sync_remove,
            commands::sync_reorder,
            commands::sync_trigger,
            commands::sync_confirm,
            commands::sync_recheck,
            commands::sync_scan_host_keys,
            commands::sync_confirm_host_keys,
            commands::sync_browse_dir,
            commands::sync_credential_hint,
            commands::sync_form_history,
            commands::sync_preview_excluded,
            commands::sync_preview_dismiss,
            commands::sync_browse_remote,
            commands::sync_check_connection,
            commands::sync_scan_webdav_cert,
            commands::sync_confirm_webdav_cert,
            commands::pick_sync_source_folder
        ])
        .setup(move |app| {
            // 只在菜单栏里待着，不进 Dock / 任务栏：挂载工具常驻，不该占一个图标位。
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            // 自启项的标签换过名字，老机器上那份要搬过来，否则两个入口同时存在。
            login::migrate();

            // 首次启动默认打开登录自启（之后用户关掉就不再强行打开）。
            login::ensure_default(&app.state::<Arc<Host>>().inner().state_dir);

            build_windows(app)?;
            build_tray(app)?;

            // 通知在后台线程里看状态：窗口关着也照样报掉线。
            let host = Arc::clone(app.state::<Arc<Host>>().inner());
            notify::spawn(host, app.handle().clone());

            // 同步任务的触发循环：定时/实时/目录监听在后台跑，不依赖窗口打开。
            let sync_host = Arc::clone(app.state::<Arc<Host>>().inner());
            sync_host.set_sync_resources(app.path().resource_dir().ok());
            sync_host.start_sync_worker();

            // 上次没送出去的反馈，等界面起来几秒后补传一次。失败就留着，下次启动再试。
            let recover_host = Arc::clone(app.state::<Arc<Host>>().inner());
            std::thread::spawn(move || {
                thread::sleep(Duration::from_secs(5));
                let report = recover_host.feedback_recover();
                if report.uploaded > 0 || report.failed > 0 || report.removed > 0 {
                    eprintln!(
                        "反馈补传：成功 {}，失败 {}，清理 {}",
                        report.uploaded, report.failed, report.removed
                    );
                }
            });

            #[cfg(debug_assertions)]
            if std::env::var_os("MOORING_NOTIFY_TEST").is_some() {
                notify::probe(app.handle());
            }

            if !hidden {
                // 等一拍再显示：setup 里窗口的 HWND 刚建好，这时 show() 在 Windows 上会被吞掉，
                // 结果是进程活着、窗口 vis=False——用户点了「打开」却什么都没出现。
                let handle = app.handle().clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(400));
                    show_main_window(&handle);
                });
            }
            spawn_show_watcher(app.handle().clone(), watcher_dir.clone());

            // 冒烟用：调试构建下指定哪个窗口亮出来，省得每次去点托盘图标。
            #[cfg(debug_assertions)]
            match std::env::var("MOORING_DEV_SHOW").as_deref() {
                Ok("main") | Ok("settings") | Ok("feedback") | Ok("add") => {
                    show_main_window(app.handle())
                }
                Ok("") | Err(_) => {}
                Ok(_) => show_panel(app.handle(), None),
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // 关窗口只藏起来：退出是菜单里的事，不然一关窗巡检就停了。
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("Tauri 起不来");
}

fn build_windows(app: &mut tauri::App) -> tauri::Result<()> {
    // 截屏常亮只在调试构建、且明确要求时成立。`MOORING_DEV_SHOW` 只决定亮哪个窗口，
    // 指针离开照旧收起——要验那段行为，用它唤起面板就行，不必再为它关掉收起逻辑。
    let pinned = pin_for_screenshots(
        cfg!(debug_assertions),
        std::env::var_os("MOORING_DEV_PIN").is_some(),
    );

    let panel = WebviewWindowBuilder::new(app, "panel", WebviewUrl::App("index.html#panel".into()))
        .title("Mooring")
        // 页面脚本之前写死角色：面板窗口只画紧凑面板。只靠 URL 的 hash 不够，
        // hash 一变就会把主界面渲染进 380×560 的弹层。
        .initialization_script("window.__mooringWindowStage = 'panel';")
        .inner_size(PANEL_WIDTH, 560.0)
        .resizable(false)
        .decorations(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible(false)
        .build()?;

    // 失焦即收起：面板是「看一眼就走」的东西，挡在别人窗口前面没有道理。
    if !pinned {
        let hide_on_blur = panel.clone();
        panel.on_window_event(move |event| {
            if let tauri::WindowEvent::Focused(false) = event {
                let _ = hide_on_blur.hide();
            }
        });

        // 指针离开也收起。网页层拿不到窗口外的鼠标位置，mouseleave 在 WKWebView 里
        // 又不一定派发，所以直接读全局光标，和面板矩形比对。
        let watcher = panel.clone();
        thread::spawn(move || {
            let mut presence = Presence::default();
            loop {
                thread::sleep(Duration::from_millis(120));
                if !watcher.is_visible().unwrap_or(false) {
                    presence.reset();
                    continue;
                }
                let (Ok(cursor), Ok(origin), Ok(size)) = (
                    watcher.cursor_position(),
                    watcher.outer_position(),
                    watcher.inner_size(),
                ) else {
                    continue;
                };
                let panel_rect = (
                    origin.x as f64,
                    origin.y as f64,
                    size.width as f64,
                    size.height as f64,
                );
                // 托盘图标那一片也算「没离开」：刚点开时指针还停在图标上，
                // 那一下不算走出面板，否则面板会在弹出瞬间被自己收掉。
                let anchor = PANEL_ANCHOR.lock().map(|a| *a).unwrap_or(None);
                let inside = in_rect((cursor.x, cursor.y), panel_rect)
                    || anchor.is_some_and(|a| in_rect((cursor.x, cursor.y), a));
                if presence.observe(inside) {
                    let _ = watcher.hide();
                }
            }
        });
    }

    let mut main = WebviewWindowBuilder::new(app, "main", WebviewUrl::App(main_route().into()))
        .title("Mooring")
        .initialization_script("window.__mooringWindowStage = 'main';")
        .inner_size(1280.0, 853.0)
        .min_inner_size(980.0, 620.0)
        // 布局按 1280×853 排，拉满会把卡片与图表拉伸；窗口只允许缩，不允许最大化。
        // 这一条同时挡住标题栏双击——Tauri 的双击放大最终也走 maximize。
        .maximizable(false)
        // 两个窗口都只在托盘里报到：任务栏是留给用户自己的程序的地方，常驻的挂载工具
        // 不该占一格。托盘左键弹面板、右键出菜单，找得到入口。
        .skip_taskbar(true)
        .visible(false);

    // macOS：系统窗的圆角固定 10pt，画不出 QV 的 30。这里去掉边框与系统阴影，
    // 让页面自己画 30 的圆角与红黄绿；系统阴影是矩形，留着会在圆角外露出方角。
    #[cfg(target_os = "macos")]
    {
        use tauri::window::Color;
        main = main
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .background_color(Color(0, 0, 0, 0));
    }
    // Windows：去掉系统边框，右上角的三个控制按钮由界面自绘。
    // 透明底让 CSS 的圆角真正露出来；macOS 那边由系统窗角负责。
    #[cfg(windows)]
    {
        use tauri::window::Color;
        main = main
            .decorations(false)
            .transparent(true)
            // 无边框窗口默认带 shadow；Windows 会给它画一条 1 px 白边，
            // 透明圆角外面于是露出一圈直角亮线。关掉 shadow 才能只留 CSS 圆角。
            .shadow(false)
            // 建窗口时就把 webview 的底色定成透明：页面第一帧不会先铺一层白。
            .background_color(Color(0, 0, 0, 0));
    }
    let window = main.build()?;

    // 建好之后再补一次：window 与 webview 两层都清成透明，圆角才透得出桌面。
    #[cfg(any(windows, target_os = "macos"))]
    {
        use tauri::window::Color;
        let _ = window.set_background_color(Some(Color(0, 0, 0, 0)));
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = window;

    Ok(())
}

/// 主窗口落在哪一页。调试构建下可以用环境变量直接落到某一页，省得每次去点。
fn main_route() -> String {
    if cfg!(debug_assertions) {
        match std::env::var("MOORING_DEV_SHOW").as_deref() {
            Ok("settings") => return "index.html#main/settings".to_string(),
            Ok("feedback") => return "index.html#main/feedback".to_string(),
            Ok("add") => return "index.html#main/add".to_string(),
            _ => {}
        }
    }
    "index.html#main".to_string()
}

fn build_tray(app: &mut tauri::App) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "open-main", "打开主界面", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "退出 Mooring", true, None::<&str>)?,
        ],
    )?;

    // macOS 菜单栏用 28×28 模板图（比 Wallsbian 的 30 小 2px），系统按明暗反白；
    // Windows 托盘没有模板概念，用 22×22 原色图。
    #[cfg(target_os = "macos")]
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-mac.png"))?;
    #[cfg(not(target_os = "macos"))]
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-win.png"))?;

    let tray = TrayIconBuilder::with_id("tray")
        .tooltip("Mooring")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            // 这一项说的是「打开主界面」就得打开主界面。早先接的是面板，
            // 名字和结果对不上：点下去弹出的是托盘旁那块小窗，用户要找的东西还在后面一层。
            "open-main" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                /* Windows 的托盘没有「点一下弹一块自定义面板」这个习惯：那块面板在 PC 上
                   既不是菜单也不是窗口，和系统托盘的行为对不上。左键直接开主窗口，
                   右键仍有托盘菜单（打开主界面 / 退出）。macOS 菜单栏那头保留面板。 */
                #[cfg(windows)]
                {
                    let _ = rect;
                    show_main_window(tray.app_handle());
                }
                #[cfg(not(windows))]
                toggle_panel(tray.app_handle(), Some(rect));
            }
        });

    #[cfg(target_os = "macos")]
    let tray = tray.icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let tray = tray.icon(icon);

    tray.build(app)?;

    Ok(())
}

/// 面板是否要为了截屏常亮。发布构建里没有这个分支，免得留一个能让面板不收的开关。
fn pin_for_screenshots(debug: bool, asked: bool) -> bool {
    debug && asked
}

/// 面板正下方那个托盘图标的矩形（物理坐标），面板显示时写入。
///
/// 它参与「指针还在不在」的判定：点开面板时指针停在图标上，面板却在图标下方，
/// 只比面板矩形的话，那一下就被当成离开。
static PANEL_ANCHOR: Mutex<Option<(f64, f64, f64, f64)>> = Mutex::new(None);

/// 指针是否落在矩形内。矩形是 (x, y, 宽, 高)，左闭右开。
fn in_rect(cursor: (f64, f64), rect: (f64, f64, f64, f64)) -> bool {
    cursor.0 >= rect.0
        && cursor.1 >= rect.1
        && cursor.0 < rect.0 + rect.2
        && cursor.1 < rect.1 + rect.3
}

/// 「指针还在不在面板上」的两格判定。
///
/// 进入过一次才算数：面板刚弹出、指针还在托盘图标上时，不该判成离开。
/// 离开要连续两次采样，拖过面板边缘的抖动不该把面板收掉。
#[derive(Default)]
struct Presence {
    armed: bool,
    outside: u8,
}

impl Presence {
    /// 喂一次采样，返回「现在该收起」。
    fn observe(&mut self, inside: bool) -> bool {
        if inside {
            self.armed = true;
            self.outside = 0;
            false
        } else if self.armed {
            self.outside += 1;
            if self.outside >= 2 {
                self.reset();
                true
            } else {
                false
            }
        } else {
            false
        }
    }

    fn reset(&mut self) {
        self.armed = false;
        self.outside = 0;
    }
}

/// 托盘旁那块小面板只在 macOS 用：Windows 左键直接开主窗口。
#[cfg(not(windows))]
fn toggle_panel(app: &AppHandle, rect: Option<tauri::Rect>) {
    let Some(panel) = app.get_webview_window("panel") else {
        return;
    };
    if panel.is_visible().unwrap_or(false) {
        let _ = panel.hide();
        return;
    }
    show_panel(app, rect);
}

fn show_panel(app: &AppHandle, rect: Option<tauri::Rect>) {
    let Some(panel) = app.get_webview_window("panel") else {
        return;
    };
    let scale = panel.scale_factor().unwrap_or(1.0);
    let size = (PANEL_WIDTH * scale, PANEL_HEIGHT * scale);
    let anchor = rect_in_physical(rect, scale);
    // 托盘图标的位置留给「指针离开」的判定：它在图标上时不算离开。
    if let Ok(mut slot) = PANEL_ANCHOR.lock() {
        *slot = anchor;
    }
    let work = panel.current_monitor().ok().flatten().map(|monitor| {
        let area = monitor.work_area();
        (
            area.position.x as f64,
            area.position.y as f64,
            area.size.width as f64,
            area.size.height as f64,
        )
    });

    if let Some(work) = work {
        let origin = match anchor {
            Some((x, y, w, h)) => panel_origin((x, y), (w, h), size, work),
            // 没有图标位置（键盘唤起、调试直开）时摆在工作区正中，至少不会挂到屏幕外。
            None => (
                work.0 + (work.2 - size.0) / 2.0,
                work.1 + (work.3 - size.1) / 2.0,
            ),
        };
        let _ = panel.set_position(PhysicalPosition::new(origin.0, origin.1));
    }

    let _ = panel.show();
    let _ = panel.set_focus();
}

/// 面板左上角该落在哪。
///
/// 托盘在两端的屏幕位置相反：macOS 的菜单栏在顶部，Windows 的任务栏在底部。照搬
/// 「从图标往下展开」在 Windows 上会把面板整个顶到屏幕外，只剩顶端一条压在任务栏
/// 边缘上——看起来就像赖在任务栏里。所以按图标落在上半屏还是下半屏决定向上还是向下
/// 展开，再把结果夹进工作区（工作区本身已扣掉任务栏/菜单栏）。
fn panel_origin(
    tray: (f64, f64),
    tray_size: (f64, f64),
    panel: (f64, f64),
    work: (f64, f64, f64, f64),
) -> (f64, f64) {
    let (wx, wy, ww, wh) = work;
    const GAP: f64 = 8.0;
    const MARGIN: f64 = 4.0;

    let tray_center_x = tray.0 + tray_size.0 / 2.0;
    let tray_center_y = tray.1 + tray_size.1 / 2.0;
    let expand_up = tray_center_y > wy + wh / 2.0;

    let top = if expand_up {
        tray.1 - panel.1 - GAP
    } else {
        tray.1 + tray_size.1 + GAP
    };

    // 先夹上界再夹下界：面板比工作区还大时，先夹下界会被上界那次 min 覆盖成负数。
    let left = (tray_center_x - panel.0 / 2.0)
        .min(wx + ww - panel.0 - MARGIN)
        .max(wx + MARGIN);
    let top = top
        .min(wy + wh - panel.1 - MARGIN)
        .max(wy + MARGIN);
    (left, top)
}

/// 把主窗口叫出来。面板上的「打开窗口」与托盘菜单都走这里。
pub fn show_main_window(app: &AppHandle) {
    let Some(main) = app.get_webview_window("main") else {
        return;
    };
    let _ = main.show();
    let _ = main.unminimize();
    let _ = main.set_focus();
}

/// 托盘图标在屏幕上的位置，统一换算成物理像素。
fn rect_in_physical(rect: Option<tauri::Rect>, scale: f64) -> Option<(f64, f64, f64, f64)> {
    let rect = rect?;
    match (rect.position, rect.size) {
        (tauri::Position::Physical(pos), tauri::Size::Physical(size)) => Some((
            pos.x as f64,
            pos.y as f64,
            size.width as f64,
            size.height as f64,
        )),
        // 逻辑值必须乘上缩放再和面板矩形比：Retina 上两者差一倍，
        // 托盘那一片就永远算不进去。
        (tauri::Position::Logical(pos), tauri::Size::Logical(size)) => Some((
            pos.x * scale,
            pos.y * scale,
            size.width * scale,
            size.height * scale,
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::panel_origin;

    // 一台 1080p、任务栏 40 px 的 Windows：工作区 1920×1040，图标落在工作区下方。
    const WORK_WIN: (f64, f64, f64, f64) = (0.0, 0.0, 1920.0, 1040.0);

    #[test]
    fn a_tray_at_the_bottom_puts_the_panel_above_it() {
        let tray = (1800.0, 1044.0);
        let (_, y) = panel_origin(tray, (24.0, 24.0), (380.0, 560.0), WORK_WIN);
        // 面板底边必须落在图标顶边之上：越过就是压在任务栏里。
        assert!(y + 560.0 <= tray.1, "面板底边 {} 越过了图标顶边 {}", y + 560.0, tray.1);
        assert!(y >= 0.0, "面板上边缘跑到屏幕外：{y}");
    }

    #[test]
    fn a_tray_at_the_top_puts_the_panel_below_it() {
        // 菜单栏在顶部：工作区从 y=25 开始。
        let work = (0.0, 25.0, 1440.0, 875.0);
        let tray = (1200.0, 0.0);
        let (_, y) = panel_origin(tray, (22.0, 22.0), (380.0, 560.0), work);
        assert!(y >= tray.1 + 22.0, "面板应当落在图标下方：{y}");
    }

    #[test]
    fn a_tray_at_the_right_edge_does_not_push_the_panel_off_screen() {
        let tray = (1912.0, 1044.0);
        let (x, _) = panel_origin(tray, (24.0, 24.0), (380.0, 560.0), WORK_WIN);
        assert!(x + 380.0 <= WORK_WIN.2, "面板右边越界：{}", x + 380.0);
        assert!(x >= 0.0, "面板左边越界：{x}");
    }

    #[test]
    fn a_panel_taller_than_the_work_area_still_starts_below_the_top_edge() {
        // 图标在上半屏、面板比工作区还高：上边缘要被夹住，而不是变成负数。
        let work = (0.0, 0.0, 1280.0, 400.0);
        let tray = (600.0, 0.0);
        let (_, y) = panel_origin(tray, (24.0, 24.0), (380.0, 560.0), work);
        assert!(y >= 0.0, "上边缘跑到屏幕外：{y}");
    }
}

#[cfg(test)]
mod show_request_tests {
    use super::{show_request_path, starts_hidden, take_show_request, write_show_request};

    /// 调试构建不许自己亮窗：tauri dev 每次重编都会重启进程，亮一次就弹一次。
    #[test]
    fn a_debug_build_stays_hidden_until_explicitly_asked() {
        assert!(starts_hidden(std::iter::empty(), true));
        assert!(starts_hidden(
            ["mooring-app".to_string(), "--hidden".to_string()].into_iter(),
            true
        ));
    }

    #[test]
    fn a_release_build_still_opens_unless_marked_hidden() {
        assert!(!starts_hidden(std::iter::empty(), false));
        assert!(starts_hidden(
            ["mooring-app".to_string(), "--hidden".to_string()].into_iter(),
            false
        ));
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mooring-show-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        dir
    }

    #[test]
    fn a_missing_request_does_not_raise_the_window() {
        let dir = scratch("missing");
        let mut seen = String::new();
        assert!(!take_show_request(&show_request_path(&dir), &mut seen));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_request_raises_the_window_exactly_once() {
        let dir = scratch("once");
        let path = show_request_path(&dir);
        let mut seen = String::new();

        write_show_request(&dir);
        assert!(take_show_request(&path, &mut seen), "第一次请求应当抬窗口");
        assert!(!take_show_request(&path, &mut seen), "同一个请求不该抬第二次");

        // 再点一次「打开」会写下新的内容，必须能再抬一次。
        write_show_request(&dir);
        assert!(take_show_request(&path, &mut seen), "新请求应当再抬一次");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod cursor_tests {
    use super::{in_rect, Presence};

    #[test]
    fn the_cursor_is_inside_only_within_the_panel_rect() {
        let rect = (100.0, 200.0, 380.0, 560.0);
        assert!(in_rect((100.0, 200.0), rect));
        assert!(in_rect((479.0, 759.0), rect));
        assert!(!in_rect((99.0, 300.0), rect));
        assert!(!in_rect((300.0, 760.0), rect));
        assert!(!in_rect((480.0, 300.0), rect));
    }

    #[test]
    fn a_panel_the_pointer_never_entered_stays_open() {
        let mut presence = Presence::default();
        for _ in 0..10 {
            assert!(!presence.observe(false), "从未进入过，不能收");
        }
    }

    #[test]
    fn leaving_needs_two_samples_and_a_single_jitter_does_not_close_it() {
        let mut presence = Presence::default();
        assert!(!presence.observe(true), "进入过一次");
        assert!(!presence.observe(false), "第一次离开只是采样");
        assert!(!presence.observe(true), "又回来了，计数归零");
        assert!(!presence.observe(false));
        assert!(presence.observe(false), "连续两次在外才收");
        assert!(!presence.observe(false), "收起后重置，不再重复收");
    }

    #[test]
    fn the_panel_is_pinned_only_in_debug_builds_that_ask_for_it() {
        assert!(super::pin_for_screenshots(true, true));
        assert!(!super::pin_for_screenshots(true, false));
        assert!(!super::pin_for_screenshots(false, true));
    }
}
