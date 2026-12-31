//! Standalone account authorizations and subscription quotas, adapted from
//! CC Switch's auth center. This module has no dependency on provider switching.
mod browser;
mod cli;
mod client;
mod device;
mod http;
mod model;
mod quota;
mod store;
#[cfg(test)]
mod tests;
mod workbuddy;
mod xai;

use model::*;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard,
    },
};
use store::Store;
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

struct Login {
    info: LoginInfo,
    cancel: oneshot::Sender<()>,
    input: tokio::sync::mpsc::Sender<String>,
    target: Option<String>,
}

struct Inner {
    revision: u64,
    store: Store,
    login: Option<Login>,
    // Serialize token rotation and simultaneous queries from both windows per account.
    refresh: HashMap<String, Arc<AsyncMutex<()>>>,
}

pub(crate) struct Accounts {
    inner: Mutex<Inner>,
    open_requested: AtomicBool,
}

impl Accounts {
    pub fn new(dir: &std::path::Path) -> Self {
        Self {
            inner: Mutex::new(Inner {
                revision: 0,
                store: Store::load(dir),
                login: None,
                refresh: HashMap::new(),
            }),
            open_requested: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>> {
        self.inner.lock().map_err(|_| AuthError::Storage)
    }
}

impl Inner {
    fn status(&self, main: bool) -> Result<Status> {
        let book = self.store.read()?;
        Ok(Status {
            revision: self.revision,
            accounts: book.accounts.iter().map(|a| a.profile.clone()).collect(),
            selected_id: book.selected_id.clone(),
            preferences: book.preferences,
            login: self.login.as_ref().filter(|_| main).map(|l| l.info.clone()),
        })
    }

    fn changed(&mut self, app: &AppHandle) {
        self.revision += 1;
        let _ = app.emit("accounts-changed", self.revision);
    }

    fn cancel(&mut self) {
        if let Some(active) = self.login.take() {
            let _ = active.cancel.send(());
        }
    }

    fn commit_refresh(&mut self, entry: Entry) -> Result<()> {
        self.store.update(|book| {
            let current = book
                .accounts
                .iter_mut()
                .find(|a| a.profile.id == entry.profile.id && a.generation == entry.generation)
                .ok_or(AuthError::Cancelled)?;
            *current = entry;
            Ok(())
        })
    }
}

fn main_window(window: &WebviewWindow) -> Result<()> {
    if window.label() != "main" {
        return Err(AuthError::InvalidRequest);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn auth_get_status(
    state: State<'_, Accounts>,
    window: WebviewWindow,
) -> Result<Status> {
    state.lock()?.status(window.label() == "main")
}

#[tauri::command]
pub(crate) fn auth_open_center(app: AppHandle, state: State<'_, Accounts>) {
    // A cold dashboard can miss the event while its WebView is loading.
    state.open_requested.store(true, Ordering::Release);
    crate::tray::show_main_window(&app);
    let _ = app.emit_to("main", "open-auth-center", ());
}

#[tauri::command]
pub(crate) fn auth_take_open_request(
    window: WebviewWindow,
    state: State<'_, Accounts>,
) -> Result<bool> {
    main_window(&window)?;
    Ok(state.open_requested.swap(false, Ordering::AcqRel))
}

#[tauri::command]
pub(crate) async fn auth_save_preferences(
    state: State<'_, Accounts>,
    window: WebviewWindow,
    app: AppHandle,
    preferences: Preferences,
) -> Result<()> {
    main_window(&window)?;
    let mut inner = state.lock()?;
    inner.store.update(|book| {
        book.preferences = preferences;
        Ok(())
    })?;
    inner.changed(&app);
    Ok(())
}

#[tauri::command]
pub(crate) async fn auth_set_default_account(
    state: State<'_, Accounts>,
    app: AppHandle,
    account_id: String,
) -> Result<()> {
    let mut inner = state.lock()?;
    inner.store.update(|book| book.select(&account_id))?;
    inner.changed(&app);
    Ok(())
}

#[tauri::command]
pub(crate) async fn auth_remove_account(
    state: State<'_, Accounts>,
    window: WebviewWindow,
    app: AppHandle,
    account_id: String,
) -> Result<()> {
    main_window(&window)?;
    let mut inner = state.lock()?;
    inner.store.update(|book| book.remove(&account_id))?;
    inner.refresh.remove(&account_id);
    if inner
        .login
        .as_ref()
        .is_some_and(|l| l.target.as_ref() == Some(&account_id))
    {
        inner.cancel();
    }
    inner.changed(&app);
    Ok(())
}

#[tauri::command]
pub(crate) async fn auth_cancel_login(
    state: State<'_, Accounts>,
    window: WebviewWindow,
    app: AppHandle,
    flow_id: String,
) -> Result<()> {
    main_window(&window)?;
    let mut inner = state.lock()?;
    if inner.login.as_ref().is_some_and(|l| l.info.id == flow_id) {
        inner.cancel();
        inner.changed(&app);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn auth_open_login(
    state: State<'_, Accounts>,
    window: WebviewWindow,
    flow_id: String,
) -> Result<()> {
    main_window(&window)?;
    let url = state
        .lock()?
        .login
        .as_ref()
        .filter(|l| l.info.id == flow_id && l.info.expires_at > now())
        .and_then(|l| l.info.url.clone())
        .ok_or(AuthError::Expired)?;
    browser::open(&url)
}

struct Instructions {
    url: String,
    code: Option<String>,
    lifetime: u64,
}

#[tauri::command]
pub(crate) async fn auth_submit_code(
    state: State<'_, Accounts>,
    window: WebviewWindow,
    flow_id: String,
    code: String,
) -> Result<()> {
    main_window(&window)?;
    let inner = state.lock()?;
    let flow = inner
        .login
        .as_ref()
        .filter(|l| l.info.id == flow_id && l.info.expires_at > now())
        .ok_or(AuthError::Expired)?;
    let url = flow.info.url.as_deref().ok_or(AuthError::Expired)?;
    let code = cli::login_input(flow.info.provider, url, &code).ok_or(AuthError::InvalidRequest)?;
    flow.input.try_send(code).map_err(|_| AuthError::Busy)
}

#[tauri::command]
pub(crate) async fn auth_start_login(
    state: State<'_, Accounts>,
    window: WebviewWindow,
    app: AppHandle,
    mut request: LoginRequest,
) -> Result<Option<String>> {
    main_window(&window)?;
    device::normalize(&mut request)?;
    let id = uuid::Uuid::new_v4().to_string();
    let (send, cancelled) = oneshot::channel();
    let (input, codes) = tokio::sync::mpsc::channel(1);
    let auto_open = {
        let mut inner = state.lock()?;
        if inner.login.is_some() {
            return Err(AuthError::Busy);
        }
        let book = inner.store.read()?;
        if let Some(target) = &request.target_id {
            if book.get(target)?.profile.provider != request.provider {
                return Err(AuthError::InvalidRequest);
            }
        }
        let auto_open = book.preferences.open_browser;
        inner.login = Some(Login {
            info: LoginInfo {
                id: id.clone(),
                provider: request.provider,
                url: None,
                user_code: None,
                expires_at: now() + 900_000,
            },
            target: request.target_id.clone(),
            cancel: send,
            input,
        });
        inner.changed(&app);
        auto_open
    };
    let publish = |next: Instructions| -> Result<()> {
        let mut inner = state.lock()?;
        let flow = inner
            .login
            .as_mut()
            .filter(|l| l.info.id == id)
            .ok_or(AuthError::Cancelled)?;
        flow.info.expires_at = flow
            .info
            .expires_at
            .min(now() + next.lifetime.min(900) as i64 * 1000);
        flow.info.url = Some(next.url.clone());
        flow.info.user_code = next.code;
        inner.changed(&app);
        drop(inner);
        if auto_open {
            // Manual open and copy remain available if OS dispatch fails.
            let _ = browser::open(&next.url);
        }
        Ok(())
    };
    let login = async {
        match request.method {
            Method::Current => client::connect(&request).await,
            Method::Cli => cli::login(&request, &publish, codes).await,
            Method::Browser => browser::authorize(&request, &publish).await,
            Method::DeviceCode => device::authorize(&request, &publish).await,
        }
    };
    let result = tokio::select! {
        _ = cancelled => return Ok(None),
        res = tokio::time::timeout(std::time::Duration::from_secs(900), login) =>
            res.unwrap_or(Err(AuthError::Expired)),
    };
    let mut inner = state.lock()?;
    if inner.login.as_ref().is_none_or(|l| l.info.id != id) {
        return Ok(None);
    }
    inner.login = None;
    let saved = result.and_then(|entry| {
        inner
            .store
            .update(|book| book.connect(entry, request.target_id.as_deref()))
    });
    inner.changed(&app);
    saved.map(Some)
}

const QUOTA_TTL_MS: i64 = 5 * 60 * 1000;

fn should_query(profile: &Profile, preferences: Preferences, force: bool, at: i64) -> bool {
    if force {
        return true;
    }
    preferences.auto_refresh
        && profile.provider.supports_quota()
        && (profile.linked || profile.error != Some(AuthError::Reauthorize))
        && profile
            .attempted_at
            .is_none_or(|last| last > at || at - last >= QUOTA_TTL_MS)
}

#[tauri::command]
pub(crate) async fn auth_refresh_quota(
    state: State<'_, Accounts>,
    app: AppHandle,
    account_id: String,
    force: bool,
) -> Result<()> {
    let gate = {
        let mut inner = state.lock()?;
        inner.store.read()?.get(&account_id)?;
        inner.refresh.entry(account_id.clone()).or_default().clone()
    };
    let Ok(_guard) = gate.try_lock() else {
        // The first request broadcasts the result to both windows.
        return Ok(());
    };
    let mut entry = {
        let inner = state.lock()?;
        let book = inner.store.read()?;
        let entry = book.get(&account_id)?;
        if !should_query(&entry.profile, book.preferences, force, now()) {
            return Ok(());
        }
        entry.clone()
    };
    let result = quota::fetch(&mut entry, |entry| {
        // Persist a rotated token immediately, even if the quota request fails.
        state.lock()?.commit_refresh(entry.clone())
    })
    .await;
    entry.profile.attempted_at = Some(now());
    entry.profile.error = result.as_ref().err().copied();
    if let Ok(quota) = result {
        entry.profile.quota = Some(quota);
    }
    let mut inner = state.lock()?;
    match inner.commit_refresh(entry) {
        Ok(()) => inner.changed(&app),
        Err(AuthError::Cancelled) => {}
        Err(error) => return Err(error),
    }
    Ok(())
}
