use crate::{error::AppError, settings::AppSettings, store::AppState};
use tauri::{AppHandle, Emitter, State};

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    state.settings()
}

pub(crate) fn publish(app: &AppHandle, settings: &AppSettings) {
    if let Err(error) = app.emit("settings-changed", settings) {
        log::warn!("广播设置变更失败: {error}");
    }
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: serde_json::Value,
) -> Result<AppSettings, AppError> {
    if [
        "launchOnStartup",
        "silentStartup",
        "floatBarEnabled",
        "floatBarCenterX",
    ]
    .iter()
    .any(|key| settings.get(*key).is_some())
    {
        return Err(AppError::InvalidInput(
            "请使用对应的窗口或启动项命令".into(),
        ));
    }
    let state = state.inner().clone();
    let language_changed = settings.get("language").is_some();
    let current = tauri::async_runtime::spawn_blocking(move || state.patch(&settings))
        .await
        .map_err(|e| AppError::Message(format!("保存设置任务失败: {e}")))??;
    publish(&app, &current);
    if language_changed {
        if let Err(e) = crate::tray::create_tray(&app) {
            log::warn!("刷新托盘菜单失败: {e}");
        }
    }
    Ok(current)
}

fn update_startup(
    state: &AppState,
    enabled: bool,
    silent: bool,
    status: impl FnOnce() -> Result<bool, AppError>,
    apply: impl Fn(bool, bool) -> Result<(), AppError>,
) -> Result<AppSettings, AppError> {
    let old_enabled = status()?;
    let mut restore = None;
    let result = state.patch_with(
        &serde_json::json!({"launchOnStartup":enabled,"silentStartup":silent}),
        |old| {
            // Only an explicit action may change the OS registration. Validation
            // and DB writes have already succeeded, but are still uncommitted.
            apply(enabled, silent)?;
            restore = Some(old.silent_startup);
            Ok(())
        },
    );
    if result.is_err() {
        if let Some(old_silent) = restore {
            if let Err(error) = apply(old_enabled, old_silent) {
                return Err(AppError::Message(format!(
                    "保存设置失败且启动项恢复失败: {error}"
                )));
            }
        }
    }
    result
}

#[tauri::command]
pub async fn set_auto_launch(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    silent: bool,
) -> Result<AppSettings, AppError> {
    let state = state.inner().clone();
    let current = tauri::async_runtime::spawn_blocking(move || {
        update_startup(
            &state,
            enabled,
            silent,
            crate::auto_launch::is_auto_launch_enabled,
            |enabled, silent| {
                if enabled {
                    crate::auto_launch::enable_auto_launch(silent)
                } else {
                    crate::auto_launch::disable_auto_launch()
                }
            },
        )
    })
    .await
    .map_err(|e| AppError::Message(format!("设置开机自启任务失败: {e}")))??;
    publish(&app, &current);
    Ok(current)
}

#[tauri::command]
pub async fn get_auto_launch_status() -> Result<bool, AppError> {
    tauri::async_runtime::spawn_blocking(crate::auto_launch::is_auto_launch_enabled)
        .await
        .map_err(|e| AppError::Message(format!("读取开机自启状态任务失败: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{lock_conn, Database};
    use std::sync::Arc;

    #[test]
    fn denied_or_unreadable_startup_never_saves_a_false_success() -> Result<(), AppError> {
        let state = AppState::new(Arc::new(Database::memory()?))?;
        state.patch(&serde_json::json!({"theme":"dark"}))?;
        let fail = || Err(AppError::Message("disabled".into()));
        assert!(update_startup(&state, true, true, fail, |_, _| panic!(
            "unreadable OS setting"
        ))
        .is_err());
        assert!(update_startup(
            &state,
            true,
            true,
            || Ok(false),
            |_, _| Err(AppError::Message("denied".into()))
        )
        .is_err());
        assert!(!state.settings().launch_on_startup);
        assert!(!crate::settings::get_settings_from_db(&state.db)?.launch_on_startup);
        lock_conn!(state.db.conn).execute_batch("DROP TABLE settings")?;
        assert!(update_startup(
            &state,
            true,
            true,
            || Ok(false),
            |_, _| panic!("DB failure")
        )
        .is_err());
        assert_eq!(state.settings().theme, "dark");
        Ok(())
    }
}
