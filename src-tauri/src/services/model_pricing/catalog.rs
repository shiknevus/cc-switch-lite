//! Both the picker and the native startup job use the same validation and ranking.
use super::*;
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::{sync::Arc, time::Duration};

const URL: &str = "https://models.dev/api.json";
const MAX_BYTES: usize = 16 * 1024 * 1024;
const REFRESH_MS: i64 = 6 * 60 * 60 * 1000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    key: String,
    provider_id: String,
    provider_name: String,
    model_id: String,
    normalized_id: String,
    model_name: String,
    release_date: String,
    input: String,
    output: String,
    cache_read: Option<String>,
    cache_write: Option<String>,
    common: bool,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub imported: usize,
    pub changed: usize,
    pub conflicts: usize,
    pub incomplete: usize,
    pub unavailable: usize,
    pub protected: usize,
    pub deleted: usize,
}

#[derive(Default)]
struct Catalog {
    rows: Vec<CatalogEntry>,
    incomplete: BTreeSet<String>,
}

#[derive(Deserialize)]
struct Provider {
    name: Option<String>,
    #[serde(default)]
    models: BTreeMap<String, Model>,
}

#[derive(Deserialize)]
struct Model {
    name: Option<String>,
    status: Option<String>,
    release_date: Option<String>,
    modalities: Option<Value>,
    cost: Option<Value>,
}

fn price(cost: &Value, key: &str) -> Option<String> {
    let raw = cost.get(key)?.as_number()?.to_string();
    let value = Decimal::from_str_exact(&raw)
        .or_else(|_| Decimal::from_scientific(&raw))
        .ok()?;
    if value < Decimal::ZERO || value > Decimal::from(100_000) {
        return None;
    }
    Some(value.normalize().to_string())
}

fn is_common(provider: &str, model: &str) -> bool {
    let prefix = match provider {
        "anthropic" => "claude-",
        "openai" => {
            return ["gpt-", "o1-", "o3-", "o4-"]
                .iter()
                .any(|p| model.starts_with(p))
        }
        "google" => "gemini-",
        "xai" => "grok-",
        "deepseek" => "deepseek-",
        "alibaba" => "qwen",
        "xiaomi" => "mimo-",
        "longcat" => "longcat",
        "moonshotai" => "kimi-",
        "minimax-cn" => "minimax-m",
        "zai" => "glm-",
        _ => return false,
    };
    model.starts_with(prefix)
}

fn parse(data: &[u8]) -> Result<Catalog, AppError> {
    let providers: BTreeMap<String, Provider> =
        serde_json::from_slice(data).map_err(|e| AppError::Message(format!("models.dev: {e}")))?;
    let mut catalog = Catalog::default();
    for (id, provider) in providers {
        let provider_name = provider
            .name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| id.clone());
        for (model_id, m) in provider.models {
            let name = m
                .name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| model_id.clone());
            let search = format!("{model_id} {name}").to_lowercase();
            if m.status
                .is_some_and(|s| s.eq_ignore_ascii_case("deprecated"))
                || [
                    "audio",
                    "deprecated",
                    "embedding",
                    "image",
                    "moderation",
                    "realtime",
                    "transcribe",
                    "tts",
                    "video",
                ]
                .iter()
                .any(|x| search.contains(x))
            {
                continue;
            }
            if let Some(out) = m.modalities.as_ref().and_then(|v| v["output"].as_array()) {
                if !out.is_empty()
                    && (!out.iter().any(|v| v == "text")
                        || out
                            .iter()
                            .any(|v| matches!(v.as_str(), Some("image" | "audio" | "video"))))
                {
                    continue;
                }
            }
            let normalized_id = model_id
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .split(':')
                .next()
                .unwrap_or_default()
                .trim()
                .replace('@', "-")
                .to_lowercase()
                .trim_end_matches("[1m]")
                .trim()
                .to_owned();
            if normalized_id.is_empty() {
                continue;
            }
            let key = format!("{id}/{model_id}");
            let cost = m.cost.unwrap_or(Value::Null);
            let (Some(input), Some(output)) = (price(&cost, "input"), price(&cost, "output"))
            else {
                catalog.incomplete.insert(key);
                continue;
            };
            catalog.rows.push(CatalogEntry {
                key,
                provider_id: id.clone(),
                provider_name: provider_name.clone(),
                model_id,
                normalized_id,
                model_name: name,
                release_date: m.release_date.unwrap_or_default(),
                input,
                output,
                cache_read: price(&cost, "cache_read"),
                cache_write: price(&cost, "cache_write"),
                common: false,
            });
        }
    }
    catalog.rows.sort_by(|a, b| {
        b.release_date
            .cmp(&a.release_date)
            .then_with(|| a.key.cmp(&b.key))
    });
    let mut counts = BTreeMap::<String, usize>::new();
    for row in &mut catalog.rows {
        if is_common(&row.provider_id, &row.model_id.to_lowercase()) {
            let count = counts.entry(row.provider_id.clone()).or_default();
            row.common = *count < 6;
            *count += 1;
        }
    }
    if catalog.rows.is_empty() {
        return Err(AppError::Message(
            "models.dev returned no usable model catalog".into(),
        ));
    }
    Ok(catalog)
}

