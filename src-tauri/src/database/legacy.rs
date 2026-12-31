//! One-time projection of an existing full-version database into a new Lite
//! store. The source is never migrated, attached writable, or copied wholesale.
use super::{sql_fns, Database};
use crate::error::AppError;
use rusqlite::{params_from_iter, types::Value, Connection, OpenFlags};
use std::{collections::HashSet, path::Path};

pub(super) fn bootstrap(target: &Path, legacy_dir: &Path) -> Result<(), AppError> {
    let source = legacy_dir.join("cc-switch.db");
    let dir = target
        .parent()
        .ok_or_else(|| AppError::Config("缺少 Lite 数据目录".into()))?;
    if target.is_symlink()
        || (target.exists()
            && source.exists()
            && same_file::is_same_file(target, &source).map_err(|e| AppError::io(target, e))?)
        || dir.is_symlink()
        || (legacy_dir.exists()
            && dir
                .canonicalize()
                .is_ok_and(|p| legacy_dir.canonicalize().ok().as_ref() == Some(&p)))
    {
        return Err(AppError::Config("Lite 数据库必须位于独立目录".into()));
    }
    if target.try_exists().map_err(|e| AppError::io(target, e))?
        || !source.try_exists().map_err(|e| AppError::io(&source, e))?
    {
        return Ok(());
    }

    let mut old = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    old.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    let snapshot = old.transaction()?;
    if !has_table(&snapshot, "proxy_request_logs")? && !has_table(&snapshot, "usage_daily_rollups")?
    {
        // A foreign database merely sharing the file name is not an import source.
        return Ok(());
    }
    // A crash or failed read cannot publish a partially populated database.
    let temp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| AppError::io(dir, e))?
        .into_temp_path();
    {
        let mut conn = Connection::open(&temp)?;
        sql_fns::register_decimal_functions(&conn)?;
        Database::create_tables_on_conn(&conn)?;
        let tx = conn.transaction()?;
        for name in [
            "providers",
            "model_pricing",
            "usage_proxy_matches",
            "usage_legacy_review",
            "proxy_request_logs",
            "usage_daily_rollups",
            "session_log_sync",
            "session_usage_dedup",
            "settings",
            "agy_proxy_attribution",
            "usage_cost_pending",
        ] {
            if has_table(&snapshot, name)? {
                copy_common_columns(&snapshot, &tx, name)?;
            }
        }
        if !snapshot.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('proxy_request_logs') WHERE name='cost_origin')",[],|r| r.get::<_,bool>(0))? {
            Database::classify_legacy_costs(&tx)?;
        }
        if !snapshot.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('usage_daily_rollups') WHERE name='data_source')",[],|r| r.get::<_,bool>(0))? {
            Database::classify_legacy_rollups(&tx)?;
        }
        if !snapshot.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('usage_daily_rollups') WHERE name='legacy_cost_requests')",[],|r| r.get::<_,bool>(0))? {
            tx.execute("UPDATE usage_daily_rollups SET legacy_cost_requests=request_count",[])?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES ('lite_imported_history','true')",
            [],
        )?;
        tx.commit()?;
    }
    snapshot.commit()?;
    // Existing private overrides always win. Only normalized pricing fields,
    // never credentials or arbitrary settings from the full app, are imported.
    crate::services::model_pricing::inherit_prices(legacy_dir, dir)?;
    temp.persist_noclobber(target)
        .map_err(|e| AppError::io(target, e.error))?;
    Ok(())
}

fn has_table(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )
}

