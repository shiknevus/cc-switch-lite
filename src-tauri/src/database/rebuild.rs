//! Re-import is intentionally separate from normal incremental sync. Only a
//! complete, validated scan can replace a source. No restore of unrelated data.
use super::{lock_conn, sql_fns, Database};
use crate::error::AppError;
use crate::services::{
    session_usage::{load_sync_cursors, SessionSyncResult},
    session_usage_agy::sync_agy_usage_with_cursors,
    session_usage_codex::{rebuild_codex_files, reset_codex_usage_on_conn},
};
use rusqlite::{backup::Backup, Connection, TransactionBehavior};
use std::{sync::Mutex, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RebuildSource {
    Codex,
    Agy,
}

impl RebuildSource {
    fn name(self) -> &'static str {
        match self {
            Self::Codex => "codex_session",
            Self::Agy => "agy_session",
        }
    }

    fn clear(self, conn: &Connection, preserve_migrations: bool) -> Result<(), AppError> {
        conn.execute(
            "DELETE FROM usage_cost_pending WHERE data_source=?1",
            [self.name()],
        )?;
        match self {
            Self::Codex => {
                reset_codex_usage_on_conn(conn, &crate::codex_config::get_codex_config_dir())?;
                conn.execute("DELETE FROM session_log_sync WHERE importer='codex'", [])?;
            }
            Self::Agy => {
                if conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM usage_daily_rollups WHERE data_source='legacy_agy')", [],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(AppError::Message("旧版 Antigravity 汇总无法区分代理和会话来源，已保留原数据。".into()));
                }
                conn.execute_batch(
                    "INSERT OR REPLACE INTO agy_proxy_attribution(request_id,provider_id,created_at)
                     SELECT request_id,provider_id,created_at FROM proxy_request_logs
                     WHERE data_source='agy_session' AND provider_id!='_agy_session';
                     DELETE FROM proxy_request_logs WHERE data_source='agy_session';
                     DELETE FROM usage_daily_rollups WHERE data_source='agy_session'
                        OR (app_type='agy' AND provider_id='_agy_session');
                     DELETE FROM session_log_sync WHERE file_path GLOB 'agy:*';"
                )?;
                // These receipts refer to Gemini history. An old cursor may be
                // the only surviving evidence once its transcript has moved.
                conn.execute(
                    "DELETE FROM session_usage_dedup WHERE data_source='agy_session'
                    AND (NOT ?1 OR semantic_id NOT GLOB 'gemini_session:*:step_*')",
                    [preserve_migrations],
                )?;
            }
        }
        Ok(())
    }

    fn scan(self, stage: &Database) -> Result<SessionSyncResult, AppError> {
        match self {
            Self::Codex => rebuild_codex_files(stage),
            Self::Agy => sync_agy_usage_with_cursors(stage, &load_sync_cursors(stage)?),
        }
    }

    fn check_coverage(self, conn: &Connection) -> Result<(), AppError> {
        // Require every known detail and archived receipt, not just a comparable
        // grand total. For archives from older versions check each local day.
        let incomplete: bool = conn.query_row(
            "WITH previous(id) AS (
                SELECT request_id FROM main.proxy_request_logs WHERE data_source=?1
                UNION SELECT request_id FROM main.session_usage_dedup WHERE data_source=?1
             ), required(day,n) AS (
                SELECT date(created_at,'unixepoch','localtime'), COUNT(*)
                  FROM main.proxy_request_logs l WHERE l.data_source=?1
                 AND NOT EXISTS(SELECT 1 FROM main.usage_proxy_matches WHERE session_request_id=l.request_id)
               GROUP BY 1
                UNION ALL SELECT date,request_count FROM main.usage_daily_rollups
                  WHERE data_source=?1 OR (app_type=?2 AND provider_id='_'||?1)
             ), found(day,n) AS (
                SELECT date(created_at,'unixepoch','localtime'), COUNT(*)
                  FROM rebuilt.proxy_request_logs l WHERE l.data_source=?1
                 AND NOT EXISTS(SELECT 1 FROM rebuilt.usage_proxy_matches WHERE session_request_id=l.request_id)
               GROUP BY 1
             )
             SELECT EXISTS(
                SELECT 1 FROM previous h
                 WHERE NOT EXISTS(SELECT 1 FROM rebuilt.proxy_request_logs r
                                  WHERE r.request_id=h.id AND r.data_source=?1)
                   AND NOT EXISTS(SELECT 1 FROM rebuilt.session_usage_dedup d
                                  WHERE d.request_id=h.id AND d.data_source=?1)
                   AND NOT EXISTS(SELECT 1 FROM rebuilt.usage_proxy_matches m
                                  WHERE m.session_request_id=h.id AND m.data_source=?1)
             ) OR EXISTS(
                SELECT 1 FROM required r LEFT JOIN found f ON f.day=r.day
                 GROUP BY r.day HAVING SUM(r.n)>COALESCE(MAX(f.n),0)
             )",
            [self.name(), self.name().trim_end_matches("_session")],
            |r| r.get(0),
        )?;
        if incomplete {
            return Err(AppError::Message(
                "源文件无法覆盖现有明细或历史汇总，已取消重建并保留原数据。".into(),
            ));
        }
        Ok(())
    }

    fn replace(self, conn: &Connection) -> Result<(), AppError> {
        self.clear(conn, false)?;
        if self == Self::Agy {
            // A matching, empty streaming placeholder may have been filled by
            // the importer. Never remove any other proxy or unrelated request.
            conn.execute_batch(
                "DELETE FROM main.proxy_request_logs WHERE data_source='proxy'
                 AND app_type='agy' AND is_streaming=1 AND input_tokens=0 AND output_tokens=0
                 AND cache_read_tokens=0 AND cache_creation_tokens=0
                 AND request_id IN (SELECT request_id FROM rebuilt.proxy_request_logs WHERE data_source='agy_session');"
            )?;
        }
        for table in ["proxy_request_logs", "session_usage_dedup"] {
            // The attached DB was created from the exact same schema.
            conn.execute(
                &format!(
                    "INSERT INTO main.{table} SELECT * FROM rebuilt.{table} WHERE data_source=?1"
                ),
                [self.name()],
            )?;
        }
        conn.execute(
            "INSERT INTO main.usage_proxy_matches
             SELECT m.* FROM rebuilt.usage_proxy_matches m WHERE data_source=?1
             AND NOT EXISTS(SELECT 1 FROM main.usage_proxy_matches p WHERE p.proxy_request_id=m.proxy_request_id)",
            [self.name()],
        )?;
        let cursor_condition = match self {
            Self::Codex => "importer='codex'",
            Self::Agy => "file_path GLOB 'agy:*'",
        };
        conn.execute(&format!("INSERT INTO main.session_log_sync SELECT * FROM rebuilt.session_log_sync WHERE {cursor_condition}"), [])?;
        Ok(())
    }
}

