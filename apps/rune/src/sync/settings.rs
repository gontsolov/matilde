//! Device-local sync settings: the random install device id, the session tokens and the
//! stored account-key epochs. On macOS the tokens and keys are in the login Keychain and
//! `sync.json`, under the app's store directory and never inside the workspace, only says which
//! ones exist. Elsewhere (and with an overridden store, as in tests) the file holds them all.
//! Tokens and keys are redacted from debug output.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::sync::crypto::{AccountKey, AccountKeyRing, b64_decode, b64_encode, validate_id};
use crate::keychain::{self, KeychainError};
use crate::workspace::default_store_base;

pub const PRODUCTION_SERVER: &str = "https://sync.matilde.page/v1";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredKey {
    pub key_id: u16,
    /// Base64 of the 32-byte key.
    pub key: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredKeyRing {
    pub user_id: String,
    pub current: StoredKey,
    #[serde(default)]
    pub previous: Vec<StoredKey>,
}

impl StoredKeyRing {
    pub fn from_ring(ring: &AccountKeyRing) -> Self {
        Self {
            user_id: ring.user_id.clone(),
            current: StoredKey { key_id: ring.current.id, key: b64_encode(&ring.current.key) },
            previous: ring
                .previous
                .iter()
                .map(|key| StoredKey { key_id: key.id, key: b64_encode(&key.key) })
                .collect(),
        }
    }

    pub fn to_ring(&self) -> Option<AccountKeyRing> {
        let current_bytes = b64_decode(&self.current.key)?;
        let current = AccountKey::from_bytes(self.current.key_id, &current_bytes).ok()?;
        let mut previous = Vec::new();
        for stored in &self.previous {
            let bytes = b64_decode(&stored.key)?;
            previous.push(AccountKey::from_bytes(stored.key_id, &bytes).ok()?);
        }
        AccountKeyRing::new(&self.user_id, current, previous).ok()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSettings {
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Unix seconds when the access token expires.
    #[serde(default)]
    pub access_expires_at: Option<i64>,
    #[serde(default)]
    pub key_rings: Vec<StoredKeyRing>,
    /// The Keychain holds this device's session tokens.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_in_keychain: bool,
    /// Accounts whose keys are in the Keychain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keychain_rings: Vec<String>,
    /// The Keychain could not be read, so what is missing here is unknown rather than gone.
    #[serde(skip)]
    pub keychain_unavailable: bool,
}

impl std::fmt::Debug for SyncSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncSettings")
            .field("device_id", &self.device_id)
            .field("server_url", &self.server_url)
            .field("signed_in", &self.signed_in())
            .field("user_id", &self.user_id)
            .finish()
    }
}

impl SyncSettings {
    pub fn ensure_device_id(&mut self) -> &str {
        if !validate_id(&self.device_id, "deviceId").is_ok() {
            self.device_id = uuid::Uuid::new_v4().hyphenated().to_string();
        }
        &self.device_id
    }

    pub fn base_url(&self) -> String {
        let trimmed = self.server_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            PRODUCTION_SERVER.to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn signed_in(&self) -> bool {
        self.access_token.is_some() && self.refresh_token.is_some() && self.user_id.is_some()
    }

    pub fn ring_for(&self, user_id: &str) -> Option<AccountKeyRing> {
        self.key_rings
            .iter()
            .find(|ring| ring.user_id == user_id)
            .and_then(StoredKeyRing::to_ring)
    }

    pub fn store_ring(&mut self, ring: &AccountKeyRing) {
        let stored = StoredKeyRing::from_ring(ring);
        self.key_rings.retain(|existing| existing.user_id != ring.user_id);
        self.key_rings.push(stored);
    }

    pub fn forget_ring(&mut self, user_id: &str) {
        self.key_rings.retain(|ring| ring.user_id != user_id);
    }

    pub fn clear_session(&mut self) {
        self.user_id = None;
        self.session_id = None;
        self.access_token = None;
        self.refresh_token = None;
        self.access_expires_at = None;
    }
}

/// The settings file: `sync.json` beside the per-workspace store folders.
pub fn default_settings_path() -> PathBuf {
    default_store_base().join("sync.json")
}

const SERVICE: &str = "app.matilde.sync.rune";
const SESSION: &str = "session";

/// Where secrets go. The Keychain in the app itself; memory in tests.
pub trait SecretStore {
    fn read(&self, account: &str) -> Result<Option<String>, KeychainError>;
    fn write(&self, account: &str, value: &str) -> Result<(), KeychainError>;
    fn delete(&self, account: &str) -> Result<(), KeychainError>;
}

struct LoginKeychain;

impl SecretStore for LoginKeychain {
    fn read(&self, account: &str) -> Result<Option<String>, KeychainError> {
        keychain::read(SERVICE, account)
    }
    fn write(&self, account: &str, value: &str) -> Result<(), KeychainError> {
        keychain::write(SERVICE, account, value)
    }
    fn delete(&self, account: &str) -> Result<(), KeychainError> {
        keychain::delete(SERVICE, account)
    }
}

#[derive(Serialize, Deserialize)]
struct SessionTokens {
    access: String,
    refresh: String,
}

fn system_secrets() -> Option<&'static dyn SecretStore> {
    let real = cfg!(all(target_os = "macos", not(test)))
        && std::env::var_os("MATILDE_STORE_DIRECTORY").is_none_or(|value| value.is_empty());
    real.then_some(&LoginKeychain as &dyn SecretStore)
}

fn ring_account(user_id: &str) -> String {
    format!("keys-{user_id}")
}

fn pack<T: Serialize>(value: &T) -> Option<String> {
    serde_json::to_vec(value).ok().map(|bytes| b64_encode(&bytes))
}

fn unpack<T: for<'de> Deserialize<'de>>(value: &str) -> Option<T> {
    serde_json::from_slice(&b64_decode(value)?).ok()
}

/// Whether this device is signed in, without touching the Keychain. Safe on the UI thread.
pub fn is_signed_in(path: &PathBuf) -> bool {
    let settings = read_file(path);
    settings.signed_in() || (settings.session_in_keychain && settings.user_id.is_some())
}

fn read_file(path: &PathBuf) -> SyncSettings {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The settings with their tokens and keys. May wait for the Keychain: not for the UI thread.
pub fn load_settings(path: &PathBuf) -> SyncSettings {
    load_with(path, system_secrets())
}

pub fn save_settings(path: &PathBuf, settings: &SyncSettings) -> std::io::Result<()> {
    save_with(path, settings, system_secrets())
}

fn load_with(path: &PathBuf, secrets: Option<&dyn SecretStore>) -> SyncSettings {
    let mut settings = read_file(path);
    settings.ensure_device_id();
    if settings.server_url.trim().is_empty() {
        settings.server_url = PRODUCTION_SERVER.to_string();
    }
    let Some(secrets) = secrets else { return settings };
    let plain_text = settings.access_token.is_some()
        || settings.refresh_token.is_some()
        || !settings.key_rings.is_empty();
    if settings.session_in_keychain {
        match secrets.read(SESSION) {
            Ok(value) => {
                if let Some(tokens) = value.as_deref().and_then(unpack::<SessionTokens>) {
                    settings.access_token = Some(tokens.access);
                    settings.refresh_token = Some(tokens.refresh);
                }
            }
            Err(_) => settings.keychain_unavailable = true,
        }
    }
    for user_id in settings.keychain_rings.clone() {
        match secrets.read(&ring_account(&user_id)) {
            Ok(value) => {
                if let Some(ring) = value.as_deref().and_then(unpack::<StoredKeyRing>) {
                    settings.key_rings.retain(|existing| existing.user_id != user_id);
                    settings.key_rings.push(ring);
                }
            }
            Err(_) => settings.keychain_unavailable = true,
        }
    }
    // An earlier build kept them in the file: move them over, and keep the file if that fails.
    if plain_text && !settings.keychain_unavailable {
        let _ = save_with(path, &settings, Some(secrets));
    }
    settings
}

fn save_with(
    path: &PathBuf,
    settings: &SyncSettings,
    secrets: Option<&dyn SecretStore>,
) -> std::io::Result<()> {
    let mut file = settings.clone();
    let mut obsolete = Vec::new();
    if let Some(secrets) = secrets {
        if settings.keychain_unavailable {
            return Err(std::io::Error::other(KeychainError.to_string()));
        }
        let failed = |error: KeychainError| std::io::Error::other(error.to_string());
        let before = read_file(path);
        file.session_in_keychain = false;
        match (&settings.access_token, &settings.refresh_token) {
            (Some(access), Some(refresh)) => {
                let tokens = SessionTokens { access: access.clone(), refresh: refresh.clone() };
                let value = pack(&tokens).ok_or_else(|| failed(KeychainError))?;
                secrets.write(SESSION, &value).map_err(failed)?;
                file.session_in_keychain = true;
            }
            _ if before.session_in_keychain => obsolete.push(SESSION.to_string()),
            _ => {}
        }
        file.keychain_rings.clear();
        for ring in &settings.key_rings {
            let account = ring_account(&ring.user_id);
            let value = pack(ring).ok_or_else(|| failed(KeychainError))?;
            if secrets.read(&account).map_err(failed)?.as_deref() != Some(value.as_str()) {
                secrets.write(&account, &value).map_err(failed)?;
            }
            file.keychain_rings.push(ring.user_id.clone());
        }
        obsolete.extend(
            before
                .keychain_rings
                .iter()
                .filter(|id| !file.keychain_rings.contains(id))
                .map(|id| ring_account(id)),
        );
        file.access_token = None;
        file.refresh_token = None;
        file.key_rings.clear();
    }
    write_file(path, &file)?;
    if let Some(secrets) = secrets {
        for account in obsolete {
            let _ = secrets.delete(&account);
        }
    }
    Ok(())
}

fn write_file(path: &PathBuf, settings: &SyncSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut bytes = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    let temporary = path.with_extension("json.tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    std::io::Write::write_all(&mut file, &bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    Ok(())
}

/// Round-trips a ring through the stored form (used by tests of both formats).
#[cfg(test)]
pub fn ring_key_len(ring: &StoredKeyRing) -> usize {
    b64_decode(&ring.current.key).map(|bytes| bytes.len()).unwrap_or(32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn settings_round_trip_without_exposing_tokens_in_debug() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sync.json");
        let mut settings = load_settings(&path);
        assert!(validate_id(&settings.device_id, "deviceId").is_ok());
        assert_eq!(settings.base_url(), PRODUCTION_SERVER);
        assert!(!settings.signed_in());
        let ring = crate::sync::crypto::enrollment_create("6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5").unwrap().ring;
        settings.store_ring(&ring);
        settings.user_id = Some("6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5".into());
        settings.access_token = Some("access-secret".into());
        settings.refresh_token = Some("refresh-secret".into());
        let debug = format!("{settings:?}");
        assert!(!debug.contains("access-secret"));
        assert!(!debug.contains("refresh-secret"));
        save_settings(&path, &settings).unwrap();
        let loaded = load_settings(&path);
        assert_eq!(loaded.device_id, settings.device_id);
        assert_eq!(loaded.ring_for("6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5").unwrap(), ring);
        assert!(loaded.signed_in());
        loaded.ring_for("6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5").unwrap();
        let stored = &loaded.key_rings[0];
        assert_eq!(ring_key_len(stored), 32);
        assert_eq!(stored.to_ring().unwrap(), ring);
    }

    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    #[derive(Default)]
    struct Memory {
        items: RefCell<HashMap<String, String>>,
        locked: Cell<bool>,
    }

    impl SecretStore for Memory {
        fn read(&self, account: &str) -> Result<Option<String>, KeychainError> {
            if self.locked.get() { return Err(KeychainError) }
            Ok(self.items.borrow().get(account).cloned())
        }
        fn write(&self, account: &str, value: &str) -> Result<(), KeychainError> {
            if self.locked.get() { return Err(KeychainError) }
            self.items.borrow_mut().insert(account.into(), value.into());
            Ok(())
        }
        fn delete(&self, account: &str) -> Result<(), KeychainError> {
            self.items.borrow_mut().remove(account);
            Ok(())
        }
    }

    const USER: &str = "6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5";

    fn signed_in_file(path: &PathBuf) -> crate::sync::crypto::AccountKeyRing {
        let ring = crate::sync::crypto::enrollment_create(USER).unwrap().ring;
        let mut settings = load_with(path, None);
        settings.store_ring(&ring);
        settings.user_id = Some(USER.into());
        settings.access_token = Some("access-secret".into());
        settings.refresh_token = Some("refresh-secret".into());
        save_with(path, &settings, None).unwrap();
        ring
    }

    #[test]
    fn secrets_in_an_older_file_move_to_the_keychain() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sync.json");
        let ring = signed_in_file(&path);
        let memory = Memory::default();

        let loaded = load_with(&path, Some(&memory));
        assert!(loaded.signed_in());
        let file = fs::read_to_string(&path).unwrap();
        assert!(!file.contains("secret"));
        assert!(!file.contains(&StoredKeyRing::from_ring(&ring).current.key));
        assert!(is_signed_in(&path));

        let mut again = load_with(&path, Some(&memory));
        assert_eq!(again.refresh_token.as_deref(), Some("refresh-secret"));
        assert_eq!(again.ring_for(USER).unwrap(), ring);

        again.forget_ring(USER);
        again.clear_session();
        save_with(&path, &again, Some(&memory)).unwrap();
        assert!(memory.items.borrow().is_empty(), "signing out leaves nothing behind");
        assert!(!is_signed_in(&path));
    }

    #[test]
    fn a_locked_keychain_loses_nothing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sync.json");
        signed_in_file(&path);
        let memory = Memory::default();
        memory.locked.set(true);
        assert!(load_with(&path, Some(&memory)).signed_in(), "the file keeps them until they move");
        assert!(fs::read_to_string(&path).unwrap().contains("refresh-secret"));

        memory.locked.set(false);
        load_with(&path, Some(&memory));
        memory.locked.set(true);
        let blind = load_with(&path, Some(&memory));
        assert!(!blind.signed_in());
        assert!(save_with(&path, &blind, Some(&memory)).is_err());
        assert!(is_signed_in(&path));
        memory.locked.set(false);
        assert!(load_with(&path, Some(&memory)).ring_for(USER).is_some());
    }
}
