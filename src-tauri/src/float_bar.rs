//! 桌面悬浮顶栏/侧栏管理模块
//!
//! 负责 float_bar 独立窗口的生命周期、位置计算、贴边隐藏与悬停展开控制。
//! 默认贴顶居中常驻，未激活时仅露出一小条微光胶囊，鼠标悬停时平滑伸展为单行用量条。

use std::sync::Mutex;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, WebviewWindow};

#[cfg(target_os = "windows")]
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDBLCLK, WM_NCLBUTTONDBLCLK};

use crate::settings;
use crate::store::AppState;

pub const FLOAT_BAR_LABEL: &str = "float_bar";
pub const FLOAT_BAR_WIDTH_EXPANDED: f64 = 720.0;
pub const FLOAT_BAR_WIDTH_COLLAPSED: f64 = 92.0;
pub const FLOAT_BAR_HEIGHT_EXPANDED: f64 = 46.0;
pub const FLOAT_BAR_HEIGHT_COLLAPSED: f64 = 3.0;

// Keep the grip's anchor separate from the expanded window's clamped left edge.
#[derive(Default)]
struct BarPlacement {
    anchor: Option<f64>,
    last_left: Option<f64>,
}

static PLACEMENT: Mutex<BarPlacement> = Mutex::new(BarPlacement {
    anchor: None,
    last_left: None,
});

impl BarPlacement {
    fn align(
        &mut self,
        mode: &str,
        screen_left: f64,
        screen_width: f64,
        width: f64,
        current: Option<(f64, f64)>,
    ) -> f64 {
        // On first placement the OS reports a provisional position. Only a move
        // since our last placement indicates a drag (allow for DPI rounding).
        if let (Some(last), Some((left, size))) = (self.last_left, current) {
            if (last - left).abs() > 1.0 && size > 0.0 {
                self.anchor = Some(left + size / 2.0);
            }
        }

        let right = screen_left + screen_width;
        let edge = FLOAT_BAR_WIDTH_COLLAPSED / 2.0 + 10.0;
        let anchor = self
            .anchor
            .filter(|x| (screen_left..right).contains(x))
            .unwrap_or_else(|| match mode {
                "top_left" => screen_left + edge,
                "top_right" => right - edge,
                _ => screen_left + screen_width / 2.0,
            });
        let left = (anchor - width / 2.0).clamp(screen_left, (right - width).max(screen_left));
        self.anchor = Some(anchor);
        self.last_left = Some(left);
        left
    }
}

#[cfg(target_os = "windows")]
static APP_HANDLE: Mutex<Option<AppHandle>> = Mutex::new(None);

#[cfg(target_os = "windows")]
const FLOAT_BAR_SUBCLASS_ID: usize = 0xFB01;

