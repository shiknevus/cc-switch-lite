#[cfg(all(test, target_os = "windows", target_env = "gnu"))]
#[link(name = "resource", kind = "static", modifiers = "-bundle")]
unsafe extern "C" {}

mod accounts;
pub mod auto_launch;
pub mod claude_desktop_config;
pub mod codex_config;
pub mod commands;
pub mod config;
pub mod database;
pub mod error;
pub mod float_bar;
pub mod gemini_config;
mod kimi_session;
pub mod mcode_config;
pub mod opencode_config;
pub mod pi_config;
pub mod services;
pub mod session_manager;
pub mod settings;
pub mod store;
#[cfg(test)]
mod test_support;
pub mod tray;
pub mod usage_events;

use std::sync::Arc;
use tauri::{Emitter, Manager};

use crate::database::Database;
use crate::store::AppState;

/// 剪枝和会话扫描共用同一把锁，避免一边写入历史行、一边把 30 天前的明细删掉。
async fn prune_usage_logs(db: Arc<Database>) {
    let _guard = services::session_usage::session_sync_mutex().lock().await;
    let _ = tauri::async_runtime::spawn_blocking(move || {
        match db.rollup_and_prune(database::DETAIL_RETENTION_DAYS) {
            Ok(pruned) if pruned > 0 => log::info!("历史用量日志已聚合剪枝: {pruned} 条"),
            Ok(_) => {}
            Err(error) => log::warn!("历史用量日志聚合与清理失败: {error}"),
        }
    })
    .await;
}

