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

/// 面板高度。弹窗定位要用它算上边缘，与 `build_windows` 里的高度保持一致。
const PANEL_HEIGHT: f64 = 560.0;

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
    let scale = panel.scale_factor().unwrap_or(1.0);
    let size = (PANEL_WIDTH * scale, PANEL_HEIGHT * scale);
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
        let origin = match rect_in_physical(rect) {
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
fn rect_in_physical(rect: Option<tauri::Rect>) -> Option<(f64, f64, f64, f64)> {
    let rect = rect?;
    match (rect.position, rect.size) {
        (tauri::Position::Physical(pos), tauri::Size::Physical(size)) => Some((
            pos.x as f64,
            pos.y as f64,
            size.width as f64,
            size.height as f64,
        )),
        (tauri::Position::Logical(pos), tauri::Size::Logical(size)) => {
            Some((pos.x, pos.y, size.width, size.height))
        }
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
