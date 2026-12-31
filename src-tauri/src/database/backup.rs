use super::Database;
use crate::error::AppError;
use chrono::Local;
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_BACKUPS: usize = 10;

fn prune_old_backups(backup_dir: &Path) {
    let mut backups = match fs::read_dir(backup_dir) {
        Ok(entries) => entries
            .flatten()
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                entry.file_type().is_ok_and(|kind| kind.is_file())
                    && name
                        .strip_prefix("lite_")
                        .and_then(|v| v.strip_suffix(".db"))
                        .and_then(|v| v.rsplit_once('_'))
                        .is_some_and(|(stamp, id)| {
                            chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d_%H%M%S").is_ok()
                                && Uuid::parse_str(id).is_ok()
                        })
            })
            .collect::<Vec<_>>(),
        Err(error) => {
            log::warn!("Unable to enumerate database backups: {error}");
            return;
        }
    };
    backups.sort_by_key(|entry| {
        let mtime = entry.metadata().ok().and_then(|m| m.modified().ok());
        (mtime, entry.file_name())
    });
    while backups.len() > MAX_BACKUPS {
        if let Some(entry) = backups.first() {
            if let Err(error) = fs::remove_file(entry.path()) {
                log::warn!(
                    "Unable to prune database backup {}: {error}",
                    entry.path().display()
                );
                break;
            }
        }
        backups.remove(0);
    }
}

impl Database {
    pub(crate) fn backup_database_file(
        &self,
        conn: &Connection,
    ) -> Result<Option<PathBuf>, AppError> {
        let Some(db_path) = self.db_path.as_ref() else {
            return Ok(None);
        };
        let backup_dir = db_path.with_file_name("backups").join("lite");
        fs::create_dir_all(&backup_dir).map_err(|e| AppError::io(&backup_dir, e))?;

        let timestamp = Local::now().format("%Y%m%d_%H%M%S");
        let temp_backup_file = tempfile::Builder::new()
            .prefix(".lite-rebuild-")
            .tempfile_in(&backup_dir)
            .map_err(|e| AppError::io(&backup_dir, e))?
            .into_temp_path();
        let final_backup_file = backup_dir.join(format!("lite_{timestamp}_{}.db", Uuid::new_v4()));

        {
            let mut target_conn = Connection::open(&temp_backup_file)?;
            let backup = rusqlite::backup::Backup::new(conn, &mut target_conn)?;
            backup.run_to_completion(1000, std::time::Duration::from_millis(0), None)?;
            drop(backup);

            // Verify backup integrity before naming it as final
            let check: String = target_conn
                .query_row("PRAGMA quick_check;", [], |r| r.get(0))
                .map_err(|e| AppError::Database(format!("Backup verification failed: {e}")))?;
            if check.to_lowercase() != "ok" {
                return Err(AppError::Database(format!(
                    "Backup quick_check failed: {check}"
                )));
            }
        }

        temp_backup_file
            .persist_noclobber(&final_backup_file)
            .map_err(|e| AppError::io(&final_backup_file, e.error))?;

        prune_old_backups(&backup_dir);
        log::info!("Database backup created: {}", final_backup_file.display());
        Ok(Some(final_backup_file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retention_ignores_foreign_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        for name in ["backup_20000101_000000_other.db", "lite_custom.db"] {
            fs::write(dir.join(name), b"keep").unwrap();
        }
        for _ in 0..12 {
            fs::write(
                dir.join(format!("lite_20260101_000001_{}.db", Uuid::new_v4())),
                b"test",
            )
            .unwrap();
        }
        prune_old_backups(dir);
        assert!(dir.join("backup_20000101_000000_other.db").is_file());
        assert!(dir.join("lite_custom.db").is_file());
        assert_eq!(fs::read_dir(dir).unwrap().count(), MAX_BACKUPS + 2);
    }
}