async fn download() -> Result<Catalog, AppError> {
    let error = |e: reqwest::Error| AppError::Message(format!("models.dev: {}", e.without_url()));
    let mut response = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(error)?
        .get(URL)
        .send()
        .await
        .map_err(error)?
        .error_for_status()
        .map_err(error)?;
    let too_big = || AppError::Message("models.dev response exceeds 16 MiB".into());
    if response
        .content_length()
        .is_some_and(|size| size > MAX_BYTES as u64)
    {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(error)? {
        if chunk.len() > MAX_BYTES - bytes.len() {
            return Err(too_big());
        }
        bytes.extend_from_slice(&chunk);
    }
    tauri::async_runtime::spawn_blocking(move || parse(&bytes))
        .await
        .map_err(|e| AppError::Message(e.to_string()))?
}

pub async fn fetch_catalog() -> Result<Vec<CatalogEntry>, AppError> {
    Ok(download().await?.rows)
}

fn choose<'a>(
    catalog: &'a Catalog,
    config: &ModelsDevSyncConfig,
) -> (Vec<&'a CatalogEntry>, SyncReport) {
    let mut report = SyncReport::default();
    let mut explicit = config
        .selected_model_keys
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let excluded = config
        .excluded_common_model_keys
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let mut selected = Vec::new();
    let mut common = Vec::new();
    for row in &catalog.rows {
        if explicit.remove(row.key.as_str()) {
            selected.push(row)
        } else if row.common && config.include_common_models && !excluded.contains(row.key.as_str())
        {
            common.push(row)
        }
    }
    for key in explicit {
        if catalog.incomplete.contains(key) {
            report.incomplete += 1
        } else {
            report.unavailable += 1
        }
    }
    selected.extend(common);
    let mut seen = BTreeSet::new();
    let before = selected.len();
    selected.retain(|row| seen.insert(&row.normalized_id));
    report.conflicts = before - selected.len();
    (selected, report)
}

fn due(config: &ModelsDevSyncConfig, now: i64) -> bool {
    config.auto_sync_enabled
        && config
            .last_sync_at
            .is_none_or(|ts| ts > now || now.saturating_sub(ts) >= REFRESH_MS)
}