pub fn run() {
    let builder = tauri::Builder::default()
        // 单实例必须排在其它插件之前：第二个实例要在其余 setup 跑起来之前就被拦下
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            log::info!("检测到第二个实例，唤回已有窗口");
            tray::show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::all()
                        - tauri_plugin_window_state::StateFlags::VISIBLE,
                )
                .with_denylist(&[float_bar::FLOAT_BAR_LABEL])
                .build(),
        )
        // 拦截关闭：按设置决定隐到托盘后台常驻，还是直接退出进程
        .on_menu_event(|app, event| tray::handle_menu_event(app, &event.id.0))
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "float_bar" {
                    api.prevent_close();
                    let app = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = float_bar::toggle_float_bar(app, Some(false)).await {
                            log::warn!("关闭悬浮窗失败: {error}");
                        }
                    });
                    return;
                }

                let minimize_to_tray = window.app_handle().tray_by_id(tray::TRAY_ID).is_some()
                    && window
                        .try_state::<AppState>()
                        .is_some_and(|state| state.settings().minimize_to_tray_on_close);

                if minimize_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                    #[cfg(target_os = "windows")]
                    {
                        // 连同任务栏图标一起收掉，否则窗口隐藏了任务栏还留一个空图标
                        let _ = window.set_skip_taskbar(true);
                    }
                    let _ = window.emit_to("main", "main-window-parked", true);
                    log::info!("关闭请求已处理：隐藏到系统托盘，进程继续在后台运行");
                } else {
                    api.prevent_close();
                    log::info!("关闭请求已处理：退出应用");
                    window.app_handle().exit(0);
                }
            }
        });

    builder
        .setup(|app| {
            // 日志先落地：托盘/关窗这些后台行为的诊断全靠它，之前没注册插件，
            // 所有 log::info! 都写进了黑洞。
            {
                use tauri_plugin_log::{RotationStrategy, Target, TargetKind, TimezoneStrategy};

                let log_dir = config::get_app_config_dir().join("logs");
                if let Err(e) = std::fs::create_dir_all(&log_dir) {
                    eprintln!("创建日志目录失败: {e}");
                }
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .targets([
                            Target::new(TargetKind::Stdout),
                            Target::new(TargetKind::Folder {
                                path: log_dir,
                                file_name: Some("cc-switch-lite".into()),
                            }),
                        ])
                        .rotation_strategy(RotationStrategy::KeepSome(4))
                        .max_file_size(20 * 1024 * 1024)
                        .timezone_strategy(TimezoneStrategy::UseLocal)
                        .build(),
                )?;
                log::info!(
                    "=== CC Switch Lite v{} started ===",
                    env!("CARGO_PKG_VERSION")
                );
            }

            usage_events::init(app.handle().clone());

            let db = match Database::init() {
                Ok(db) => Arc::new(db),
                Err(error) => {
                    let message = format!("数据库初始化失败: {error}");
                    log::error!("{message}");
                    use tauri_plugin_dialog::DialogExt;
                    let _ = app
                        .dialog()
                        .message(&message)
                        .title("CC Switch Lite")
                        .blocking_show();
                    return Err(message.into());
                }
            };
            if let Err(e) = services::model_pricing::sync_local_model_pricing(&db) {
                log::warn!("读取本地价格覆盖项失败，沿用数据库价格: {e}");
            }
            let state = AppState::new(db.clone()).map_err(|error| {
                use tauri_plugin_dialog::DialogExt;
                let message = format!("读取设置失败，启动项未变更: {error}");
                app.dialog()
                    .message(&message)
                    .title("CC Switch Lite")
                    .blocking_show();
                message
            })?;
            let settings = state.settings();
            app.manage(state.clone());
            app.manage(accounts::Accounts::new(&config::get_app_config_dir()));
            let silent = settings.silent_startup && auto_launch::started_with_silent_arg();

            // 托盘要在 AppState 之后建：菜单文案按数据库里的界面语言取
            let tray_ready = tray::create_tray(app.handle())
                .map_err(|e| {
                    log::error!("创建系统托盘失败，显示主窗口: {e}");
                })
                .is_ok();

            // 初始化桌面悬浮顶栏/侧栏窗口
            if settings.float_bar_enabled {
                if let Err(e) = float_bar::create_float_bar(app.handle()) {
                    log::error!("创建悬浮条失败: {e}");
                }
            }

            if silent && tray_ready {
                log::info!("静默启动：按需创建主窗口");
            } else {
                tray::show_main_window(app.handle());
            }

            let price_db = db.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = services::model_pricing::sync_catalog(price_db, false).await {
                    log::warn!("启动定价同步失败: {e}");
                }
            });
            let startup_state = state.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(750)).await;
                if !startup_state.settings().session_auto_sync_enabled {
                    log::info!("startup session scan skipped because automatic sync is disabled");
                    return;
                }
                if services::session_usage::last_sync_completed_at().is_none() {
                    if let Err(e) = startup_state.scan().await {
                        log::warn!("启动扫描失败: {e}");
                    }
                }
            });

            // 启动后异步执行一次历史用量日志聚合与清理（30天前明细汇总进 rollups 并删除，抑制数据库无限膨胀）
            let prune_db = db.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                prune_usage_logs(prune_db).await;
            });

            let ticker_db = db.clone();
            tauri::async_runtime::spawn(async move {
                // 错过的 tick 直接丢掉。一次扫描要是超过间隔，补发会连着打多次设置查询。
                let mut interval = tokio::time::interval(std::time::Duration::from_millis(5000));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut last_sync = interval.tick().await;
                let mut last_prune = std::time::Instant::now();
                loop {
                    let scheduled = interval.tick().await;

                    // 每日在后台执行一次历史用量聚合剪枝，并和会话扫描共用同一把锁。
                    if last_prune.elapsed().as_secs() >= 86400 {
                        last_prune = std::time::Instant::now();
                        prune_usage_logs(ticker_db.clone()).await;
                    }

                    let settings = state.settings();
                    if settings.session_auto_sync_enabled {
                        let interval_ms = settings.usage_dashboard_refresh_interval_ms.max(5000);
                        if scheduled.duration_since(last_sync).as_millis() as u64 >= interval_ms {
                            last_sync = scheduled;
                            if let Err(e) = state.scan().await {
                                log::warn!("定时扫描失败: {e}");
                            }
                        }
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            accounts::auth_get_status,
            accounts::auth_start_login,
            accounts::auth_cancel_login,
            accounts::auth_open_login,
            accounts::auth_submit_code,
            accounts::auth_set_default_account,
            accounts::auth_remove_account,
            accounts::auth_save_preferences,
            accounts::auth_refresh_quota,
            accounts::auth_open_center,
            accounts::auth_take_open_request,
            commands::usage::get_usage_summary_by_app,
            commands::usage::get_usage_trends,
            commands::usage::get_usage_first_date,
            commands::usage::get_usage_filter_options,
            commands::usage::get_usage_storage_info,
            commands::usage::get_provider_stats,
            commands::usage::get_model_stats,
            commands::usage::get_request_logs,
            commands::usage::get_recent_requests,
            commands::usage::get_request_detail,
            commands::usage::get_model_pricing,
            commands::usage::update_model_pricing,
            commands::usage::reload_local_pricing,
            commands::usage::delete_model_pricing,
            commands::usage::get_models_dev_sync_config,
            commands::usage::save_models_dev_sync_config,
            commands::usage::get_models_dev_catalog,
            commands::usage::sync_models_dev_pricing,
            commands::usage::sync_session_usage,
            commands::usage::get_session_usage_last_sync,
            commands::usage::rebuild_codex_usage,
            commands::usage::rebuild_agy_usage,
            commands::settings::get_settings,
            commands::settings::save_settings,
            commands::settings::set_auto_launch,
            commands::settings::get_auto_launch_status,
            tray::release_hidden_main,
            commands::misc::open_app_config_dir,
            commands::misc::set_window_theme,
            float_bar::set_float_bar_expanded,
            float_bar::toggle_float_bar,
            float_bar::release_hidden_float,
            float_bar::open_main_window_from_float,
        ])
        .build(tauri::generate_context!())
        .expect("error while building cc-switch-lite application")
        .run(|app, event| {
            // Releasing the last WebView should leave the tray and synchronizer
            // running. Explicit Quit and restart requests carry an exit code.
            if let tauri::RunEvent::ExitRequested {
                api, code: None, ..
            } = event
            {
                if app.tray_by_id(tray::TRAY_ID).is_some() {
                    api.prevent_exit();
                }
            }
        });
}
