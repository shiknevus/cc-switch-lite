use rusqlite::{Connection, OpenFlags};
use std::path::PathBuf;

pub(crate) fn database_path() -> PathBuf {
    crate::config::get_mcode_data_dir().join("v2/sqlite/runtime-state.sqlite")
}

pub(crate) fn open_database() -> rusqlite::Result<Connection> {
    Connection::open_with_flags(database_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)
}
