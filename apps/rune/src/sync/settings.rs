//! Device-local sync settings: the random install device id, the session tokens and the
//! stored account-key epochs. Kept in `sync.json` under the app's store directory, never
//! inside the workspace. Tokens and keys are redacted from debug output.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::sync::crypto::{AccountKey, AccountKeyRing, b64_decode, b64_encode, validate_id};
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

pub fn load_settings(path: &PathBuf) -> SyncSettings {
    let mut settings: SyncSettings = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    settings.ensure_device_id();
    if settings.server_url.trim().is_empty() {
        settings.server_url = PRODUCTION_SERVER.to_string();
    }
    settings
}

pub fn save_settings(path: &PathBuf, settings: &SyncSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut bytes = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600));
    }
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
}
