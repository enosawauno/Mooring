//! 托盘壳的入口：一个常驻进程、一个托盘图标、两个窗口。
//!
//! 窗口只做两件事：读快照、发动作。真正的判断在 `mooring-core`，挂载在 `mooring-platform-*`。
//! 关窗口不是退出——菜单栏图标还在，巡检还在跑；退出只有菜单里那一条。

#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod commands;
mod config_write;
mod diagnose;
mod dto;
mod host;
mod instance;
mod login;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

use host::Host;

/// 面板宽度。与界面里的 `.panel` 同宽，改一处要改两处。
const PANEL_WIDTH: f64 = 380.0;

/// 拿单实例锁。锁文件放在状态目录里，和意图表同一处，用户找得到也清得掉。
fn single_instance() -> Option<instance::Guard> {
    let dir = std::env::var_os("MOORING_STATE_DIR")
        .map(PathBuf::from)
        .or_else(mooring_cli::default_state_dir)?;
    let _ = std::fs::create_dir_all(&dir);
    instance::acquire(&dir.join("instance.lock"))
}

fn main() {
    // 锁要在引擎之前拿：第二个实例连启动都不该启动，否则两边会互相覆盖意图表。
    let Some(_single) = single_instance() else {
        eprintln!("Mooring 已经在运行，这个实例直接退出");
        return;
    };

    tauri::Builder::default()
        .manage(Arc::new(Host::boot()))
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::act,
            commands::timeline,
            commands::diagnose,
            commands::check,
            commands::open_target,
            commands::reveal,
            commands::show_main,
            commands::login_state,
            commands::set_login,
            commands::add_target,
            commands::set_target_enabled
        ])
        .setup(|app| {
            // 只在菜单栏里待着，不进 Dock / 任务栏：挂载工具常驻，不该占一个图标位。
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            build_windows(app)?;
            build_tray(app)?;

            // 冒烟用：调试构建下指定哪个窗口亮出来，省得每次去点托盘图标。
            #[cfg(debug_assertions)]
            match std::env::var("MOORING_DEV_SHOW").as_deref() {
                Ok("main") | Ok("settings") => show_main_window(app.handle()),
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
    // 冒烟模式：面板常亮，失焦也不收，方便截图与手动点。只在调试构建里存在。
    let dev_show = cfg!(debug_assertions) && std::env::var_os("MOORING_DEV_SHOW").is_some();

    let panel = WebviewWindowBuilder::new(app, "panel", WebviewUrl::App("index.html#panel".into()))
        .title("Mooring")
        .inner_size(PANEL_WIDTH, 560.0)
        .resizable(false)
        .decorations(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible(false)
        .build()?;

    // 失焦即收起：面板是「看一眼就走」的东西，挡在别人窗口前面没有道理。
    if !dev_show {
        let hide_on_blur = panel.clone();
        panel.on_window_event(move |event| {
            if let tauri::WindowEvent::Focused(false) = event {
                let _ = hide_on_blur.hide();
            }
        });
    }

    WebviewWindowBuilder::new(app, "main", WebviewUrl::App(main_route().into()))
        .title("Mooring")
        .inner_size(940.0, 640.0)
        .min_inner_size(860.0, 560.0)
        // 两个窗口都只在托盘里报到：任务栏是留给用户自己的程序的地方，常驻的挂载工具
        // 不该占一格。托盘左键弹面板、右键出菜单，找得到入口。
        .skip_taskbar(true)
        .visible(false)
        .build()?;

    Ok(())
}

/// 主窗口落在哪一页。调试构建下可以用环境变量直接落到某一页，省得每次去点。
fn main_route() -> String {
    if cfg!(debug_assertions) && std::env::var("MOORING_DEV_SHOW").as_deref() == Ok("settings") {
        return "index.html#main/settings".to_string();
    }
    "index.html#main".to_string()
}

fn build_tray(app: &mut tauri::App) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "panel", "打开面板", true, None::<&str>)?,
            &MenuItem::with_id(app, "main", "共享与设置", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "退出 Mooring", true, None::<&str>)?,
        ],
    )?;

    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?;

    TrayIconBuilder::with_id("tray")
        .icon(icon)
        .tooltip("Mooring")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "panel" => show_panel(app, None),
            "main" => show_main_window(app),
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
                toggle_panel(tray.app_handle(), Some(rect));
            }
        })
        .build(app)?;

    Ok(())
}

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
    if let Some((x, y, width)) = rect_in_physical(rect) {
        let scale = panel.scale_factor().unwrap_or(1.0);
        let left = x + width / 2.0 - (PANEL_WIDTH * scale) / 2.0;
        let _ = panel.set_position(PhysicalPosition::new(left, y));
    }
    let _ = panel.show();
    let _ = panel.set_focus();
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
fn rect_in_physical(rect: Option<tauri::Rect>) -> Option<(f64, f64, f64)> {
    let rect = rect?;
    match (rect.position, rect.size) {
        (tauri::Position::Physical(pos), tauri::Size::Physical(size)) => {
            Some((pos.x as f64, pos.y as f64, size.width as f64))
        }
        (tauri::Position::Logical(pos), tauri::Size::Logical(size)) => {
            Some((pos.x, pos.y, size.width))
        }
        _ => None,
    }
}
