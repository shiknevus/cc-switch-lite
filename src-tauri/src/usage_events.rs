//! 使用统计实时刷新事件模块
//!
//! 当 `proxy_request_logs` 表写入新数据时（代理日志、会话同步、归档等），
//! 通过本模块向前端 emit `usage-log-recorded` 事件，让 UsageDashboard
//! 立刻 invalidate 查询缓存而无需等待轮询周期。
//!
//! 设计要点：
//! - 全局单例 AppHandle：写日志路径上不持有 AppHandle，用 OnceCell 共享。
//! - 200ms 防抖合并：流式响应等场景在短时间内可能写入多条日志，
//!   合并成一次事件可避免前端连续 invalidate。
//! - 不阻塞写入：通知失败仅记录 warn 日志，不向上传播错误。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use tauri::{AppHandle, Emitter};

/// 前端监听的事件名
pub const EVENT_USAGE_LOG_RECORDED: &str = "usage-log-recorded";
pub const EVENT_USAGE_SYNC_FINISHED: &str = "usage-sync-finished";

/// 防抖窗口：合并 200ms 内的多次通知。
const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// 防抖标记：true 表示已有调度任务在等待 emit，后续通知合并到该任务。
static EMIT_SCHEDULED: AtomicBool = AtomicBool::new(false);

/// 在应用 setup 阶段调用一次，注入 AppHandle。
///
/// 重复调用是无害的（OnceLock 仅首次写入生效），但应用启动期只该被
/// `lib.rs::run` 调一次。
pub fn init(handle: AppHandle) {
    if APP_HANDLE.set(handle).is_err() {
        log::debug!("usage_events::init 重复调用，已忽略");
    } else {
        log::info!("[usage-event] AppHandle 已注入，事件推送启用");
    }
}

/// 通知前端有新的使用日志写入。
///
/// 调用方**不**需要持有 AppHandle，可以从任意线程/任意写入路径调用。
/// 内部 200ms 防抖合并，绝不阻塞调用线程。
pub fn notify_log_recorded() {
    #[cfg(test)]
    TEST_NOTIFY_COUNT.with(|count| count.set(count.get().saturating_add(1)));

    // AppHandle 未注入（典型出现在单元测试或 setup 之前）：直接放弃。
    let Some(handle) = APP_HANDLE.get() else {
        return;
    };

    // 已有调度任务：本次通知被合并到既有任务里，无需再起线程。
    if EMIT_SCHEDULED.swap(true, Ordering::AcqRel) {
        return;
    }

    let handle = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(DEBOUNCE_WINDOW);
        // 必须先清标志再 emit：万一 emit 期间又有新通知进来，
        // 下一轮防抖窗口会重新调度，不会丢失。
        EMIT_SCHEDULED.store(false, Ordering::Release);

        if let Err(e) = handle.emit(EVENT_USAGE_LOG_RECORDED, ()) {
            log::warn!("emit {EVENT_USAGE_LOG_RECORDED} 失败: {e}");
        }
    });
}

/// 每轮扫描都通知。只广播计数，错误文本中可能包含本地文件路径。
#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCounts {
    imported: u32,
    files_scanned: u32,
    deferred_files: u32,
    errors: usize,
    last_completed_at: Option<i64>,
}

static LAST_SCAN: std::sync::Mutex<Option<SyncCounts>> = std::sync::Mutex::new(None);

pub fn last_scan() -> Option<SyncCounts> {
    *LAST_SCAN.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn notify_sync_finished(result: &crate::services::SessionSyncResult) {
    let payload = SyncCounts {
        imported: result.imported,
        files_scanned: result.files_scanned,
        deferred_files: result.deferred_files,
        errors: result.errors.len(),
        last_completed_at: crate::services::session_usage::last_sync_completed_at(),
    };
    *LAST_SCAN.lock().unwrap_or_else(|e| e.into_inner()) = Some(payload);
    let Some(handle) = APP_HANDLE.get() else {
        return;
    };
    if let Err(error) = handle.emit(EVENT_USAGE_SYNC_FINISHED, payload) {
        log::warn!("emit {EVENT_USAGE_SYNC_FINISHED} 失败: {error}");
    }
}

pub fn notify_pricing_changed(prices_changed: bool) {
    if let Some(handle) = APP_HANDLE.get() {
        if let Err(e) = handle.emit("model-pricing-changed", prices_changed) {
            log::warn!("emit model-pricing-changed failed: {e}");
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_NOTIFY_COUNT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_test_notify_count() -> u32 {
    TEST_NOTIFY_COUNT.with(|count| count.replace(0))
}
