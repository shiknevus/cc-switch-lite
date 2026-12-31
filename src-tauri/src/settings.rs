use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::database::{lock_conn, Database};
use crate::error::AppError;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageDisplaySettings {
    pub currency: Option<String>,
    pub exchange_rates: Option<HashMap<String, f64>>,
    pub sidebar_today_items: Option<Vec<String>>,
    pub request_log_columns: Option<HashMap<String, bool>>,
    pub trend_chart_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub float_bar_center_x: Option<f64>,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_refresh_interval")]
    pub usage_dashboard_refresh_interval_ms: u64,
    #[serde(default = "default_true")]
    pub session_auto_sync_enabled: bool,
    /// 点关闭按钮时隐藏到系统托盘继续在后台同步，而不是退出进程。
    #[serde(default = "default_true")]
    pub minimize_to_tray_on_close: bool,
    /// 随系统启动自动运行。真正的启停由 `auto_launch` 模块落到系统里，这里只存意图。
    #[serde(default)]
    pub launch_on_startup: bool,
    /// 开机自启拉起来时只驻留托盘，不显示主窗口。
    #[serde(default)]
    pub silent_startup: bool,
    /// 桌面悬浮顶栏是否启用
    #[serde(default = "default_true")]
    pub float_bar_enabled: bool,
    /// 桌面悬浮顶栏是否贴边自动隐藏
    #[serde(default = "default_true")]
    pub float_bar_auto_hide: bool,
    /// 桌面悬浮顶栏位置: "top_center" | "top_right" | "top_left"
    #[serde(default = "default_float_bar_position")]
    pub float_bar_position: String,
    /// 桌面悬浮顶栏是否钉住（固定展开不自动收起）
    #[serde(default)]
    pub float_bar_pinned: bool,
    pub usage_display: Option<UsageDisplaySettings>,
}

fn default_float_bar_position() -> String {
    "top_center".to_string()
}

fn default_language() -> String {
    "zh".to_string()
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_refresh_interval() -> u64 {
    60000
}

fn default_true() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            revision: 0,
            float_bar_center_x: None,
            language: default_language(),
            theme: default_theme(),
            usage_dashboard_refresh_interval_ms: default_refresh_interval(),
            session_auto_sync_enabled: true,
            minimize_to_tray_on_close: true,
            launch_on_startup: false,
            silent_startup: false,
            float_bar_enabled: true,
            float_bar_auto_hide: true,
            float_bar_position: default_float_bar_position(),
            float_bar_pinned: false,
            usage_display: Some(UsageDisplaySettings {
                currency: Some("USD".to_string()),
                exchange_rates: None,
                sidebar_today_items: None,
                request_log_columns: None,
                trend_chart_type: Some("tokens".to_string()),
            }),
        }
    }
}

fn parse_stored_bool(value: &str, default: bool) -> bool {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => true,
        "false" | "0" | "no" => false,
        _ => default,
    }
}

pub fn get_settings_from_db(db: &Database) -> Result<AppSettings, AppError> {
    read_settings(&lock_conn!(db.conn))
}

fn read_settings(conn: &rusqlite::Connection) -> Result<AppSettings, AppError> {
    let mut settings = AppSettings::default();
    let map = conn
        .prepare(
            "SELECT key,value FROM settings WHERE value IS NOT NULL AND key IN (
        'language','theme','usage_dashboard_refresh_interval_ms','session_auto_sync_enabled',
        'launch_on_startup','minimize_to_tray_on_close','silent_startup','float_bar_enabled',
        'float_bar_auto_hide','float_bar_center_x','float_bar_position','float_bar_pinned',
        'usage_display','settings_revision')",
        )?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<HashMap<_, _>, _>>()?;
    settings.revision = map
        .get("settings_revision")
        .and_then(|s| s.parse().ok())
        .unwrap_or_default();
    settings.float_bar_center_x = map
        .get("float_bar_center_x")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite());

    if let Some(lang) = map.get("language") {
        settings.language = lang.clone();
    }
    if let Some(theme) = map.get("theme") {
        settings.theme = theme.clone();
    }
    if let Some(interval) = map.get("usage_dashboard_refresh_interval_ms") {
        if let Ok(val) = interval.parse::<u64>() {
            settings.usage_dashboard_refresh_interval_ms = val;
        }
    }
    if let Some(auto_sync) = map.get("session_auto_sync_enabled") {
        settings.session_auto_sync_enabled = parse_stored_bool(auto_sync, true);
    }
    if let Some(minimize) = map.get("minimize_to_tray_on_close") {
        settings.minimize_to_tray_on_close = parse_stored_bool(minimize, true);
    }
    if let Some(launch) = map.get("launch_on_startup") {
        settings.launch_on_startup = parse_stored_bool(launch, false);
    }
    if let Some(silent) = map.get("silent_startup") {
        settings.silent_startup = parse_stored_bool(silent, false);
    }
    if let Some(enabled) = map.get("float_bar_enabled") {
        settings.float_bar_enabled = parse_stored_bool(enabled, true);
    }
    if let Some(auto_hide) = map.get("float_bar_auto_hide") {
        settings.float_bar_auto_hide = parse_stored_bool(auto_hide, true);
    }
    if let Some(pos) = map.get("float_bar_position") {
        settings.float_bar_position = pos.clone();
    }
    if let Some(pinned) = map.get("float_bar_pinned") {
        settings.float_bar_pinned = parse_stored_bool(pinned, false);
    }
    if let Some(display_json) = map.get("usage_display") {
        if let Ok(display) = serde_json::from_str::<UsageDisplaySettings>(display_json) {
            settings.usage_display = Some(display);
        }
    }

    Ok(settings)
}

