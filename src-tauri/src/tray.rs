//! 系统托盘：关窗后留在托盘继续后台同步，托盘菜单负责唤回主窗口、立即同步、退出。
//!
//! 轻量版没有完整版的供应商切换菜单，托盘只有三项固定动作，因此这里不用维护
//! 菜单模型，只在创建时挂一次菜单和事件处理。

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

/// 按界面语言取托盘文案：设置存在数据库里，托盘在 setup 阶段建，早于前端读设置，
/// 这里直接读一次库，拿不到就按系统语言猜。
fn tray_texts(app: &AppHandle) -> (String, String, String, String) {
    let language = app
        .try_state::<AppState>()
        .and_then(|state| crate::settings::get_settings_from_db(&state.db).ok())
        .map(|settings| settings.language)
        .unwrap_or_else(|| "zh".to_string());

    if language.starts_with("zh") {
        (
            "显示主窗口".to_string(),
            "切换桌面悬浮栏".to_string(),
            "立即同步用量".to_string(),
            "退出 CC Switch Lite".to_string(),
        )
    } else if language.starts_with("ja") {
        (
            "メインウィンドウを表示".to_string(),
            "デスクトップフローティングバーを切替".to_string(),
            "使用量を今すぐ同期".to_string(),
            "CC Switch Lite を終了".to_string(),
        )
    } else {
        (
            "Show Main Window".to_string(),
            "Toggle Desktop Float Bar".to_string(),
            "Sync Usage Now".to_string(),
            "Quit CC Switch Lite".to_string(),
        )
    }
}

/// 建托盘和固定菜单。重复调用会先移掉旧托盘，避免留两个图标。
pub fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let (show, toggle_float, sync_now, quit) = tray_texts(app);

    let show_item = MenuItem::with_id(app, MENU_SHOW, &show, true, None::<&str>)?;
    let float_item = MenuItem::with_id(
        app,
        MENU_TOGGLE_FLOAT_BAR,
        &toggle_float,
        true,
        None::<&str>,
    )?;
    let sync_item = MenuItem::with_id(app, MENU_SYNC_NOW, &sync_now, true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, &quit, true, None::<&str>)?;
    let menu: Menu<_> = MenuBuilder::new(app)
        .item(&show_item)
        .item(&float_item)
        .item(&sync_item)
        .separator()
        .item(&quit_item)
        .build()?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(TRAY_TOOLTIP)
        .menu(&menu)
        // 左键单击显示主窗口，菜单只在右键弹（下面的 on_tray_icon_event 负责左键）
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| handle_menu_event(app, &event.id.0))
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

    let _ = app.remove_tray_by_id(TRAY_ID);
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
    if window.label() == "main" && !window.is_visible().map_err(|err| err.to_string())? {
        window.destroy().map_err(|err| err.to_string())?;
        log::info!("已释放托盘中的主界面");
    }
    Ok(())
}

fn handle_menu_event(app: &AppHandle, id: &str) {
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
            let db = app
                .try_state::<AppState>()
                .map(|state| state.db.clone())
                .expect("托盘同步时 AppState 尚未注册");
            tauri::async_runtime::spawn(async move {
                // 用户明确要求同步：有扫描在跑就排在它后面，而不是静默丢掉这次点击。
                let _guard = crate::services::session_usage::session_sync_mutex()
                    .lock()
                    .await;
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    crate::services::session_usage::sync_all_unlocked(&db)
                })
                .await;
                log::info!("托盘「立即同步」完成");
            });
        }
        MENU_QUIT => {
            log::info!("托盘菜单退出应用");
            app.exit(0);
        }
        other => log::debug!("未处理的托盘菜单事件: {other}"),
    }
}
