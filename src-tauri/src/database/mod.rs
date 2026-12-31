//! 数据库模块 - SQLite 数据持久化

pub(crate) mod backup;
pub mod dao;
pub(crate) mod diagnostics;
mod legacy;
pub(crate) mod rebuild;
pub(crate) mod schema;
mod sql_fns;

use crate::config::get_app_config_dir;
use crate::error::AppError;
use rusqlite::Connection;
use std::fs;
use std::sync::Mutex;

macro_rules! lock_conn {
    ($mutex:expr) => {
        $mutex.lock().unwrap_or_else(|e| {
            log::error!(
                "Database mutex poisoned: {}, recovering inner connection",
                e
            );
            e.into_inner()
        })
    };
}

pub(crate) use lock_conn;

pub struct Database {
    pub(crate) db_path: Option<std::path::PathBuf>,
    pub(crate) conn: Mutex<Connection>,
    pub(crate) log_count_cache: Mutex<Option<crate::services::usage_stats::LogCountCache>>,
}

pub(crate) const DETAIL_RETENTION_DAYS: i64 = 30;

impl Database {
    pub fn init() -> Result<Self, AppError> {
        Self::open_lite(
            &get_app_config_dir(),
            &crate::config::get_home_dir().join(".cc-switch"),
        )
    }

    pub(crate) fn open_lite(
        config_dir: &std::path::Path,
        legacy_dir: &std::path::Path,
    ) -> Result<Self, AppError> {
        fs::create_dir_all(config_dir).map_err(|e| AppError::io(config_dir, e))?;

        let db_path = config_dir.join("cc-switch.db");
        log::info!("正在初始化数据库: {}", db_path.display());

        legacy::bootstrap(&db_path, legacy_dir)?;
        let conn = Connection::open(&db_path)?;
        // Fail closed before changing journal mode or running migrations.
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let owner: i64 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if !(0..=schema::SCHEMA_VERSION).contains(&version)
            || (owner != 0 && owner != schema::LITE_ID)
            || (owner == 0 && !schema::is_legacy_lite(&conn)?)
        {
            return Err(AppError::Database(format!(
                "无法写入未知或更高版本的数据库 {} (version {version})",
                db_path.display()
            )));
        }

        schema::check_rollup_migration(&conn)?;
        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode = WAL;", [], |r| r.get(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        if journal_mode.to_lowercase() != "wal" {
            log::warn!("SQLite WAL journal mode not available ({journal_mode}), falling back to synchronous = FULL");
            conn.execute_batch("PRAGMA synchronous = FULL;")?;
        } else {
            conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
        }

        conn.execute_batch(
            "PRAGMA cache_size = -65536;
             PRAGMA mmap_size = 268435456;
             PRAGMA temp_store = MEMORY;
             PRAGMA busy_timeout = 5000;
             PRAGMA optimize;",
        )?;
        sql_fns::register_decimal_functions(&conn)?;

        let db = Self {
            db_path: Some(db_path),
            conn: Mutex::new(conn),
            log_count_cache: Mutex::new(None),
        };

