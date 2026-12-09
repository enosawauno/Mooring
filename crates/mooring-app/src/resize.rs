//! 无边框窗口的边缘缩放。
//!
//! macOS 去掉了系统边框，Windows 本来也没有；两端都不能再靠系统给缩放热区。
//! 做法是记下按下时的窗口矩形，按 16 ms 轮询全局光标，算出新矩形后写回窗口；
//! 鼠标一松就退出。缩放期间窗口不抢焦点，也不改交互层。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{Manager, PhysicalPosition, PhysicalSize};

/// 与建窗时的 `min_inner_size` 保持一致，单位是逻辑像素。
const MIN_WIDTH: f64 = 980.0;
const MIN_HEIGHT: f64 = 620.0;
const POLL: Duration = Duration::from_millis(16);

static ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

impl Edge {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "n" => Self::North,
            "s" => Self::South,
            "e" => Self::East,
            "w" => Self::West,
            "ne" => Self::NorthEast,
            "nw" => Self::NorthWest,
            "se" => Self::SouthEast,
            "sw" => Self::SouthWest,
            _ => return None,
        })
    }

    fn moves_north(self) -> bool {
        matches!(self, Self::North | Self::NorthEast | Self::NorthWest)
    }

    fn moves_south(self) -> bool {
        matches!(self, Self::South | Self::SouthEast | Self::SouthWest)
    }

    fn moves_east(self) -> bool {
        matches!(self, Self::East | Self::NorthEast | Self::SouthEast)
    }

    fn moves_west(self) -> bool {
        matches!(self, Self::West | Self::NorthWest | Self::SouthWest)
    }
}

/// 由起始矩形与光标位移算出新矩形。右下角固定，左上角随边移动。
///
/// 单独拆出来是为了能测：轮询与写窗口那部分只能真机验，几何不能靠感觉。
pub fn frame(
    edge: Edge,
    start: (f64, f64, f64, f64),
    delta: (f64, f64),
    min: (f64, f64),
) -> (f64, f64, f64, f64) {
    let (x, y, width, height) = start;
    let (dx, dy) = delta;
    let (min_width, min_height) = min;

    let mut next = start;

    if edge.moves_east() {
        next.2 = (width + dx).max(min_width);
    }
    if edge.moves_west() {
        next.2 = (width - dx).max(min_width);
        next.0 = x + (width - next.2);
    }
    if edge.moves_south() {
        next.3 = (height + dy).max(min_height);
    }
    if edge.moves_north() {
        next.3 = (height - dy).max(min_height);
        next.1 = y + (height - next.3);
    }

    next
}

/// 开始一次缩放。第二次按下直接忽略，避免两个循环抢同一扇窗。
pub fn begin(app: &tauri::AppHandle, direction: &str) {
    let Some(edge) = Edge::parse(direction) else {
        return;
    };
    if ACTIVE.swap(true, Ordering::SeqCst) {
        return;
    }

    let Some(window) = app.get_webview_window("main") else {
        ACTIVE.store(false, Ordering::SeqCst);
        return;
    };
    let (Ok(origin), Ok(size), Ok(scale)) = (
        window.outer_position(),
        window.inner_size(),
        window.scale_factor(),
    ) else {
        ACTIVE.store(false, Ordering::SeqCst);
        return;
    };

    // 光标与窗口坐标都是物理像素，门限也跟着换算，否则 Retina 上最小尺寸会小一半。
    let start = (
        origin.x as f64,
        origin.y as f64,
        size.width as f64,
        size.height as f64,
    );
    let min = (MIN_WIDTH * scale, MIN_HEIGHT * scale);
    let Some(from) = window.cursor_position().ok() else {
        ACTIVE.store(false, Ordering::SeqCst);
        return;
    };

    std::thread::spawn(move || {
        loop {
            if !left_button_down() {
                break;
            }
            let Ok(at) = window.cursor_position() else {
                break;
            };
            let next = frame(edge, start, (at.x - from.x, at.y - from.y), min);
            let _ = window.set_size(PhysicalSize::new(
                next.2.round().max(1.0) as u32,
                next.3.round().max(1.0) as u32,
            ));
            let _ = window.set_position(PhysicalPosition::new(
                next.0.round() as i32,
                next.1.round() as i32,
            ));
            std::thread::sleep(POLL);
        }
        ACTIVE.store(false, Ordering::SeqCst);
    });
}

#[cfg(target_os = "macos")]
fn left_button_down() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        /// `CGEventSourceButtonState(stateID, button)`，返回 C 的 bool。
        fn CGEventSourceButtonState(state: i32, button: u32) -> u8;
    }
    // 0 = kCGEventSourceStateCombinedSessionState，0 = kCGMouseButtonLeft
    unsafe { CGEventSourceButtonState(0, 0) != 0 }
}

#[cfg(windows)]
fn left_button_down() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(vkey: i32) -> i16;
    }
    // VK_LBUTTON = 0x01，最高位为 1 表示按着。
    unsafe { GetAsyncKeyState(0x01) & 0x8000u16 as i16 != 0 }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn left_button_down() -> bool {
    false
}

// 单独放一个 `*_tests.rs`：几何必须被外部测试文件锁住，不能只留内联用例。
#[cfg(test)]
#[path = "resize_tests.rs"]
mod tests;
