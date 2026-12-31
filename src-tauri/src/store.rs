use crate::services::session_usage::{self, SessionSyncResult};
use crate::{
    database::Database,
    error::AppError,
    settings::{self, AppSettings},
};
use std::sync::{Arc, Mutex, RwLock, Weak};

type Scan = tokio::sync::OnceCell<Result<SessionSyncResult, String>>;

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub(crate) usage_reader: Arc<Database>,
    settings: Arc<RwLock<AppSettings>>,
    // Serialize commits and publication, never block a snapshot read on SQLite.
    settings_writer: Arc<Mutex<()>>,
    active_scan: Arc<Mutex<Weak<Scan>>>,
}

impl AppState {
    pub fn new(db: Arc<Database>) -> Result<Self, AppError> {
        let settings = settings::get_settings_from_db(&db)?;
        let usage_reader = match db.open_usage_reader() {
            Ok(Some(reader)) => Arc::new(reader),
            Ok(None) => db.clone(),
            Err(error) => {
                log::warn!("无法创建只读统计连接，沿用主连接: {error}");
                db.clone()
            }
        };
        Ok(Self {
            usage_reader,
            db,
            settings: Arc::new(RwLock::new(settings)),
            settings_writer: Default::default(),
            active_scan: Default::default(),
        })
    }

    // Join the current scan across dashboard, tray, float bar and timer.
    // A finished scan is never reused, including on an immediate error retry.
    fn scan_slot(&self) -> Arc<Scan> {
        let mut slot = self.active_scan.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(running) = slot.upgrade().filter(|scan| !scan.initialized()) {
            return running;
        }
        let running = Arc::new(Scan::new());
        *slot = Arc::downgrade(&running);
        running
    }

    pub(crate) async fn scan(&self) -> Result<SessionSyncResult, AppError> {
        let slot = self.scan_slot();
        let result = slot
            .get_or_init(|| async {
                let db = self.db.clone();
                let guard = session_usage::session_sync_mutex().lock().await;
                tauri::async_runtime::spawn_blocking(move || {
                    // Hold the lock until the actual worker exits, even when the
                    // requesting WebView closes during an import.
                    let _guard = guard;
                    session_usage::sync_all_unlocked(&db)
                })
                .await
                .map_err(|e| format!("会话用量同步任务失败: {e}"))
            })
            .await;
        result.clone().map_err(AppError::Message)
    }