fn merge_fields(current: &mut serde_json::Value, patch: &serde_json::Value) {
    if patch.as_object().is_some_and(|v| v.is_empty()) {
        *current = patch.clone();
        return;
    }
    if let (Some(object), Some(changes)) = (current.as_object_mut(), patch.as_object()) {
        for (name, value) in changes {
            merge_fields(object.entry(name).or_insert(serde_json::Value::Null), value);
        }
    } else {
        *current = patch.clone();
    }
}

fn db_key(field: &str) -> Option<&'static str> {
    Some(match field {
        "language" => "language",
        "theme" => "theme",
        "usageDisplay" => "usage_display",
        "usageDashboardRefreshIntervalMs" => "usage_dashboard_refresh_interval_ms",
        "sessionAutoSyncEnabled" => "session_auto_sync_enabled",
        "minimizeToTrayOnClose" => "minimize_to_tray_on_close",
        "launchOnStartup" => "launch_on_startup",
        "silentStartup" => "silent_startup",
        "floatBarEnabled" => "float_bar_enabled",
        "floatBarAutoHide" => "float_bar_auto_hide",
        "floatBarPosition" => "float_bar_position",
        "floatBarPinned" => "float_bar_pinned",
        "floatBarCenterX" => "float_bar_center_x",
        _ => return None,
    })
}

/// Merge only submitted fields against the latest committed settings. A
/// concurrent change of the same field follows SQLite's commit order.
pub(crate) fn patch_settings(
    db: &Database,
    patch: &serde_json::Value,
    before_commit: impl FnOnce(&AppSettings) -> Result<(), AppError>,
) -> Result<AppSettings, AppError> {
    let fields = patch
        .as_object()
        .ok_or_else(|| AppError::InvalidInput("设置必须是对象".into()))?;
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let previous = read_settings(&tx)?;
    let mut merged =
        serde_json::to_value(&previous).map_err(|source| AppError::JsonSerialize { source })?;
    merge_fields(&mut merged, patch);
    let mut current: AppSettings = serde_json::from_value(merged)
        .map_err(|e| AppError::InvalidInput(format!("设置类型无效: {e}")))?;
    current.revision = previous.revision.saturating_add(1);
    let validated =
        serde_json::to_value(&current).map_err(|source| AppError::JsonSerialize { source })?;
    let write = |key: &str, value: &str| -> Result<(), AppError> {
        tx.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value IS NOT excluded.value",
            [key, value],
        )?;
        Ok(())
    };
    for field in fields.keys() {
        let key =
            db_key(field).ok_or_else(|| AppError::InvalidInput(format!("未知设置字段 {field}")))?;
        let value = &validated[field];
        if value.is_null() {
            tx.execute("DELETE FROM settings WHERE key=?1", [key])?;
        } else if let Some(text) = value.as_str() {
            write(key, text)?;
        } else {
            write(key, &value.to_string())?;
        }
    }
    write("settings_revision", &current.revision.to_string())?;
    before_commit(&previous)?;
    tx.commit()?;
    Ok(current)
}