#[cfg(target_os = "windows")]
unsafe extern "system" fn float_bar_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _u_id_subclass: usize,
    _dw_ref_data: usize,
) -> LRESULT {
    if msg == WM_NCLBUTTONDBLCLK || msg == WM_LBUTTONDBLCLK {
        if let Ok(guard) = APP_HANDLE.lock() {
            if let Some(app) = guard.as_ref() {
                crate::tray::show_main_window(app);
            }
        }
        return 0;
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

/// 将悬浮条对齐并根据展开状态调整窗口大小与屏幕位置
pub fn align_float_bar_to_screen(
    window: &WebviewWindow,
    position_mode: &str,
    expanded: bool,
    custom_width: Option<f64>,
) {
    let width = if expanded {
        custom_width.unwrap_or(FLOAT_BAR_WIDTH_EXPANDED)
    } else {
        FLOAT_BAR_WIDTH_COLLAPSED
    };
    let height = if expanded {
        FLOAT_BAR_HEIGHT_EXPANDED
    } else {
        FLOAT_BAR_HEIGHT_COLLAPSED
    };

    let restored = {
        let position = PLACEMENT.lock().unwrap();
        position.anchor.filter(|_| position.last_left.is_none())
    };
    let monitor = restored
        .and_then(|x| {
            window
                .available_monitors()
                .ok()?
                .into_iter()
                .find(|monitor| {
                    let area = monitor.work_area();
                    let left = f64::from(area.position.x);
                    (left..left + f64::from(area.size.width))
                        .contains(&(x * monitor.scale_factor()))
                })
        })
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let available = f64::from(area.size.width) / scale;
    let width = width.min(available);
    let current = window
        .outer_position()
        .ok()
        .zip(window.outer_size().ok())
        .map(|(pos, size)| (f64::from(pos.x) / scale, f64::from(size.width) / scale));
    let target_x = PLACEMENT.lock().unwrap().align(
        position_mode,
        f64::from(area.position.x) / scale,
        available,
        width,
        current,
    );
    let target_y = f64::from(area.position.y) / scale;

    let _ = window.set_size(LogicalSize::new(width, height));
    let _ = window.set_position(LogicalPosition::new(target_x, target_y));
    let _ = window.set_shadow(false);
}

/// 启动时初始化悬浮条窗口（默认开启显示）
pub fn setup_float_bar(app: &AppHandle) {
    let Some(window) = app.get_webview_window(FLOAT_BAR_LABEL) else {
        log::warn!("找不到 label={FLOAT_BAR_LABEL} 的窗口，跳过悬浮顶栏初始化");
        return;
    };

    let _ = window.set_decorations(false);
    let _ = window.set_shadow(false);
    let _ = window.set_always_on_top(true);
    let _ = window.set_skip_taskbar(true);

    #[cfg(target_os = "windows")]
    {
        *APP_HANDLE.lock().unwrap() = Some(app.clone());
        if let Ok(raw_hwnd) = window.hwnd() {
            let hwnd: HWND = raw_hwnd.0 as _;
            unsafe {
                SetWindowSubclass(
                    hwnd,
                    Some(float_bar_subclass_proc),
                    FLOAT_BAR_SUBCLASS_ID,
                    0,
                );
            }
        }
    }

    if let Some(state) = app.try_state::<AppState>() {
        if let Ok(Some(saved)) = state.db.get_setting("float_bar_center_x") {
            if let Ok(x) = saved.parse::<f64>() {
                PLACEMENT.lock().unwrap().anchor = Some(x);
            }
        }
    }

    let (enabled, pinned, position) = app
        .try_state::<AppState>()
        .and_then(|state| settings::get_settings_from_db(&state.db).ok())
        .map(|s| {
            (
                s.float_bar_enabled,
                s.float_bar_pinned,
                s.float_bar_position,
            )
        })
        .unwrap_or((true, false, "top_center".to_string()));

    // 默认开机及启动时悬浮条就生效并精确定位大小
    align_float_bar_to_screen(&window, &position, pinned, None);

    if enabled {
        let _ = window.show();
        let _ = window.set_always_on_top(true);
        log::info!("桌面悬浮顶栏已初始化并默认显示");
    } else {
        let _ = window.hide();
        log::info!("桌面悬浮顶栏设置关闭，保持隐藏");
    }
}

/// 前端悬停/离开时动态调整窗口大小与位置
#[tauri::command]
pub async fn set_float_bar_expanded(
    app: AppHandle,
    expanded: bool,
    pinned: Option<bool>,
    custom_width: Option<f64>,
) -> Result<(), String> {
    let Some(window) = app.get_webview_window(FLOAT_BAR_LABEL) else {
        return Err("float_bar window not found".to_string());
    };

    let (db_pinned, position) = app
        .try_state::<AppState>()
        .and_then(|state| settings::get_settings_from_db(&state.db).ok())
        .map(|s| (s.float_bar_pinned, s.float_bar_position))
        .unwrap_or((false, "top_center".to_string()));

    let is_pinned = pinned.unwrap_or(db_pinned);
    let is_expanded = is_pinned || expanded;
    align_float_bar_to_screen(&window, &position, is_expanded, custom_width);
    let _ = window.set_always_on_top(true);

    // 持久化保存当前中心点 X 坐标
    let center_x_opt = PLACEMENT.lock().unwrap().anchor;
    if let (Some(center_x), Some(state)) = (center_x_opt, app.try_state::<AppState>()) {
        let db = state.db.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(error) = db.set_setting("float_bar_center_x", &center_x.to_string()) {
                log::warn!("保存悬浮条位置失败: {error}");
            }
        });
    }

    Ok(())
}

