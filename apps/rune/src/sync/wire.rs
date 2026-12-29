//! The JSON shapes of the sync server's API (server/PROTOCOL.md), shared by the HTTPS
//! transport and the in-memory fake used in tests. Nothing here holds plaintext: `ct` is
//! always ciphertext produced by `sync::crypto`.

#![allow(dead_code)] // Protocol shapes and classification helpers, mirrored from MatildeKit.
use serde::{Deserialize, Serialize};

use crate::sync::crypto::{KeysResponse, PutKeysRequest, SyncCryptoError};

fn is_false(value: &bool) -> bool {
    !*value
}

/// One change in `POST /v1/sync/push`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncWireChange {
    pub id: String,
    #[serde(rename = "type")]
    pub rtype: i64,
    pub hlc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_hlc: Option<String>,
    pub deleted: bool,
    pub key_id: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_id: Option<String>,
    /// Base64 ciphertext; absent for tombstones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ct: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub rekey: bool,
}

impl SyncWireChange {
    /// Decoded ciphertext size, for batching against the server's limits.
    pub fn ciphertext_bytes(&self) -> usize {
        self.ct.as_ref().map(|text| text.len() / 4 * 3).unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPushRequest {
    pub device_id: String,
    pub changes: Vec<SyncWireChange>,
}

/// A stored record as the server returns it (pull rows, rejected push rows).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncWireRow {
    pub id: String,
    #[serde(rename = "type")]
    pub rtype: i64,
    pub hlc: String,
    #[serde(default)]
    pub device_id: String,
    pub deleted: bool,
    pub key_id: u16,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub blob_id: Option<String>,
    #[serde(default)]
    pub seq: i64,
    #[serde(default)]
    pub ct: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPushAccepted {
    pub id: String,
    #[serde(default)]
    pub seq: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPushRejected {
    pub id: String,
    pub reason: String,
    #[serde(default)]
    pub row: Option<SyncWireRow>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPushResponse {
    #[serde(default)]
    pub accepted: Vec<SyncPushAccepted>,
    #[serde(default)]
    pub rejected: Vec<SyncPushRejected>,
    #[serde(default)]
    pub max_seq: i64,
    #[serde(default)]
    pub epoch: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPullResponse {
    #[serde(default)]
    pub rows: Vec<SyncWireRow>,
    #[serde(default)]
    pub has_more: bool,
    #[serde(default)]
    pub max_seq: i64,
    #[serde(default)]
    pub next_since: i64,
    #[serde(default)]
    pub epoch: String,
    #[serde(default)]
    pub resync: bool,
}

/// `{ "error": { "code", "message" } }` with its HTTP status. Clients act on `code`.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncServerError {
    pub status: u16,
    pub code: String,
    /// Seconds from `Retry-After` (429).
    pub retry_after: Option<f64>,
}

impl SyncServerError {
    /// Try again later with backoff (rate limits, server errors).
    pub fn is_transient(&self) -> bool {
        self.status == 429 || self.status >= 500
    }

    /// The session is gone: forget the tokens and show sign-in.
    pub fn ends_session(&self) -> bool {
        matches!(
            self.code.as_str(),
            "invalid_refresh_token" | "refresh_token_reused" | "session_revoked" | "account_deleted"
        )
    }

    /// The server no longer accepts this app build.
    pub fn needs_upgrade(&self) -> bool {
        self.status == 426 && self.code == "upgrade_required"
    }

    pub fn from_parts(status: u16, body: &str, retry_after: Option<f64>) -> Self {
        #[derive(Deserialize)]
        struct Body {
            error: Inner,
        }
        #[derive(Deserialize)]
        struct Inner {
            code: String,
        }
        let code = serde_json::from_str::<Body>(body)
            .map(|parsed| parsed.error.code)
            .unwrap_or_else(|_| {
                if status >= 500 {
                    "internal_error".to_string()
                } else {
                    format!("http_{status}")
                }
            });
        Self { status, code, retry_after }
    }
}

impl std::fmt::Display for SyncServerError {
    /// Never includes the server's message, which could echo request details.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SyncServerError({}, {})", self.status, self.code)
    }
}

impl std::error::Error for SyncServerError {}

#[derive(Clone, Debug)]
pub enum SyncError {
    Server(SyncServerError),
    Transport(String),
    Protocol(&'static str),
    Crypto(SyncCryptoError),
    /// A row uses an account-key epoch this device doesn't have: fetch `/v1/keys` and rebuild the ring.
    UnknownKey(u16),
    /// A local workspace or database problem. The message never contains note content.
    Local(String),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Server(error) => write!(f, "{error}"),
            Self::Transport(detail) => write!(f, "sync transport error: {detail}"),
            Self::Protocol(detail) => write!(f, "sync protocol error: {detail}"),
            Self::Crypto(error) => write!(f, "{error}"),
            Self::UnknownKey(id) => write!(f, "unknown account key {id}"),
            Self::Local(detail) => write!(f, "local sync error: {detail}"),
        }
    }
}

impl std::error::Error for SyncError {}

impl From<SyncCryptoError> for SyncError {
    fn from(error: SyncCryptoError) -> Self {
        match error {
            SyncCryptoError::UnknownKey(id) => SyncError::UnknownKey(id),
            other => SyncError::Crypto(other),
        }
    }
}

impl From<crate::workspace::WorkspaceError> for SyncError {
    fn from(error: crate::workspace::WorkspaceError) -> Self {
        SyncError::Local(error.to_string())
    }
}

impl From<rusqlite::Error> for SyncError {
    fn from(error: rusqlite::Error) -> Self {
        SyncError::Local(error.to_string())
    }
}

impl From<std::io::Error> for SyncError {
    fn from(error: std::io::Error) -> Self {
        SyncError::Local(error.to_string())
    }
}

impl From<serde_json::Error> for SyncError {
    fn from(_: serde_json::Error) -> Self {
        SyncError::Protocol("malformed json")
    }
}

/// The server limits the client batches against (server/src/limits.ts).
pub struct SyncLimits;

impl SyncLimits {
    pub const PUSH_MAX_CHANGES: usize = 200;
    /// The server allows 4 MiB of decoded ciphertext per push; stay under it with room for rounding.
    pub const PUSH_MAX_CIPHERTEXT_BYTES: usize = 3_800_000;
    pub const RECORD_MAX_CIPHERTEXT_BYTES: usize = 3_000_000;
    pub const PULL_PAGE_SIZE: i64 = 500;
    pub const BLOB_MAX_BYTES: usize = 64 * 1024 * 1024;
}

/// The client side of the protocol.
pub trait SyncTransport {
    fn push(&self, changes: &[SyncWireChange]) -> Result<SyncPushResponse, SyncError>;
    fn pull(&self, since: i64, limit: i64) -> Result<SyncPullResponse, SyncError>;
    fn upload_blob(&self, id: &str, data: &[u8]) -> Result<(), SyncError>;
    fn download_blob(&self, id: &str) -> Result<Vec<u8>, SyncError>;
    fn keys(&self) -> Result<KeysResponse, SyncError>;
    fn put_keys(&self, request: &PutKeysRequest) -> Result<(), SyncError>;
}

/// `GET/PUT /v1/keys` helpers shared by transports that decode JSON bodies.
pub fn parse_keys_response(body: &str) -> Result<KeysResponse, SyncError> {
    serde_json::from_str(body).map_err(|_| SyncError::Protocol("malformed keys response"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shapes_match_the_protocol_fixtures() {
        let push: SyncPushResponse = serde_json::from_str(
            r#"{"accepted":[{"id":"a1b2c3d4-e5f6-4a07-8b18-c29d3e4f5a60","seq":41}],
                "rejected":[{"id":"b2c3d4e5-f6a7-4b18-8c29-d3e4f5a6b701","reason":"conflict",
                  "row":{"id":"b2c3d4e5-f6a7-4b18-8c29-d3e4f5a6b701","type":2,"hlc":"1763500000000.00042.0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6",
                    "deviceId":"0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6","deleted":false,"keyId":1,"size":1234,"blobId":null,"seq":40,"ct":"AQAB"}}],
                "maxSeq":41,"epoch":"e1"}"#,
        )
        .unwrap();
        assert_eq!(push.accepted.len(), 1);
        assert_eq!(push.rejected[0].reason, "conflict");
        assert_eq!(push.rejected[0].row.as_ref().unwrap().key_id, 1);
        assert!(push.rejected[0].row.as_ref().unwrap().ct.is_some());

        let push_body = serde_json::to_value(SyncPushRequest {
            device_id: "dev".into(),
            changes: vec![SyncWireChange {
                id: "id".into(), rtype: 2, hlc: "hlc".into(), base_hlc: Some("base".into()), deleted: false,
                key_id: 1, blob_id: None, ct: Some("AAAA".into()), rekey: false,
            }],
        })
        .unwrap();
        assert_eq!(push_body["changes"][0]["keyId"], 1);
        assert_eq!(push_body["changes"][0]["baseHlc"], "base");
        assert_eq!(push_body["changes"][0]["type"], 2);
        assert!(push_body["changes"][0].get("blobId").is_none());
        assert!(push_body["changes"][0].get("rekey").is_none());
        assert_eq!(push_body["deviceId"], "dev");

        let pull: SyncPullResponse = serde_json::from_str(
            r#"{"rows":[],"hasMore":false,"maxSeq":0,"nextSince":0,"epoch":"e1","resync":true}"#,
        )
        .unwrap();
        assert!(pull.resync);
    }

    #[test]
    fn server_errors_parse_code_and_classify() {
        let error = SyncServerError::from_parts(429, r#"{"error":{"code":"rate_limited","message":"slow down"}}"#, Some(30.0));
        assert_eq!(error.code, "rate_limited");
        assert!(error.is_transient());
        assert!(!error.ends_session());
        assert!(!error.to_string().contains("slow down"));
        let gone = SyncServerError::from_parts(401, r#"{"error":{"code":"session_revoked","message":"x"}}"#, None);
        assert!(gone.ends_session());
        let broken = SyncServerError::from_parts(503, "not json", None);
        assert_eq!(broken.code, "internal_error");
        assert!(broken.is_transient());
        let upgrade = SyncServerError::from_parts(426, r#"{"error":{"code":"upgrade_required"}}"#, None);
        assert!(upgrade.needs_upgrade());
    }
}
