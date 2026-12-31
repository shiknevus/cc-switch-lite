//! Narrow, read-only snapshot used only while the data sources panel is open.
use super::{lock_conn, Database, DETAIL_RETENTION_DAYS};
use crate::error::AppError;
use rusqlite::Connection;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInfo {
    database_path: String,
    pricing_path: String,
    restore_dir: String,
    retention_days: i64,
    inherited_history: bool,
    pending_costs: i64,
    legacy_aggregates: i64,
    unverified_replays: Review,
    agy_overlap: Review,
    fallback_pairs: Review,
    scan_issues: Vec<crate::services::session_usage::ScanIssue>,
}

#[derive(Serialize)]
struct Review {
    count: i64,
    examples: Vec<String>,
}

// Keep diagnostic payloads bounded even for installations with a long history.
fn review(conn: &Connection, sql: &str) -> Result<Review, AppError> {
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([])?;
    let mut examples = Vec::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        if examples.len() < 10 {
            examples.push(row.get::<_, String>(0)?.chars().take(320).collect());
        }
    }
    Ok(Review { count, examples })
}

impl Database {
    pub(crate) fn usage_storage_info(&self) -> Result<StorageInfo, AppError> {
        let path = self
            .db_path
            .clone()
            .unwrap_or_else(|| std::path::PathBuf::from(":memory:"));
        let conn = lock_conn!(self.conn);
        let tx = conn.unchecked_transaction()?;
        let inherited_history=tx.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key='lite_imported_history' AND value='true')",[],|r|r.get(0))?;
        let pending_costs=tx.query_row("SELECT (SELECT COUNT(*) FROM usage_cost_pending) +
            (SELECT COUNT(*) FROM proxy_request_logs WHERE request_id NOT IN (SELECT session_request_id FROM usage_proxy_matches) AND cost_origin IN ('unknown','estimated') AND native_cost_usd IS NULL
                AND CAST(total_cost_usd AS REAL)=0 AND CAST(cost_multiplier AS REAL)>0
                AND (input_tokens>0 OR output_tokens>0 OR cache_read_tokens>0 OR cache_creation_tokens>0))",[],|r|r.get(0))?;
        let legacy_aggregates = tx.query_row(
            "SELECT COALESCE(SUM(request_count),0) FROM usage_daily_rollups
            WHERE data_source IN ('legacy_agy','legacy_session_log','legacy_opencode_session')",
            [],
            |r| r.get(0),
        )?;
        let unverified_replays=review(&tx,"SELECT day||' · '||model||' · '||request_id FROM usage_legacy_review ORDER BY rowid DESC")?;
        // Migrated receipts point to the Gemini ID. Only independently
        // imported AGY steps (or their pre-existing receipts) can overlap.
        let agy_overlap=review(&tx,"WITH legacy(id) AS (
           SELECT request_id FROM proxy_request_logs WHERE request_id GLOB 'gemini_session:*:step_[0-9]*'
           UNION SELECT request_id FROM session_usage_dedup WHERE data_source='gemini_session'
             AND request_id GLOB 'gemini_session:*:step_[0-9]*'
        ), mapped AS (SELECT id,'agy:'||replace(substr(id,length('gemini_session:')+1),':step_',':') AS agy_id FROM legacy)
        SELECT agy_id FROM mapped WHERE
          EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id=agy_id AND data_source='agy_session')
          OR EXISTS(SELECT 1 FROM session_usage_dedup WHERE data_source='agy_session'
             AND request_id=agy_id AND semantic_id=agy_id)")?;
        let fallback_pairs = review(
            &tx,
            "SELECT proxy_request_id||' ↔ '||session_request_id
            FROM usage_proxy_matches WHERE needs_review=1 ORDER BY rowid DESC",
        )?;
        Ok(StorageInfo {
            database_path: path.display().to_string(),
            pricing_path: path
                .with_file_name(crate::services::model_pricing::MODEL_PRICING_FILE_NAME)
                .display()
                .to_string(),
            restore_dir: path
                .with_file_name("backups")
                .join("lite")
                .display()
                .to_string(),
            retention_days: DETAIL_RETENTION_DAYS,
            inherited_history,
            pending_costs,
            legacy_aggregates,
            unverified_replays,
            agy_overlap,
            fallback_pairs,
            scan_issues: crate::services::session_usage::last_scan_issues(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_distinguishes_migrated_ledger_from_older_double_imports_and_is_read_only(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let changes = {
            let conn = lock_conn!(db.conn);
            conn.execute_batch("INSERT INTO session_usage_dedup VALUES
             ('gemini_session','gemini_session:s:step_1','gemini_session:s:step_1',1),
             ('gemini_session','gemini_session:s:step_2','gemini_session:s:step_2',1),
             ('agy_session','agy:s:1','gemini_session:s:step_1',1),
             ('agy_session','agy:s:2','agy:s:2',1);
             INSERT INTO usage_legacy_review VALUES ('session_log','r','2024-02-02','m');
             INSERT INTO usage_proxy_matches VALUES ('p','s','session_log',1),('p2','s2','session_log',0);")?;
            conn.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))?
        };
        for _ in 0..2 {
            let info = db.usage_storage_info()?;
            assert_eq!(info.legacy_aggregates, 0);
            assert_eq!(info.agy_overlap.count, 1);
            assert_eq!(info.agy_overlap.examples, ["agy:s:2"]);
            assert_eq!(info.unverified_replays.count, 1);
            assert_eq!(info.fallback_pairs.examples, ["p ↔ s"]);
            assert_eq!(
                lock_conn!(db.conn)
                    .query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))?,
                changes
            );
        }
        Ok(())
    }
}