fn apply(
    db: &Database,
    catalog: &Catalog,
    force: bool,
    now: i64,
) -> Result<Option<SyncReport>, AppError> {
    let report = {
        let _guard = file_lock()
            .lock()
            .map_err(|e| AppError::Config(e.to_string()))?;
        let before = load_or_create_file_unlocked()?;
        // Settings and manual prices may have changed during the network request.
        if !force && !due(&before.models_dev_sync, now) {
            return Ok(None);
        }
        let (selected, mut report) = choose(catalog, &before.models_dev_sync);
        let mut file = before.clone();
        let mut models = file
            .models
            .into_iter()
            .map(|m| (m.model_id.clone(), m))
            .collect::<BTreeMap<_, _>>();
        let mut conn = lock_conn!(db.conn);
        let tx = conn.transaction()?;
        for row in selected {
            let id = &row.normalized_id;
            if file.deleted_model_ids.binary_search(id).is_ok() {
                report.deleted += 1;
                continue;
            }
            if models.contains_key(id) && !file.last_imported.contains_key(id) {
                report.protected += 1;
                continue;
            }
            let (read,write)=tx.query_row(
                "SELECT cache_read_cost_per_million,cache_creation_cost_per_million FROM model_pricing WHERE model_id=?1",
                [id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))
            ).optional()?.unwrap_or_else(||("0".into(),"0".into()));
            let price = normalize_pricing(ModelPricingInfo {
                model_id: id.clone(),
                display_name: row.model_name.clone(),
                input_cost_per_million: row.input.clone(),
                output_cost_per_million: row.output.clone(),
                cache_read_cost_per_million: row.cache_read.clone().unwrap_or(read),
                cache_creation_cost_per_million: row.cache_write.clone().unwrap_or(write),
            })?;
            report.imported += 1;
            report.changed += upsert_pricing(&tx, &price)?;
            file.imported_keys.insert(id.clone(), row.key.clone());
            file.last_imported.insert(id.clone(), price.clone());
            models.insert(id.clone(), price);
        }
        file.models = models.into_values().collect();
        file.models_dev_sync.last_sync_at =
            Some(now.max(file.models_dev_sync.last_sync_at.unwrap_or_default()));
        file.models_dev_sync.last_sync_error = None;
        file.last_report = Some(report.clone());
        commit_prices(tx, &before, &file)?;
        report
    };
    if report.changed > 0 || force {
        db.backfill_missing_usage_costs().map_err(backfill_error)?;
    }
    Ok(Some(report))
}

pub async fn sync_catalog(db: Arc<Database>, force: bool) -> Result<Option<SyncReport>, AppError> {
    static JOB: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _job = JOB.lock().await;
    if !force {
        let state = tauri::async_runtime::spawn_blocking(get_models_dev_sync_state)
            .await
            .map_err(|e| AppError::Message(e.to_string()))??;
        if !due(&state.config, chrono::Utc::now().timestamp_millis()) {
            return Ok(None);
        }
    }
    let result = match download().await {
        Ok(catalog) => tauri::async_runtime::spawn_blocking(move || {
            apply(&db, &catalog, force, chrono::Utc::now().timestamp_millis())
        })
        .await
        .map_err(|e| AppError::Message(e.to_string()))?,
        Err(e) => Err(e),
    };
    if let Err(e) = &result {
        let message = e.to_string();
        if let Err(err) = tauri::async_runtime::spawn_blocking(move || record_sync_error(&message))
            .await
            .map_err(|e| AppError::Message(e.to_string()))?
        {
            log::warn!("Failed to record pricing error: {err}");
        }
    }
    if !matches!(result, Ok(None)) {
        crate::usage_events::notify_pricing_changed(
            force || result.is_err() || matches!(result,Ok(Some(ref r)) if r.changed>0),
        );
    }
    result
}

