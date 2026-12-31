//! Separate from the usage database, settings, import and backup paths.
use super::model::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Book {
    pub accounts: Vec<Entry>,
    pub selected_id: Option<String>,
    pub preferences: Preferences,
}

impl Book {
    pub fn get(&self, id: &str) -> Result<&Entry> {
        self.accounts
            .iter()
            .find(|a| a.profile.id == id)
            .ok_or(AuthError::InvalidRequest)
    }

    pub fn connect(&mut self, mut entry: Entry, target: Option<&str>) -> Result<String> {
        if let Some(target) = target {
            let old = self.get(target)?;
            if !old.same_user(&entry) {
                return Err(AuthError::DifferentAccount);
            }
        }
        if let Some(old) = self.accounts.iter_mut().find(|a| a.same_user(&entry)) {
            // Linking a local login must not discard an independently authorized session.
            if !old.profile.linked && entry.profile.linked {
                return Err(AuthError::InvalidRequest);
            }
            entry.profile.id.clone_from(&old.profile.id);
            entry.generation = old.generation + 1;
            if entry.profile.quota.is_none() {
                entry.profile.quota.clone_from(&old.profile.quota);
            }
            *old = entry;
            Ok(old.profile.id.clone())
        } else {
            if self.selected_id.is_none() && entry.profile.provider.supports_quota() {
                self.selected_id = Some(entry.profile.id.clone());
            }
            let id = entry.profile.id.clone();
            self.accounts.push(entry);
            Ok(id)
        }
    }

    pub fn select(&mut self, id: &str) -> Result<()> {
        if !self.get(id)?.profile.provider.supports_quota() {
            return Err(AuthError::InvalidRequest);
        }
        self.selected_id = Some(id.to_owned());
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        self.get(id)?;
        self.accounts.retain(|a| a.profile.id != id);
        if self.selected_id.as_deref() == Some(id) {
            self.selected_id = self
                .accounts
                .iter()
                .find(|a| a.profile.provider.supports_quota())
                .map(|a| a.profile.id.clone());
        }
        Ok(())
    }
}

pub(super) struct Store {
    path: PathBuf,
    book: Result<Book>,
}

impl Store {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("accounts-v1.dat");
        let book = match std::fs::read(&path) {
            Ok(bytes) => protect(bytes, false)
                .and_then(|data| serde_json::from_slice(&data).map_err(|_| AuthError::Storage)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
            Err(_) => Err(AuthError::Storage),
        };
        Self { path, book }
    }

    pub fn read(&self) -> Result<&Book> {
        self.book.as_ref().map_err(|e| *e)
    }

    pub fn update<T>(&mut self, change: impl FnOnce(&mut Book) -> Result<T>) -> Result<T> {
        // Never replace a damaged file with an empty store, and never publish a
        // change to either window until the atomic rename succeeds.
        let mut next = self.read()?.clone();
        let result = change(&mut next)?;
        let bytes = serde_json::to_vec(&next).map_err(|_| AuthError::Storage)?;
        let protected = protect(bytes, true)?;
        crate::config::atomic_write(&self.path, &protected).map_err(|_| AuthError::Storage)?;
        self.book = Ok(next);
        Ok(result)
    }
}

// tempfile::NamedTempFile in atomic_write creates the replacement with mode 0600.
#[cfg(not(windows))]
fn protect(bytes: Vec<u8>, _encrypt: bool) -> Result<Vec<u8>> {
    Ok(bytes)
}

#[cfg(windows)]
fn protect(mut bytes: Vec<u8>, encrypt: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(|_| AuthError::Storage)?,
        pbData: bytes.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input lives through the call. DPAPI returns an owned LocalAlloc
    // buffer on success, copied and released below. Scope is the current user.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(AuthError::Storage);
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