#[cfg(test)]
fn save_settings_to_db(db: &Database, settings: &AppSettings) -> Result<(), AppError> {
    let mut patch = serde_json::to_value(settings).unwrap();
    patch.as_object_mut().unwrap().remove("revision");
    patch_settings(db, &patch, |_| Ok(()))?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::database::Database;

    /// 没存过的旧库要按「关窗隐到托盘」处理：这是新加的默认行为，缺了它会退回直接退出进程。
    #[test]
    fn minimize_to_tray_defaults_on_for_existing_db() {
        let db = Database::memory().expect("内存库");
        assert!(
            get_settings_from_db(&db)
                .expect("读取设置")
                .minimize_to_tray_on_close
        );
    }

    /// 开关关掉后要能存下来、读回来，否则用户取消勾选后关窗仍然不退出。
    #[test]
    fn minimize_to_tray_round_trips_through_db() {
        let db = Database::memory().expect("内存库");

        let mut settings = AppSettings::default();
        settings.minimize_to_tray_on_close = false;
        save_settings_to_db(&db, &settings).expect("保存设置");
        assert!(
            !get_settings_from_db(&db)
                .expect("读取设置")
                .minimize_to_tray_on_close
        );

        settings.minimize_to_tray_on_close = true;
        save_settings_to_db(&db, &settings).expect("保存设置");
        assert!(
            get_settings_from_db(&db)
                .expect("读取设置")
                .minimize_to_tray_on_close
        );
    }

    /// 前端传 camelCase、库里存 "true"/"false" 字符串，两边都要认。
    #[test]
    fn minimize_to_tray_reads_camel_case_json_and_stored_string() {
        let db = Database::memory().expect("内存库");
        db.set_setting("minimize_to_tray_on_close", "false")
            .expect("写设置");
        assert!(
            !get_settings_from_db(&db)
                .expect("读取设置")
                .minimize_to_tray_on_close
        );

        let parsed: AppSettings =
            serde_json::from_str(r#"{"minimizeToTrayOnClose":false}"#).expect("解析设置");
        assert!(!parsed.minimize_to_tray_on_close);
    }

    /// 开机自启与静默启动默认都不开：默认帮着登记启动项是越权，用户没点过就不该有。
    #[test]
    fn auto_launch_defaults_off() {
        let db = Database::memory().expect("内存库");
        let settings = get_settings_from_db(&db).expect("读取设置");
        assert!(!settings.launch_on_startup);
        assert!(!settings.silent_startup);
    }

    /// 两个新开关都要能存下来读回来，否则重启后开机自启/静默会丢。
    #[test]
    fn auto_launch_round_trips_through_db() {
        let db = Database::memory().expect("内存库");

        let mut settings = AppSettings::default();
        settings.launch_on_startup = true;
        settings.silent_startup = true;
        save_settings_to_db(&db, &settings).expect("保存设置");

        let loaded = get_settings_from_db(&db).expect("读取设置");
        assert!(loaded.launch_on_startup);
        assert!(loaded.silent_startup);

        settings.launch_on_startup = false;
        settings.silent_startup = false;
        save_settings_to_db(&db, &settings).expect("保存设置");

        let loaded = get_settings_from_db(&db).expect("读取设置");
        assert!(!loaded.launch_on_startup);
        assert!(!loaded.silent_startup);
    }

    #[test]
    fn stored_bool_accepts_zero_and_ignores_unknown_text() {
        let db = Database::memory().expect("内存库");
        db.set_setting("launch_on_startup", "0").expect("写设置");
        db.set_setting("silent_startup", "maybe").expect("写设置");
        let settings = get_settings_from_db(&db).expect("读取设置");
        assert!(!settings.launch_on_startup);
        assert!(!settings.silent_startup);
    }
}

#[cfg(test)]
mod patch_tests {
    use super::*;
    use crate::store::AppState;
    use serde_json::json;
    use std::sync::Arc;
    #[test]
    fn interleaved_windows_only_update_submitted_fields() -> Result<(), AppError> {
        let state = AppState::new(Arc::new(Database::memory()?))?;
        let second = state.clone();
        state.patch(&json!({"language":"zh-TW","theme":"dark","sessionAutoSyncEnabled":false,"usageDisplay":{"currency":"CNY","exchangeRates":{"CNY":7.1}}}))?;
        second.patch(&json!({"floatBarPinned":true,"floatBarPosition":"top_left","floatBarCenterX":523.5,"usageDisplay":{"trendChartType":"cost"}}))?;
        state.patch(&json!({"theme":"light","usageDisplay":{"exchangeRates":{"JPY":158.2}}}))?;
        let settings = get_settings_from_db(&state.db)?;
        assert_eq!(settings.revision, 3);
        assert_eq!(settings.theme, "light");
        assert_eq!(second.settings().language, "zh-TW");
        assert!(!settings.session_auto_sync_enabled);
        assert!(settings.float_bar_pinned);
        assert_eq!(settings.float_bar_position, "top_left");
        assert_eq!(settings.float_bar_center_x, Some(523.5));
        let display = settings.usage_display.unwrap();
        assert_eq!(display.currency.as_deref(), Some("CNY"));
        assert_eq!(display.exchange_rates.unwrap().len(), 2);
        assert_eq!(display.trend_chart_type.as_deref(), Some("cost"));
        assert!(state.patch(&json!({"theme":"dark","bad":0})).is_err());
        assert_eq!(state.settings().revision, 3);
        assert_eq!(get_settings_from_db(&state.db)?.theme, "light");
        Ok(())
    }
    #[test]
    fn nullable_unrelated_values_and_busy_usage_writer_do_not_block_ui_reads(
    ) -> Result<(), AppError> {
        let db = Arc::new(Database::memory()?);
        lock_conn!(db.conn).execute_batch(
            "INSERT INTO settings VALUES('other',NULL),('minimize_to_tray_on_close','false')",
        )?;
        let state = AppState::new(db.clone())?;
        let _guard = lock_conn!(db.conn);
        assert!(!state.settings().minimize_to_tray_on_close);
        Ok(())
    }
}