#[cfg(test)]
pub(super) fn sync_fixture(db: &Database) -> SyncReport {
    let mut config = get_models_dev_sync_state().unwrap().config;
    config.selected_model_keys = vec!["relay/custom-model".to_owned()];
    save_models_dev_sync_config(config).unwrap();
    let catalog =
        parse(br#"{"relay":{"models":{"custom-model":{"cost":{"input":1,"output":2}}}}}"#).unwrap();
    apply(db, &catalog, true, 456).unwrap().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_selection_wins_and_incomplete_prices_never_mean_free() {
        let catalog=parse(br#"{
            "openai":{"models":{"gpt-5":{"release_date":"2028-01-01","cost":{"input":1,"output":2}}}},
            "relay":{"models":{
              "vendor/gpt-5[1m]:high":{"cost":{"input":0,"output":4}},
              "partial":{"cost":{"input":3}},
              "invalid":{"cost":{"input":-1,"output":2}},
              "malformed":{"cost":{"input":"1","output":2}},
              "image":{"cost":{"input":0,"output":0}},
              "tiny":{"cost":{"input":0.0000001,"output":0}}
            }}
        }"#).unwrap();
        let mut state = ModelsDevSyncConfig {
            selected_model_keys: vec![
                "relay/vendor/gpt-5[1m]:high",
                "relay/partial",
                "relay/invalid",
                "relay/malformed",
                "relay/gone",
                "relay/tiny",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            ..Default::default()
        };
        let (picked, report) = choose(&catalog, &state);
        assert_eq!(
            (
                picked.len(),
                report.conflicts,
                report.incomplete,
                report.unavailable
            ),
            (2, 1, 3, 1)
        );
        assert_eq!(
            picked
                .iter()
                .find(|r| r.normalized_id == "gpt-5")
                .unwrap()
                .output,
            "4"
        );
        assert_eq!(
            picked
                .iter()
                .find(|r| r.normalized_id == "tiny")
                .unwrap()
                .input,
            "0.0000001"
        );
        state.excluded_common_model_keys = vec!["openai/gpt-5".into()];
        assert_eq!(choose(&catalog, &state).1.conflicts, 0);
        assert!(parse(b"{}").is_err());
        assert!(parse(br#"{"vendor":{"models":{"incomplete":{"cost":{"input":1}}}}}"#).is_err());
    }

    #[test]
    fn startup_respects_opt_in_and_six_hour_window() {
        let mut config = ModelsDevSyncConfig::default();
        assert!(!due(&config, 1));
        config.auto_sync_enabled = true;
        assert!(due(&config, 1));
        config.last_sync_at = Some(1);
        assert!(!due(&config, REFRESH_MS));
        assert!(due(&config, REFRESH_MS + 1));
    }

    #[test]
    #[serial_test::serial]
    fn latest_choice_wins_during_download_and_manual_file_edits_are_protected() {
        super::super::tests::with_test_home(|db, path| {
            let catalog =
                parse(br#"{"relay":{"models":{"custom-model":{"cost":{"input":4,"output":3}}}}}"#)
                    .unwrap();
            assert!(apply(db, &catalog, false, 10).unwrap().is_none());
            let config = ModelsDevSyncConfig {
                auto_sync_enabled: true,
                selected_model_keys: vec!["relay/custom-model".into()],
                ..Default::default()
            };
            save_models_dev_sync_config(config.clone()).unwrap();
            assert_eq!(apply(db, &catalog, false, 200).unwrap().unwrap().changed, 1);
            assert_eq!(apply(db, &catalog, true, 201).unwrap().unwrap().changed, 0);
            let imported = get_models_dev_sync_state().unwrap();
            assert_eq!(imported.imported_keys["custom-model"], "relay/custom-model");
            assert!(imported.manual_model_ids.is_empty());
            let mut file = read_file_unlocked().unwrap().unwrap();
            file.models[0].input_cost_per_million = "19".to_owned();
            fs::write(path, serde_json::to_vec_pretty(&file).unwrap()).unwrap();
            sync_local_model_pricing(db).unwrap();
            assert_eq!(
                apply(db, &catalog, true, 123).unwrap().unwrap().protected,
                1
            );
            save_models_dev_sync_config(config).unwrap();
            let latest = get_models_dev_sync_state().unwrap();
            assert_eq!(latest.config.last_sync_at, Some(201));
            assert!(latest.imported_keys.is_empty());
            assert_eq!(latest.manual_model_ids, ["custom-model"]);
            assert_eq!(
                read_file_unlocked().unwrap().unwrap().models[0].input_cost_per_million,
                "19"
            );
        });
    }
}
