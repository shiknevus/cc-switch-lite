//! 部分 Codex 版本只在本机滚动日志中记录输出项开始事件。
//! 按线程和输出项 ID 严格匹配。日志缺失、过期或库被锁时仍可正常导入 JSONL。

use super::*;
use rusqlite::{Connection, OpenFlags};

pub(super) type Starts = HashMap<String, i64>;

pub(super) fn open(dir: &Path) -> Option<Connection> {
    let conn =
        Connection::open_with_flags(dir.join("logs_2.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    conn.busy_timeout(std::time::Duration::ZERO).ok()?;
    Some(conn)
}

pub(super) fn load(conn: &Connection, thread: &str) -> rusqlite::Result<Starts> {
    // 同一项的完成事件也带相同 ID，不能把完成时刻当首字。
    let mut stmt = conn.prepare_cached(
        "SELECT ts * 1000 + ts_nanos / 1000000, feedback_log_body FROM logs
         WHERE thread_id = ?1 AND target = 'codex_core::stream_events_utils'
           AND instr(feedback_log_body, 'Output item item_type=') > 0
           AND instr(feedback_log_body, 'output_item_done') = 0",
    )?;
    let mut rows = stmt.query([thread])?;
    let mut starts = Starts::new();
    while let Some(row) = rows.next()? {
        let ms: i64 = row.get(0)?;
        let body = row.get_ref(1)?.as_str()?;
        let Some((_, item)) = body.rsplit_once("Output item item_type=\"") else {
            continue;
        };
        let Some((_, id)) = item.split_once("\" item_id=\"") else {
            continue;
        };
        let Some((id, _)) = id.split_once('"') else {
            continue;
        };
        if !id.is_empty() {
            starts
                .entry(id.to_owned())
                .and_modify(|at| *at = (*at).min(ms))
                .or_insert(ms);
        }
    }
    Ok(starts)
}

/// 只补仍在明细表中且与原请求匹配的空值，不移动游标、不重放费用。
pub(super) fn backfill(
    db: &Database,
    parsed: &ParsedCodexFile,
    offset: i64,
) -> Result<(), AppError> {
    let Some(root) = parsed.root_thread_id.as_deref() else {
        return Ok(());
    };
    let conn = lock_conn!(db.conn);
    let tx = conn.unchecked_transaction()?;
    let mut stmt = tx.prepare_cached(
        "UPDATE proxy_request_logs SET first_token_ms = ?1
         WHERE request_id = ?2 AND data_source = 'codex_session' AND first_token_ms IS NULL
           AND latency_ms = ?3 AND created_at = ?4 AND output_tokens = ?5",
    )?;
    let mut updated = 0;
    for event in &parsed.token_events {
        if event.line_offset > offset {
            break;
        }
        let (
            Some(index),
            Some(EstimatedTiming {
                latency_ms,
                first_token_ms: Some(first),
            }),
            Some(ts),
        ) = (
            event.event_index,
            event.timing,
            event.timestamp.as_deref().and_then(parse_timestamp_millis),
        )
        else {
            continue;
        };
        updated += stmt.execute(rusqlite::params![
            first,
            format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{root}:{index}"),
            latency_ms,
            ts / 1000,
            event.delta.output
        ])?;
    }
    drop(stmt);
    tx.commit()?;
    if updated > 0 {
        crate::usage_events::notify_log_recorded();
    }
    Ok(())
}
