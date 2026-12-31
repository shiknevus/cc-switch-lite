use crate::error::AppError;
use crate::services::model_pricing::{
    self, ModelPricingInfo, ModelsDevSyncConfig, ModelsDevSyncState,
};
use crate::services::usage_stats::*;
use crate::store::AppState;
use tauri::State;

async fn run_db_query<T, F>(
    db: &std::sync::Arc<crate::database::Database>,
    query: F,
) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce(&crate::database::Database) -> Result<T, AppError> + Send + 'static,
{
    let db = db.clone();
    tauri::async_runtime::spawn_blocking(move || query(&db))
        .await
        .map_err(|error| AppError::Message(format!("用量查询任务失败: {error}")))?
}

fn clamp_timestamp(ts: Option<i64>) -> Option<i64> {
    ts.map(|t| t.clamp(0, 4_102_444_800)) // 限制在 1970 至 2100 年范围内
}

#[tauri::command]
pub async fn get_usage_summary_by_app(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<UsageSummaryByApp>, AppError> {
    let start_date = clamp_timestamp(start_date);
    let end_date = clamp_timestamp(end_date);
    run_db_query(&state.usage_reader, move |db| {
        db.get_usage_summary_by_app(
            start_date,
            end_date,
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_usage_trends(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    compact: Option<bool>,
) -> Result<Vec<DailyStats>, AppError> {
    let start_date = clamp_timestamp(start_date);
    let end_date = clamp_timestamp(end_date);
    run_db_query(&state.usage_reader, move |db| {
        db.get_usage_trends(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            compact.unwrap_or(false),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_usage_first_date(
    state: State<'_, AppState>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Option<String>, AppError> {
    run_db_query(&state.usage_reader, move |db| {
        db.get_first_usage_date(
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_usage_storage_info(
    state: State<'_, AppState>,
) -> Result<crate::database::diagnostics::StorageInfo, AppError> {
    run_db_query(
        &state.usage_reader,
        crate::database::Database::usage_storage_info,
    )
    .await
}

#[tauri::command]
pub async fn get_usage_filter_options(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
) -> Result<UsageFilterOptions, AppError> {
    run_db_query(&state.usage_reader, move |db| {
        db.get_usage_filter_options(
            clamp_timestamp(start_date),
            clamp_timestamp(end_date),
            app_type.as_deref(),
            provider_name.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_provider_stats(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<ProviderStats>, AppError> {
    run_db_query(&state.usage_reader, move |db| {
        db.get_provider_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_model_stats(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<ModelStats>, AppError> {
    run_db_query(&state.usage_reader, move |db| {
        db.get_model_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_request_logs(
    state: State<'_, AppState>,
    filters: LogFilters,
    page: u32,
    page_size: u32,
) -> Result<PaginatedLogs, AppError> {
    run_db_query(&state.usage_reader, move |db| {
        db.get_request_logs(&filters, page, page_size)
    })
    .await
}

#[tauri::command]
pub async fn get_recent_requests(
    state: State<'_, AppState>,
    filters: LogFilters,
) -> Result<Vec<RequestLogDetail>, AppError> {
    run_db_query(&state.usage_reader, move |db| {
        db.get_recent_requests(&filters)
    })
    .await
}

#[tauri::command]
pub async fn get_request_detail(
    state: State<'_, AppState>,
    request_id: String,
) -> Result<Option<RequestLogDetail>, AppError> {
    run_db_query(&state.usage_reader, move |db| {
        db.get_request_detail(&request_id)
    })
    .await
}

#[tauri::command]
pub async fn get_model_pricing(
    state: State<'_, AppState>,
) -> Result<Vec<ModelPricingInfo>, AppError> {
    run_db_query(&state.usage_reader, get_model_pricing_sync).await
}

fn get_model_pricing_sync(
    db: &crate::database::Database,
) -> Result<Vec<ModelPricingInfo>, AppError> {
    let conn = crate::database::lock_conn!(db.conn);
    let mut stmt = conn.prepare(
        "SELECT model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         ORDER BY display_name",
    )?;

    let rows = stmt.query_map([], |row| {
        Ok(ModelPricingInfo {
            model_id: row.get(0)?,
            display_name: row.get(1)?,
            input_cost_per_million: row.get(2)?,
            output_cost_per_million: row.get(3)?,
            cache_read_cost_per_million: row.get(4)?,
            cache_creation_cost_per_million: row.get(5)?,
        })
    })?;

    let mut pricing = Vec::new();
    for row in rows {
        pricing.push(row?);
    }

    Ok(pricing)
}

#[tauri::command]
pub async fn update_model_pricing(
    state: State<'_, AppState>,
    model_id: String,
    display_name: String,
    input_cost: String,
    output_cost: String,
    cache_read_cost: String,
    cache_creation_cost: String,
) -> Result<(), AppError> {
    let result = run_db_query(&state.db, move |db| {
        model_pricing::update_model_pricing(
            db,
            ModelPricingInfo {
                model_id,
                display_name,
                input_cost_per_million: input_cost,
                output_cost_per_million: output_cost,
                cache_read_cost_per_million: cache_read_cost,
                cache_creation_cost_per_million: cache_creation_cost,
            },
        )
    })
    .await;
    crate::usage_events::notify_pricing_changed(true);
    result.map(|_| ())
}

#[tauri::command]
pub async fn get_models_dev_sync_config() -> Result<ModelsDevSyncState, AppError> {
    tauri::async_runtime::spawn_blocking(model_pricing::get_models_dev_sync_state)
        .await
        .map_err(|e| AppError::Message(e.to_string()))?
}

#[tauri::command]
pub async fn save_models_dev_sync_config(
    config: ModelsDevSyncConfig,
) -> Result<ModelsDevSyncState, AppError> {
    let updated = tauri::async_runtime::spawn_blocking(move || {
        model_pricing::save_models_dev_sync_config(config)?;
        model_pricing::get_models_dev_sync_state()
    })
    .await
    .map_err(|e| AppError::Message(e.to_string()))??;
    crate::usage_events::notify_pricing_changed(false);
    Ok(updated)
}

#[tauri::command]
pub async fn get_models_dev_catalog() -> Result<Vec<model_pricing::CatalogEntry>, AppError> {
    model_pricing::fetch_catalog().await
}

#[tauri::command]
pub async fn sync_models_dev_pricing(
    state: State<'_, AppState>,
) -> Result<model_pricing::SyncReport, AppError> {
    model_pricing::sync_catalog(state.db.clone(), true)
        .await?
        .ok_or_else(|| AppError::Message("Price sync skipped".into()))
}

#[tauri::command]
pub async fn reload_local_pricing(state: State<'_, AppState>) -> Result<(), AppError> {
    let result = run_db_query(&state.db, model_pricing::reload_local_pricing).await;
    crate::usage_events::notify_pricing_changed(true);
    result.map(|_| ())
}

#[tauri::command]
pub async fn delete_model_pricing(
    state: State<'_, AppState>,
    model_id: String,
) -> Result<(), AppError> {
    run_db_query(&state.db, move |db| {
        model_pricing::delete_model_pricing(db, &model_id)
    })
    .await?;
    crate::usage_events::notify_pricing_changed(true);
    Ok(())
}

#[tauri::command]
pub async fn sync_session_usage(
    state: State<'_, AppState>,
) -> Result<crate::services::session_usage::SessionSyncResult, AppError> {
    state.scan().await
}

#[tauri::command]
pub fn get_session_usage_last_sync() -> Option<crate::usage_events::SyncCounts> {
    crate::usage_events::last_scan()
}

use crate::database::rebuild::RebuildSource;
use crate::services::session_usage::SessionSyncResult;

async fn rebuild(
    state: &State<'_, AppState>,
    source: RebuildSource,
) -> Result<SessionSyncResult, AppError> {
    let guard = crate::services::session_usage::session_sync_mutex()
        .lock()
        .await;
    let result = run_db_query(&state.db, move |db| {
        let _guard = guard;
        db.rebuild_usage(source)
    })
    .await?;
    crate::usage_events::notify_log_recorded();
    Ok(result)
}

#[tauri::command]
pub async fn rebuild_codex_usage(
    state: State<'_, AppState>,
) -> Result<SessionSyncResult, AppError> {
    rebuild(&state, RebuildSource::Codex).await
}

#[tauri::command]
pub async fn rebuild_agy_usage(state: State<'_, AppState>) -> Result<SessionSyncResult, AppError> {
    rebuild(&state, RebuildSource::Agy).await
}