fn revision(conn: &Connection) -> rusqlite::Result<(i64, u64)> {
    Ok((
        conn.query_row("PRAGMA main.data_version", [], |r| r.get(0))?,
        conn.query_row("SELECT total_changes()", [], |r| r.get(0))?,
    ))
}

impl Database {
    pub(crate) fn rebuild_usage(
        &self,
        source: RebuildSource,
    ) -> Result<SessionSyncResult, AppError> {
        self.rebuild_with(source, |stage| source.scan(stage))
    }

    fn rebuild_with(
        &self,
        source: RebuildSource,
        scan: impl FnOnce(&Database) -> Result<SessionSyncResult, AppError>,
    ) -> Result<SessionSyncResult, AppError> {
        let tmp = tempfile::tempdir().map_err(|e| AppError::io(std::env::temp_dir(), e))?;
        let path = tmp.path().join("stage.db");
        let mut snapshot = Connection::open(&path)?;
        let expected = {
            let live = lock_conn!(self.conn);
            let stamp = revision(&live)?;
            Backup::new(&live, &mut snapshot)?.run_to_completion(1024, Duration::ZERO, None)?;
            stamp
        };
        sql_fns::register_decimal_functions(&snapshot)?;
        source.clear(&snapshot, true)?;
        if source == RebuildSource::Codex {
            crate::services::session_usage_codex::clear_codex_replay_caches();
        }
        let stage = Database {
            db_path: None,
            conn: Mutex::new(snapshot),
            log_count_cache: Mutex::new(None),
        };
        let result = scan(&stage)?;
        if result.files_scanned == 0
            || result.imported == 0
            || !result.errors.is_empty()
            || result.deferred_files > 0
        {
            return Err(AppError::Message(format!(
                "重建未完成，原数据未变。扫描 {} 个文件，导入 {} 条，暂缓 {} 个，错误 {} 个。{}",
                result.files_scanned,
                result.imported,
                result.deferred_files,
                result.errors.len(),
                result.errors.first().map_or("", String::as_str)
            )));
        }
        if source == RebuildSource::Agy {
            let conn = lock_conn!(stage.conn);
            conn.execute_batch(
                "UPDATE proxy_request_logs AS l SET (provider_id,created_at) =
                    (SELECT provider_id, created_at FROM agy_proxy_attribution WHERE request_id=l.request_id)
                 WHERE l.data_source='agy_session' AND l.request_id IN (SELECT request_id FROM agy_proxy_attribution);"
            )?;
        }
        drop(stage);
        // User-visible restore point, never used for automatic whole-DB rollback.
        let mut live = lock_conn!(self.conn);
        let path = path
            .to_str()
            .ok_or_else(|| AppError::Config("临时数据库路径无效".into()))?;
        live.execute("ATTACH DATABASE ?1 AS rebuilt", [path])?;
        let applied = (|| -> Result<(), AppError> {
            // A failed preflight must never displace an earlier restore point.
            if revision(&live)? != expected {
                return Err(AppError::Message(
                    "重建期间数据库有其他写入，请重试。原数据未变。".into(),
                ));
            }
            source.check_coverage(&live)?;
            self.backup_database_file(&live)?;
            let tx = live.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if revision(&tx)? != expected {
                return Err(AppError::Message(
                    "重建期间数据库有其他写入，请重试。原数据未变。".into(),
                ));
            }
            source.replace(&tx)?;
            tx.commit()?;
            Ok(())
        })();
        let detached = live.execute_batch("DETACH DATABASE rebuilt");
        applied?;
        detached?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::lock_conn;

    fn add(db: &Database, id: &str) -> Result<(), AppError> {
        lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs(request_id,provider_id,app_type,model,latency_ms,status_code,created_at,data_source,input_tokens)
             VALUES(?1,'_agy_session','agy','m',100,200,1700000000,'agy_session',5)",[id])?;
        Ok(())
    }
    fn complete() -> SessionSyncResult {
        SessionSyncResult {
            files_scanned: 1,
            imported: 1,
            ..Default::default()
        }
    }
    fn count(db: &Database) -> i64 {
        lock_conn!(db.conn)
            .query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source='agy_session'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn rejected_coverage_does_not_rotate_restore_points_and_valid_snapshot_opens(
    ) -> Result<(), AppError> {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("lite");
        let db = Database::open_lite(&dir, &root.path().join("full"))?;
        add(&db, "old")?;
        let restore = dir.join("backups").join("lite");
        assert!(db
            .rebuild_with(RebuildSource::Agy, |stage| {
                add(stage, "new")?;
                Ok(complete())
            })
            .is_err());
        assert!(!restore.exists());
        db.rebuild_with(RebuildSource::Agy, |stage| {
            add(stage, "old")?;
            add(stage, "new")?;
            Ok(complete())
        })?;
        let files = std::fs::read_dir(restore)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 1);
        let restored = Connection::open(&files[0])?;
        assert_eq!(
            restored.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        assert_eq!(count(&db), 2);
        Ok(())
    }

    // Exercise the disk-backed WAL with no Rust destructors or rollback handler.
    // The child exits from inside the live replacement, after the staging scan,
    // coverage check and restore point have succeeded.
    #[test]
    fn abrupt_exit_during_source_swap_preserves_original_rows() -> Result<(), AppError> {
        const CHILD: &str = "CC_LITE_REBUILD_CRASH_FIXTURE";
        if let Some(tag) = std::env::var_os(CHILD) {
            let root = std::env::current_dir().unwrap();
            assert_eq!(root.file_name(), Some(tag.as_os_str()));
            assert!(root.join("fixture.ready").is_file());
            let db = Database::open_lite(&root.join("lite"), &root.join("full"))?;
            {
                let conn = lock_conn!(db.conn);
                conn.create_scalar_function(
                    "end_fixture",
                    0,
                    rusqlite::functions::FunctionFlags::SQLITE_UTF8,
                    |_| -> rusqlite::Result<i64> { std::process::exit(86) },
                )?;
                // TEMP keeps the trigger out of both stage and restore copies.
                conn.execute_batch(
                    "CREATE TEMP TRIGGER stop_swap AFTER INSERT ON main.proxy_request_logs
                    WHEN NEW.request_id='extra' BEGIN SELECT end_fixture(); END;",
                )?;
            }
            db.rebuild_with(RebuildSource::Agy, |stage| {
                add(stage, "old")?;
                add(stage, "extra")?;
                Ok(complete())
            })?;
            panic!("replacement finished without the test trigger");
        }
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("lite");
        let full = root.path().join("full");
        {
            let db = Database::open_lite(&dir, &full)?;
            add(&db, "old")?;
            lock_conn!(db.conn).execute_batch(
                "UPDATE proxy_request_logs SET input_tokens=42;
                INSERT INTO settings(key,value) VALUES('fixture_keep','untouched');",
            )?;
        }
        std::fs::write(root.path().join("fixture.ready"), b"ok").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(root.path())
            .env(CHILD, root.path().file_name().unwrap())
            .env("TMPDIR", root.path())
            .env("TMP", root.path())
            .env("TEMP", root.path())
            .args([
                "--exact",
                "database::rebuild::tests::abrupt_exit_during_source_swap_preserves_original_rows",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(86), "{output:?}");
        let db = Database::open_lite(&dir, &full)?;
        assert_eq!(count(&db), 1);
        let conn = lock_conn!(db.conn);
        assert_eq!(
            conn.query_row(
                "SELECT input_tokens FROM proxy_request_logs WHERE request_id='old'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            42
        );
        assert_eq!(
            conn.query_row(
                "SELECT value FROM settings WHERE key='fixture_keep'",
                [],
                |r| r.get::<_, String>(0)
            )?,
            "untouched"
        );
        assert_eq!(
            conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))?,
            "ok"
        );
        Ok(())
    }

    #[test]
    fn partial_empty_or_failed_scans_never_clear_live_data() -> Result<(), AppError> {
        let db = Database::memory()?;
        add(&db, "old")?;
        for result in [
            Ok(SessionSyncResult::default()),
            Ok(SessionSyncResult {
                imported: 0,
                ..complete()
            }),
            Ok(SessionSyncResult {
                errors: vec!["broken".into()],
                ..complete()
            }),
            Ok(SessionSyncResult {
                deferred_files: 1,
                ..complete()
            }),
            Err(AppError::Config("unreadable".into())),
        ] {
            assert!(db
                .rebuild_with(RebuildSource::Agy, |stage| {
                    add(stage, "old")?;
                    add(stage, "extra")?;
                    assert_eq!(count(&db), 1);
                    result
                })
                .is_err());
            assert_eq!(count(&db), 1);
        }
        assert!(db
            .rebuild_with(RebuildSource::Agy, |stage| {
                add(stage, "another")?;
                Ok(complete())
            })
            .is_err());
        assert_eq!(count(&db), 1);
        Ok(())
    }

    #[test]
    fn concurrent_settings_change_and_final_insert_failure_are_safe() -> Result<(), AppError> {
        let db = Database::memory()?;
        add(&db, "old")?;
        let result = db.rebuild_with(RebuildSource::Agy, |stage| {
            add(stage, "old")?;
            lock_conn!(db.conn).execute("INSERT INTO settings VALUES ('theme','dark')", [])?;
            Ok(complete())
        });
        assert!(result.unwrap_err().to_string().contains("其他写入"));
        assert_eq!(count(&db), 1);
        let conn = lock_conn!(db.conn);
        assert_eq!(
            conn.query_row("SELECT value FROM settings WHERE key='theme'", [], |r| {
                r.get::<_, String>(0)
            })?,
            "dark"
        );
        conn.execute_batch(
            "CREATE TEMP TRIGGER abort_swap BEFORE INSERT ON proxy_request_logs
                             BEGIN SELECT RAISE(ABORT,'swap error'); END;",
        )?;
        drop(conn);
        let result = db.rebuild_with(RebuildSource::Agy, |stage| {
            add(stage, "old")?;
            Ok(complete())
        });
        assert!(result.unwrap_err().to_string().contains("swap error"));
        assert_eq!(count(&db), 1);
        Ok(())
    }

    #[test]
    fn agy_rebuild_retains_positional_migration_receipts_after_source_move() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        lock_conn!(db.conn).execute_batch(
            "INSERT INTO session_usage_dedup VALUES
            ('agy_session','agy:moved:5','gemini_session:moved:step_5',1);",
        )?;
        let check = |db: &Database| -> Result<(), AppError> {
            assert_eq!(lock_conn!(db.conn).query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source='agy_session' AND request_id='agy:moved:5'",
                [], |r|r.get::<_,String>(0))?, "gemini_session:moved:step_5");
            Ok(())
        };
        for _ in 0..2 {
            db.rebuild_with(RebuildSource::Agy, |stage| {
                check(stage)?;
                add(stage, "agy:moved:6")?;
                Ok(complete())
            })?;
            check(&db)?;
            assert_eq!(count(&db), 1);
        }
        Ok(())
    }