        db.create_tables()?;
        db.ensure_model_pricing_seeded()?;
        Ok(db)
    }

    /// A single read-only WAL connection can collect dashboard data without
    /// holding the importer lock. Memory databases and rollback journals share
    /// the original connection. Each multi-statement read uses one snapshot.
    pub(crate) fn open_usage_reader(&self) -> Result<Option<Self>, AppError> {
        let Some(path) = self.db_path.as_ref() else {
            return Ok(None);
        };
        let mode: String =
            lock_conn!(self.conn).pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.execute_batch(
            "PRAGMA query_only=ON; PRAGMA cache_size=-8192; PRAGMA busy_timeout=5000;",
        )?;
        sql_fns::register_decimal_functions(&conn)?;
        Ok(Some(Self {
            db_path: Some(path.clone()),
            conn: Mutex::new(conn),
            log_count_cache: Mutex::new(None),
        }))
    }

    #[cfg(test)]
    pub fn memory() -> Result<Self, AppError> {
        let conn = Connection::open_in_memory()?;
        sql_fns::register_decimal_functions(&conn)?;
        let db = Self {
            db_path: None,
            conn: Mutex::new(conn),
            log_count_cache: Mutex::new(None),
        };
        db.create_tables()?;
        db.ensure_model_pricing_seeded()?;
        Ok(db)
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    use crate::services::usage_stats::LogFilters;
    use std::sync::Arc;

    #[test]
    fn refuses_unknown_private_databases_without_modifying_them() -> Result<(), AppError> {
        for schema in [
            "CREATE TABLE foreign_table(name TEXT);",
            "CREATE TABLE foreign_table(name TEXT); PRAGMA user_version=333;",
            "PRAGMA application_id=12345;",
            "PRAGMA application_id=1128483924; CREATE TABLE usage_daily_rollups(date TEXT, custom TEXT);",
        ] {
            let dir=tempfile::tempdir().unwrap();
            let path=dir.path().join("cc-switch.db");
            Connection::open(&path)?.execute_batch(schema)?;
            let before=fs::read(&path).unwrap();
            assert!(Database::open_lite(dir.path(),&dir.path().join("full")).is_err());
            assert_eq!(before,fs::read(&path).unwrap());
            assert!(!dir.path().join("cc-switch.db-wal").exists());
        }
        Ok(())
    }

    #[test]
    fn private_history_stays_private_across_two_launches_and_shared_hard_links_are_rejected(
    ) -> Result<(), AppError> {
        let root = tempfile::tempdir().unwrap();
        let full = root.path().join("full");
        let lite = root.path().join("lite");
        let source = full.join("cc-switch.db");
        let db = Database::open_lite(&lite, &full)?;
        lock_conn!(db.conn).execute("INSERT INTO settings VALUES('language','ja')", [])?;
        drop(db);
        fs::create_dir_all(&full).unwrap();
        Connection::open(&source)?.execute_batch("CREATE TABLE settings(key TEXT,value TEXT);INSERT INTO settings VALUES ('language','zh');")?;
        let before = fs::read(&source).unwrap();
        let db = Database::open_lite(&lite, &full)?;
        assert_eq!(crate::settings::get_settings_from_db(&db)?.language, "ja");
        assert_eq!(before, fs::read(&source).unwrap());
        let linked = root.path().join("linked");
        fs::create_dir_all(&linked).unwrap();
        fs::hard_link(&source, linked.join("cc-switch.db")).unwrap();
        assert!(legacy::bootstrap(&linked.join("cc-switch.db"), &full).is_err());
        assert_eq!(before, fs::read(&source).unwrap());
        Ok(())
    }

    #[test]
    fn wal_reader_only_observes_committed_writes_while_writer_lock_is_held() -> Result<(), AppError>
    {
        let root = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open_lite(
            &root.path().join("lite"),
            &root.path().join("full"),
        )?);
        let state = crate::store::AppState::new(db.clone())?;
        let reader = &state.usage_reader;
        assert!(!Arc::ptr_eq(&db, reader));
        assert!(lock_conn!(reader.conn)
            .execute("DELETE FROM settings", [])
            .is_err());
        let mut writer = lock_conn!(db.conn);
        let tx = writer.transaction()?;
        tx.execute("INSERT INTO proxy_request_logs(request_id,provider_id,app_type,model,latency_ms,status_code,created_at)
                   VALUES ('x','p','claude','m',12,200,100)",[])?;
        let page = || reader.get_request_logs(&LogFilters::default(), 0, 20);
        assert_eq!(page()?.total, 0);
        assert_eq!(
            reader
                .get_usage_summary(None, None, None, None, None)?
                .total_requests,
            0
        );
        tx.commit()?;
        assert_eq!(page()?.total, 1);
        assert_eq!(
            reader
                .get_usage_summary(None, None, None, None, None)?
                .total_requests,
            1
        );
        assert_eq!(
            reader
                .get_usage_filter_options(None, None, None, None)?
                .models["m"],
            1
        );
        Ok(())
    }
}