fn copy_common_columns(src: &Connection, dst: &Connection, table: &str) -> Result<(), AppError> {
    let source_columns = src
        .prepare("SELECT name FROM pragma_table_info(?1)")?
        .query_map([table], |r| r.get::<_, String>(0))?
        .collect::<Result<HashSet<_>, _>>()?;
    // All identifiers and default expressions below originate in Lite's own
    // newly-created schema. Never use identifiers or SQL from the input file.
    let mut columns = Vec::new();
    let mut expressions = Vec::new();
    let mut stmt =
        dst.prepare("SELECT name, dflt_value, \"notnull\", pk FROM pragma_table_info(?1)")?;
    let mut rows = stmt.query([table])?;
    while let Some(row) = rows.next()? {
        let col: String = row.get(0)?;
        let default: Option<String> = row.get(1)?;
        if table == "providers" && !matches!(col.as_str(), "id" | "app_type" | "name") {
            continue;
        }
        if !source_columns.contains(&col) {
            if default.is_none() && (row.get::<_, bool>(2)? || row.get::<_, i64>(3)? > 0) {
                return Err(AppError::Database(format!(
                    "无法只读导入，旧表 {table} 缺少 {col}"
                )));
            }
            continue;
        }
        expressions.push(match default {
            Some(value) => format!("COALESCE({col}, {value})"),
            None => col.clone(),
        });
        columns.push(col);
    }
    let filter = if table == "settings" {
        "WHERE value IS NOT NULL AND key IN (
         'language','theme','usage_dashboard_refresh_interval_ms','session_auto_sync_enabled',
         'minimize_to_tray_on_close','silent_startup','float_bar_enabled','float_bar_auto_hide',
         'float_bar_pinned','float_bar_center_x','float_bar_position','usage_display')"
    } else {
        ""
    };
    let mut read = src.prepare(&format!(
        "SELECT {} FROM {table} {filter}",
        expressions.join(",")
    ))?;
    let mut write = dst.prepare(&format!(
        "INSERT INTO {table}({}) VALUES({})",
        columns.join(","),
        vec!["?"; columns.len()].join(",")
    ))?;
    let mut rows = read.query([])?;
    while let Some(row) = rows.next()? {
        let values = (0..columns.len())
            .map(|i| row.get::<_, Value>(i))
            .collect::<Result<Vec<_>, _>>()?;
        write.execute(params_from_iter(values))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_time_import_leaves_newer_source_and_secrets_alone() -> Result<(), AppError> {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("full");
        let private = tmp.path().join("lite");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(&private).unwrap();
        let target = private.join("cc-switch.db");
        let source = shared.join("cc-switch.db");
        let old = Connection::open(&source)?;
        old.execute_batch("CREATE TABLE usage_daily_rollups(date TEXT, app_type TEXT, provider_id TEXT, model TEXT,
        request_count INTEGER, extra_note TEXT, PRIMARY KEY(date,app_type,provider_id,model));
        INSERT INTO usage_daily_rollups VALUES('2026-01-01','agy','p','m',7,'private');
        CREATE INDEX foreign_index ON usage_daily_rollups(extra_note);
        CREATE TABLE providers(id TEXT,app_type TEXT,name TEXT,settings_config TEXT);
        INSERT INTO providers VALUES('p','agy','demo','SECRET');
        CREATE TABLE settings(key TEXT,value TEXT);
        INSERT INTO settings VALUES('token','SECRET'),('language','en'),('other',NULL);
        PRAGMA user_version=99;")?;
        let before = std::fs::read(&source).unwrap();
        bootstrap(&target, &shared)?;
        bootstrap(&target, &shared)?;
        assert_eq!(before, std::fs::read(&source).unwrap());
        let conn = Connection::open(target)?;
        assert_eq!(
            conn.query_row(
                "SELECT SUM(request_count) FROM usage_daily_rollups",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            7
        );
        assert_eq!(
            conn.query_row("SELECT settings_config FROM providers", [], |r| r
                .get::<_, String>(0))?,
            "{}"
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM settings WHERE key IN ('token','other')",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert_eq!(
            conn.query_row("SELECT value FROM settings WHERE key='language'", [], |r| r
                .get::<_, String>(0))?,
            "en"
        );
        Ok(())
    }
}
