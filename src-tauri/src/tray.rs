//! 系统托盘：关窗后留在托盘继续后台同步，托盘菜单负责唤回主窗口、立即同步、退出。
//!
//! 全局菜单事件在安装应用时注册一次。语言变更仅刷新托盘菜单。

use tauri::menu::{Menu, MenuBuilder, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, WebviewWindowBuilder};

use crate::store::AppState;

/// 托盘图标 id，退出/重建时按它查回同一个托盘实例。
pub const TRAY_ID: &str = "cc-switch-lite";

/// 菜单项 id。
pub const MENU_SHOW: &str = "tray_show_main";
pub const MENU_TOGGLE_FLOAT_BAR: &str = "tray_toggle_float_bar";
pub const MENU_SYNC_NOW: &str = "tray_sync_now";
pub const MENU_QUIT: &str = "tray_quit";

/// 托盘悬停提示；Windows 的提示缓冲区是 128 个 UTF-16 单元，这里的长度远够。
const TRAY_TOOLTIP: &str = "CC Switch Lite";

const TRAY_LABELS: [(&str, [&str; 4]); 4] = include!(concat!(env!("OUT_DIR"), "/tray_labels.rs"));

fn tray_texts(language: &str) -> [&'static str; 4] {
    TRAY_LABELS
        .iter()
        .find(|(lang, _)| lang.eq_ignore_ascii_case(language))
        .or_else(|| {
            TRAY_LABELS
                .iter()
                .find(|(lang, _)| language.starts_with(lang))
        })
        .unwrap_or(&TRAY_LABELS[2])
        .1
}

pub fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let language = app.state::<AppState>().settings().language;
    let [show, toggle_float, sync_now, quit] = tray_texts(&language);

    let show_item = MenuItem::with_id(app, MENU_SHOW, show, true, None::<&str>)?;
    let float_item =
        MenuItem::with_id(app, MENU_TOGGLE_FLOAT_BAR, toggle_float, true, None::<&str>)?;
    let sync_item = MenuItem::with_id(app, MENU_SYNC_NOW, sync_now, true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, quit, true, None::<&str>)?;
    let menu: Menu<_> = MenuBuilder::new(app)
        .item(&show_item)
        .item(&float_item)
        .item(&sync_item)
        .separator()
        .item(&quit_item)
        .build()?;

    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        return tray.set_menu(Some(menu));
    }

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(TRAY_TOOLTIP)
        .menu(&menu)
        // 左键单击显示主窗口，菜单只在右键弹（下面的 on_tray_icon_event 负责左键）
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::Click {
                button: tauri::tray::MouseButton::Left,
                button_state: tauri::tray::MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = tray_icon(app) {
        builder = builder.icon(icon.0).icon_as_template(icon.1);
    }

    builder.build(app)?;
    log::info!("托盘已创建");
    Ok(())
}

/// macOS 用单色模板图跟随菜单栏深浅色，其它平台用应用图标。
fn tray_icon(app: &AppHandle) -> Option<(tauri::image::Image<'static>, bool)> {
    #[cfg(target_os = "macos")]
    {
        const ICON_BYTES: &[u8] = include_bytes!("../icons/tray/macos/statusbar_template_3x.png");
        match tauri::image::Image::from_bytes(ICON_BYTES) {
            Ok(icon) => return Some((icon, true)),
            Err(err) => log::warn!("读取 macOS 托盘图标失败，退回应用图标: {err}"),
        }
    }
    let _ = app;
    app.default_window_icon()
        .map(|icon| (icon.clone().to_owned(), false))
}

/// 静默启动、退到托盘后都可以从同一份配置重建窗口。Windows 上不能在
/// 托盘 / 窗口消息回调中同步创建 WebView；并发唤回也只能建一个。
pub fn show_main_window(app: &AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static OPENING: AtomicBool = AtomicBool::new(false);
    if OPENING.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = open_main_window(&app) {
            log::error!("唤回主窗口失败: {error}");
        }
        OPENING.store(false, Ordering::Release);
    });
}

fn open_main_window(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let window = match app.get_webview_window("main") {
        Some(window) => window,
        None => {
            let config = app
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == "main")
                .ok_or("缺少主窗口配置")?;
            WebviewWindowBuilder::from_config(app, config)?.build()?
        }
    };
    #[cfg(target_os = "windows")]
    let _ = window.set_skip_taskbar(false);
    let _ = window.unminimize();
    window.show()?;
    let _ = window.set_focus();
    let _ = window.emit_to("main", "main-window-parked", false);
    log::info!("主窗口已显示");
    Ok(())
}

/// 只允许主界面释放自己。重新显示过的窗口不能被上一次关闭的计时器销毁。
#[tauri::command]
pub fn release_hidden_main(window: WebviewWindow) -> Result<(), String> {
    if window.app_handle().tray_by_id(TRAY_ID).is_some()
        && window.label() == "main"
        && !window.is_visible().map_err(|err| err.to_string())?
    {
        window.destroy().map_err(|err| err.to_string())?;
        log::info!("已释放托盘中的主界面");
    }
    Ok(())
}

pub(crate) fn handle_menu_event(app: &AppHandle, id: &str) {
    match id {
        MENU_SHOW => show_main_window(app),
        MENU_TOGGLE_FLOAT_BAR => {
            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = crate::float_bar::toggle_float_bar(app_handle, None).await {
                    log::warn!("切换悬浮条失败: {error}");
                }
            });
        }
        MENU_SYNC_NOW => {
            let Some(state) = app.try_state::<AppState>().map(|s| s.inner().clone()) else {
                return;
            };
            tauri::async_runtime::spawn(async move {
                match state.scan().await {
                    Ok(report) if report.errors.is_empty() && report.deferred_files == 0 => {
                        log::info!("托盘同步完成")
                    }
                    Ok(report) => log::warn!(
                        "托盘同步暂缓 {} 个文件，{} 个错误",
                        report.deferred_files,
                        report.errors.len()
                    ),
                    Err(error) => log::error!("托盘同步任务失败: {error}"),
                }
            });
        }
        MENU_QUIT => {
            log::info!("托盘菜单退出应用");
            app.exit(0);
        }
        other => log::debug!("未处理的托盘菜单事件: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_menu_uses_the_same_four_languages_after_repeated_switches() {
        for _ in 0..4 {
            for (lang, expected) in TRAY_LABELS {
                assert_eq!(tray_texts(lang), expected);
            }
        }
        assert_ne!(tray_texts("zh"), tray_texts("zh-TW"));
        assert_eq!(tray_texts("zh-tw"), tray_texts("zh-TW"));
        assert_eq!(tray_texts("ja-JP"), tray_texts("ja"));
        assert_eq!(tray_texts("fr"), tray_texts("en"));
    }
}