/// 切换悬浮条可见性
#[tauri::command]
pub async fn toggle_float_bar(app: AppHandle, enabled: Option<bool>) -> Result<bool, String> {
    let Some(window) = app.get_webview_window(FLOAT_BAR_LABEL) else {
        return Err("float_bar window not found".to_string());
    };

    let db = &app.state::<AppState>().db;
    let mut current_settings = settings::get_settings_from_db(db).map_err(|e| e.to_string())?;
    let new_enabled = enabled.unwrap_or(!current_settings.float_bar_enabled);
    current_settings.float_bar_enabled = new_enabled;

    if let Err(e) = settings::save_settings_to_db(db, &current_settings) {
        log::warn!("保存悬浮条状态失败: {e}");
    }

    if new_enabled {
        align_float_bar_to_screen(
            &window,
            &current_settings.float_bar_position,
            current_settings.float_bar_pinned,
            None,
        );
        let _ = window.show();
        let _ = window.set_shadow(false);
        let _ = window.set_always_on_top(true);
        let _ = window.set_skip_taskbar(true);
    } else {
        let _ = window.hide();
    }

    let _ = app.emit("float-bar-status-changed", new_enabled);
    Ok(new_enabled)
}

/// 重新校准悬浮条位置（居中 / 靠右 / 靠左）
#[tauri::command]
pub async fn reposition_float_bar(app: AppHandle, position: Option<String>) -> Result<(), String> {
    let Some(window) = app.get_webview_window(FLOAT_BAR_LABEL) else {
        return Err("float_bar window not found".to_string());
    };

    *PLACEMENT.lock().unwrap() = BarPlacement::default();

    let pinned = app
        .try_state::<AppState>()
        .and_then(|state| settings::get_settings_from_db(&state.db).ok())
        .map(|s| s.float_bar_pinned)
        .unwrap_or(false);

    let pos = position.unwrap_or_else(|| "top_center".to_string());
    align_float_bar_to_screen(&window, &pos, pinned, None);
    Ok(())
}

/// 从悬浮条唤起主窗口
#[tauri::command]
pub async fn open_main_window_from_float(app: AppHandle) -> Result<(), String> {
    crate::tray::show_main_window(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_layout_ignores_the_os_window_position() {
        let mut bar = BarPlacement::default();
        assert_eq!(
            bar.align("top_center", 0.0, 2560.0, 720.0, Some((0.0, 92.0))),
            920.0
        );
        assert_eq!(bar.anchor, Some(1280.0));
        assert_eq!(
            bar.align("top_center", 0.0, 2560.0, 92.0, Some((920.0, 720.0))),
            1234.0
        );
    }

    #[test]
    fn expanding_at_the_edge_does_not_move_the_grip() {
        let mut bar = BarPlacement {
            anchor: Some(-90.0),
            last_left: None,
        };
        assert_eq!(
            bar.align("top_center", -2560.0, 2560.0, 720.0, Some((0.0, 92.0))),
            -720.0
        );
        assert_eq!(
            bar.align("top_center", -2560.0, 2560.0, 92.0, Some((-720.0, 720.0))),
            -136.0
        );
        assert_eq!(bar.anchor, Some(-90.0));
    }

    #[test]
    fn drag_changes_the_anchor_and_a_disconnected_monitor_falls_back_to_center() {
        let mut bar = BarPlacement {
            anchor: Some(-800.0),
            last_left: None,
        };
        assert_eq!(bar.align("top_center", 0.0, 1920.0, 92.0, None), 914.0);
        assert_eq!(
            bar.align("top_center", 0.0, 1920.0, 720.0, Some((1000.0, 92.0))),
            686.0
        );
        assert_eq!(bar.anchor, Some(1046.0));
    }
}