    #[test]
    fn archived_proxy_refill_and_unrelated_proxy_survive_two_rebuilds() -> Result<(), AppError> {
        let db = Database::memory()?;
        add(&db, "old")?;
        lock_conn!(db.conn).execute_batch(
            "UPDATE proxy_request_logs SET provider_id='provider';
             INSERT INTO proxy_request_logs(request_id,provider_id,app_type,model,latency_ms,status_code,created_at,data_source,input_tokens)
             VALUES('other','provider','agy','m',100,200,1700000000,'proxy',7);"
        )?;
        assert_eq!(db.rollup_and_prune(30)?, 2);
        assert!(db
            .rebuild_with(RebuildSource::Agy, |_| Ok(complete()))
            .is_err());
        for _ in 0..2 {
            db.rebuild_with(RebuildSource::Agy, |stage| {
                add(stage, "old")?;
                Ok(complete())
            })?;
            let conn = lock_conn!(db.conn);
            assert_eq!(
                conn.query_row(
                    "SELECT provider_id FROM proxy_request_logs WHERE request_id='old'",
                    [],
                    |r| r.get::<_, String>(0)
                )?,
                "provider"
            );
            assert_eq!(
                conn.query_row(
                    "SELECT SUM(input_tokens) FROM usage_daily_rollups",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                7
            );
            drop(conn);
            assert_eq!(db.rollup_and_prune(30)?, 1);
        }
        assert_eq!(
            lock_conn!(db.conn).query_row(
                "SELECT SUM(input_tokens) FROM usage_daily_rollups",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            12
        );
        Ok(())
    }
}