    pub fn settings(&self) -> AppSettings {
        self.settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn patch(&self, patch: &serde_json::Value) -> Result<AppSettings, AppError> {
        self.patch_with(patch, |_| Ok(()))
    }

    pub(crate) fn patch_with(
        &self,
        patch: &serde_json::Value,
        apply: impl FnOnce(&AppSettings) -> Result<(), AppError>,
    ) -> Result<AppSettings, AppError> {
        let _guard = self.settings_writer.lock()?;
        let current = settings::patch_settings(&self.db, patch, apply)?;
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = current.clone();
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::lock_conn;
    use std::{sync::Barrier, time::Instant};

    #[tokio::test]
    async fn simultaneous_scan_requests_share_one_attempt_but_errors_are_retryable(
    ) -> Result<(), AppError> {
        let state = AppState::new(Arc::new(Database::memory()?))?;
        let invoke = std::sync::atomic::AtomicUsize::new(0);
        let attempt = || async {
            invoke.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::task::yield_now().await;
            Err("simulated read failure".to_owned())
        };
        let a = state.scan_slot();
        let b = state.clone().scan_slot();
        let c = state.scan_slot();
        let (main, bar, tray) = tokio::join!(
            a.get_or_init(attempt),
            b.get_or_init(attempt),
            c.get_or_init(attempt)
        );
        assert!(main.is_err() && bar.is_err() && tray.is_err());
        assert_eq!(invoke.load(std::sync::atomic::Ordering::SeqCst), 1);
        let retry = state.scan_slot();
        assert!(!Arc::ptr_eq(&a, &retry));
        assert!(retry
            .get_or_init(|| async { Ok(Default::default()) })
            .await
            .is_ok());
        Ok(())
    }

    /// Also usable as a reproducible contention profile with CC_LITE_PROFILE_ROWS.
    /// The normal suite runs a small in-memory fixture with no wall-clock thresholds.
    #[test]
    fn settings_snapshot_during_import_and_statistics() -> Result<(), AppError> {
        let rows = std::env::var("CC_LITE_PROFILE_ROWS")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(256)
            .clamp(1, 250_000);
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(if std::env::var_os("CC_LITE_PROFILE_ROWS").is_some() {
            Database::open_lite(&dir.path().join("lite"), &dir.path().join("full"))?
        } else {
            Database::memory()?
        });
        let state = AppState::new(db.clone())?;
        let reader = if std::env::var_os("CC_LITE_PROFILE_SINGLE").is_some() {
            &db
        } else {
            &state.usage_reader
        };
        println!("independent reader: {}", !Arc::ptr_eq(reader, &db));
        state.patch(&serde_json::json!({"theme":"dark","minimizeToTrayOnClose":true,"floatBarCenterX":425.0}))?;
        let ready = Barrier::new(2);
        let mut close = Vec::new();
        let mut expand = Vec::new();
        let mut snapshot = Vec::new();
        std::thread::scope(|scope| -> Result<(), AppError> {
            let writer=scope.spawn(||->Result<(),AppError>{
                let started=Instant::now();
                for start in (0..rows).step_by(256){
                    let mut conn=lock_conn!(db.conn);
                    if start==0 { ready.wait(); }
                    let tx=conn.transaction()?;
                    tx.prepare_cached("WITH RECURSIVE entries(i) AS (VALUES (?1) UNION ALL SELECT i+1 FROM entries WHERE i+1<?2)
                        INSERT INTO proxy_request_logs(request_id,provider_id,app_type,model,request_model,input_tokens,
                        output_tokens,cache_read_tokens,cache_creation_tokens,total_cost_usd,latency_ms,
                        first_token_ms,status_code,created_at,data_source,session_id,is_streaming)
                        SELECT 's:'||i,'provider-'||(i%17),'claude','claude-sonnet-4-6','claude-sonnet-4-6',
                        100+i,300,4,2,CASE WHEN i%20=0 THEN '0' ELSE '0.01' END,2050,50,200,
                        1700000000+i,CASE WHEN i%2=0 THEN 'session_log' ELSE 'proxy' END,'sid:'||i,1 FROM entries")?
                      .execute(rusqlite::params![start,(start+256).min(rows)])?;
                    tx.commit()?;
                }
                println!("import {rows} rows {:?}",started.elapsed());
                Ok(())
            });
            ready.wait();
            let pricing = scope.spawn(|| db.backfill_missing_usage_costs());
            let stats = scope.spawn(|| reader.get_model_stats(None, None, None, None, None));
            let pages = scope.spawn(|| -> Result<(), AppError> {
                let mut times = Vec::with_capacity(40);
                for _ in 0..40 {
                    let t = Instant::now();
                    let page = reader.get_request_logs(&Default::default(), 0, 20)?;
                    times.push(t.elapsed().as_micros());
                    assert!(page.total as usize <= rows);
                    assert!(page.total as usize == rows || page.total.is_multiple_of(256));
                    assert_eq!(page.data.len(), (page.total as usize).min(20));
                }
                times.sort_unstable();
                println!(
                    "first page: p50={}us p95={}us max={}us",
                    times[20], times[38], times[39]
                );
                Ok(())
            });
            for _ in 0..10_000 {
                let t = Instant::now();
                assert!(state.settings().minimize_to_tray_on_close);
                close.push(t.elapsed().as_nanos());
                let t = Instant::now();
                assert_eq!(state.settings().float_bar_center_x, Some(425.0));
                expand.push(t.elapsed().as_nanos());
                let t = Instant::now();
                assert_eq!(state.settings().theme, "dark");
                snapshot.push(t.elapsed().as_nanos());
                std::hint::spin_loop();
            }
            writer.join().unwrap()?;
            pricing.join().unwrap()?;
            stats.join().unwrap()?;
            pages.join().unwrap()?;
            Ok(())
        })?;
        for (what, mut samples) in [
            ("close preference", close),
            ("float position", expand),
            ("snapshot", snapshot),
        ] {
            samples.sort_unstable();
            println!("{what}: p50={}ns p95={}ns", samples[5000], samples[9500]);
        }
        let t = Instant::now();
        db.backfill_missing_usage_costs()?;
        println!("final backfill {:?}", t.elapsed());
        let t = Instant::now();
        let options = reader.get_usage_filter_options(None, None, None, None)?;
        let counts_time = t.elapsed();
        let t = Instant::now();
        let models = reader.get_model_stats(None, None, None, None, None)?;
        let providers = reader.get_provider_stats(None, None, None, None, None)?;
        println!(
            "filter counts {:?} vs. full model + provider {:?}",
            counts_time,
            t.elapsed()
        );
        let total = rows as u64;
        assert_eq!(options.providers.values().sum::<u64>(), total);
        assert_eq!(options.models.values().sum::<u64>(), total);
        assert_eq!(models.iter().map(|s| s.request_count).sum::<u64>(), total);
        assert_eq!(
            providers.iter().map(|s| s.request_count).sum::<u64>(),
            total
        );
        Ok(())
    }
}
