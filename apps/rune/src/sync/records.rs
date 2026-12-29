//! The portable sync record model (SYNC-02): hybrid logical clocks, derived ids, canonical
//! JSON, typed payloads and the framed plaintext (SYNC-07), matching
//! `packages/MatildeKit/Sources/MatildeKit/Records/` and `Sync/SyncCodec.swift`.

#![allow(dead_code)] // Portable record model, mirrored from MatildeKit; payloads are kept for parity.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::sync::crypto::{
    self, CryptoResult, RecordContext, SyncCryptoError, b64_decode, b64_encode,
};

// MARK: - HLC

/// Hybrid logical clock value `<ms:13>.<counter:5>.<deviceID>`. Fixed widths make string
/// order equal clock order, which is how the server compares them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Hlc {
    pub millis: u64,
    pub counter: u32,
    pub device: String,
}

pub const HLC_MAX_COUNTER: u32 = 99_999;

impl Hlc {
    pub fn new(millis: u64, counter: u32, device: &str) -> Self {
        assert!(millis <= 9_999_999_999_999);
        assert!(counter <= HLC_MAX_COUNTER);
        assert!(is_canonical_uuid(device), "HLC device must be a lowercase UUID");
        Self { millis, counter, device: device.to_string() }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.split('.');
        let millis = parts.next()?;
        let counter = parts.next()?;
        let device = parts.next()?;
        if parts.next().is_some()
            || millis.len() != 13
            || counter.len() != 5
            || !millis.bytes().all(|b| b.is_ascii_digit())
            || !counter.bytes().all(|b| b.is_ascii_digit())
            || !is_canonical_uuid(device)
        {
            return None;
        }
        let millis: u64 = millis.parse().ok()?;
        let counter: u32 = counter.parse().ok()?;
        if counter > HLC_MAX_COUNTER {
            return None;
        }
        Some(Self { millis, counter, device: device.to_string() })
    }
}

impl std::fmt::Display for Hlc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:013}.{:05}.{}", self.millis, self.counter, self.device)
    }
}

impl PartialOrd for Hlc {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Hlc {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.millis, self.counter, &self.device).cmp(&(other.millis, other.counter, &other.device))
    }
}

impl Serialize for Hlc {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Hlc {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Hlc::parse(&raw).ok_or_else(|| serde::de::Error::custom("Malformed HLC"))
    }
}

/// Issues monotonically increasing HLCs for one device.
#[derive(Clone, Debug)]
pub struct HybridClock {
    pub device: String,
    pub last: Option<Hlc>,
}

impl HybridClock {
    pub fn new(device: &str) -> Self {
        Self { device: device.to_string(), last: None }
    }

    /// A new local event. Never goes backwards, even if the wall clock does.
    pub fn next(&mut self, now_ms: i64) -> Hlc {
        let wall = now_ms.max(0) as u64;
        let value = match &self.last {
            Some(last) if last.millis >= wall => {
                if last.counter < HLC_MAX_COUNTER {
                    Hlc::new(last.millis, last.counter + 1, &self.device)
                } else {
                    Hlc::new(last.millis + 1, 0, &self.device)
                }
            }
            _ => Hlc::new(wall, 0, &self.device),
        };
        self.last = Some(value.clone());
        value
    }

    /// Fold in a clock seen on another device, so the next local write orders after it.
    pub fn observe(&mut self, remote: &Hlc) {
        match &self.last {
            None => {
                self.last = Some(Hlc::new(remote.millis, remote.counter, &self.device));
            }
            Some(last) if (remote.millis, remote.counter) > (last.millis, last.counter) => {
                self.last = Some(Hlc::new(remote.millis, remote.counter, &self.device));
            }
            _ => {}
        }
    }
}

// MARK: - Ids

fn is_canonical_uuid(value: &str) -> bool {
    value.len() == 36
        && value == value.to_lowercase()
        && uuid::Uuid::parse_str(value)
            .map(|parsed| parsed.hyphenated().to_string() == value)
            .unwrap_or(false)
}

/// Record ids: lowercase canonical UUIDs (part of the encryption's associated data).
pub struct SyncId;

impl SyncId {
    /// Namespace for name-based ids (UUID version 5, RFC 9562).
    pub const NAMESPACE: [u8; 16] = [
        0x6d, 0x61, 0x74, 0x6c, 0x64, 0x65, 0x53, 0x79, 0x6e, 0x63, 0x2d, 0x72, 0x65, 0x63, 0x6f, 0x72,
    ];

    pub fn is_canonical(value: &str) -> bool {
        is_canonical_uuid(value)
    }

    /// An existing Matilde UUID (stored uppercase) as a record id; None if it is not a UUID.
    pub fn canonical(value: &str) -> Option<String> {
        uuid::Uuid::parse_str(value)
            .ok()
            .map(|parsed| parsed.hyphenated().to_string())
    }

    /// A deterministic id for records that have no UUID of their own (a draft's body, a
    /// folder path). Two devices migrating the same data derive the same id.
    pub fn derived(kind: &str, key: &str) -> String {
        let normalized: String = format!("{kind}:{key}").nfc().collect();
        let mut hasher = Sha1::new();
        hasher.update(Self::NAMESPACE);
        hasher.update(normalized.as_bytes());
        let digest = hasher.finalize();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0F) | 0x50;
        bytes[8] = (bytes[8] & 0x3F) | 0x80;
        uuid::Uuid::from_bytes(bytes).hyphenated().to_string()
    }
}

// MARK: - Record types

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SyncRecordType {
    Draft = 1,
    Body = 2,
    Snapshot = 3,
    Stash = 4,
    Asset = 5,
    Comment = 6,
    Thread = 7,
    Message = 8,
    ReadMarker = 9,
    Trashed = 10,
    Settings = 11,
    Folder = 12,
}

impl SyncRecordType {
    pub fn from_raw(raw: i64) -> Option<Self> {
        Some(match raw {
            1 => Self::Draft,
            2 => Self::Body,
            3 => Self::Snapshot,
            4 => Self::Stash,
            5 => Self::Asset,
            6 => Self::Comment,
            7 => Self::Thread,
            8 => Self::Message,
            9 => Self::ReadMarker,
            10 => Self::Trashed,
            11 => Self::Settings,
            12 => Self::Folder,
            _ => return None,
        })
    }

    pub fn raw(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Body => "body",
            Self::Snapshot => "snapshot",
            Self::Stash => "stash",
            Self::Asset => "asset",
            Self::Comment => "comment",
            Self::Thread => "thread",
            Self::Message => "message",
            Self::ReadMarker => "readMarker",
            Self::Trashed => "trashed",
            Self::Settings => "settings",
            Self::Folder => "folder",
        }
    }

    /// Body-like types use compare-and-swap on the server; everything else is LWW by HLC.
    pub fn uses_compare_and_swap(self) -> bool {
        matches!(self, Self::Body | Self::Stash)
    }
}

// MARK: - Canonical JSON

/// A JSON value with a canonical encoding (sorted object keys), so that hashing, field-level
/// merging and the plaintext bytes are the same on every device.
#[derive(Clone, Debug, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            Self::Object(value) => Some(value),
            _ => None,
        }
    }

    /// Canonical bytes: sorted keys, no escaped slashes.
    pub fn canonical(&self) -> String {
        let mut out = String::new();
        self.write_canonical(&mut out);
        out
    }

    fn write_canonical(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Number(value) => write_number(*value, out),
            Self::String(value) => write_json_string(value, out),
            Self::Array(values) => {
                out.push('[');
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    value.write_canonical(out);
                }
                out.push(']');
            }
            Self::Object(fields) => {
                out.push('{');
                for (index, (key, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write_json_string(key, out);
                    out.push(':');
                    value.write_canonical(out);
                }
                out.push('}');
            }
        }
    }

    /// Hex SHA-256 of the canonical encoding (local change detection; never sent in clear).
    pub fn digest(&self) -> String {
        let digest = Sha256::digest(self.canonical().as_bytes());
        let mut hex = String::with_capacity(64);
        for byte in digest {
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    pub fn from_serde(value: &serde_json::Value) -> Self {
        match value {
            serde_json::Value::Null => Self::Null,
            serde_json::Value::Bool(flag) => Self::Bool(*flag),
            serde_json::Value::Number(number) => Self::Number(number.as_f64().unwrap_or(0.0)),
            serde_json::Value::String(text) => Self::String(text.clone()),
            serde_json::Value::Array(values) => Self::Array(values.iter().map(Self::from_serde).collect()),
            serde_json::Value::Object(fields) => Self::Object(
                fields.iter().map(|(key, value)| (key.clone(), Self::from_serde(value))).collect(),
            ),
        }
    }

    pub fn to_serde(&self) -> serde_json::Value {
        match self {
            Self::Null => serde_json::Value::Null,
            Self::Bool(flag) => serde_json::Value::Bool(*flag),
            // Whole numbers stay whole, or integer fields could not be read back.
            Self::Number(value) if value.fract() == 0.0 && value.abs() < 9e15 => {
                serde_json::Value::Number((*value as i64).into())
            }
            Self::Number(value) => serde_json::Number::from_f64(*value)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
            Self::String(text) => serde_json::Value::String(text.clone()),
            Self::Array(values) => serde_json::Value::Array(values.iter().map(Self::to_serde).collect()),
            Self::Object(fields) => serde_json::Value::Object(
                fields.iter().map(|(key, value)| (key.clone(), value.to_serde())).collect(),
            ),
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        serde_json::from_str::<serde_json::Value>(raw).ok().map(|value| Self::from_serde(&value))
    }
}

fn write_number(value: f64, out: &mut String) {
    if !value.is_finite() {
        out.push_str("null");
    } else if value == 0.0 {
        out.push('0');
    } else if value.fract() == 0.0 && value.abs() < 1e15 {
        let _ = write!(out, "{}", value as i64);
    } else {
        let text = format!("{value}");
        out.push_str(&text);
    }
}

fn write_json_string(value: &str, out: &mut String) {
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Serializes a payload struct into its record fields.
pub fn payload_fields<T: Serialize>(payload: &T) -> Result<BTreeMap<String, JsonValue>, ModelError> {
    let value = serde_json::to_value(payload).map_err(|_| ModelError::InvalidPayload)?;
    match JsonValue::from_serde(&value) {
        JsonValue::Object(fields) => Ok(fields),
        _ => Err(ModelError::InvalidPayload),
    }
}

/// Decodes record fields back into a payload struct.
pub fn payload_from_fields<T: for<'de> Deserialize<'de>>(
    fields: &BTreeMap<String, JsonValue>,
) -> Result<T, ModelError> {
    let value = JsonValue::Object(fields.clone()).to_serde();
    serde_json::from_value(value).map_err(|_| ModelError::InvalidPayload)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    InvalidPayload,
    UnsupportedSchema(i32),
    MissingFields,
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPayload => write!(f, "invalid sync payload"),
            Self::UnsupportedSchema(version) => write!(f, "unsupported record schema {version}"),
            Self::MissingFields => write!(f, "missing record fields"),
        }
    }
}

impl std::error::Error for ModelError {}

// MARK: - Payloads

/// A draft's identity, place and metadata. Its text is a separate `body` record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftPayload {
    pub path: String,
    pub family: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<f64>,
}

/// A draft's Markdown text (compare-and-swap on the server).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BodyPayload {
    pub draft: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotPayload {
    pub source: String,
    pub child: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashPayload {
    pub family: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetPayload {
    pub path: String,
    pub size: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentPayload {
    pub draft: String,
    pub body: String,
    pub location: i64,
    pub length: i64,
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
    pub created: f64,
    pub modified: f64,
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPayload {
    pub review: String,
    pub draft: String,
    pub review_created: f64,
    pub model: String,
    pub revision: String,
    pub stale: bool,
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
    pub explanation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    pub location: i64,
    pub length: i64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_initiated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrite_quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrite_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_replacement: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePayload {
    pub thread: String,
    pub index: i64,
    pub role: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadMarkerPayload {
    pub thread: String,
    pub unread: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashedPayload {
    pub draft: String,
    pub path: String,
    pub family: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderPayload {
    pub path: String,
}

// MARK: - SyncRecord

/// One version of one record: the cleartext envelope plus, unless it is a tombstone, the
/// fields that go into the encrypted plaintext.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncRecord {
    pub id: String,
    pub rtype: SyncRecordType,
    pub hlc: Hlc,
    /// The server version this edit started from (CAS types); None for a record never seen.
    pub base_hlc: Option<Hlc>,
    pub deleted: bool,
    pub schema_version: i32,
    pub fields: BTreeMap<String, JsonValue>,
    pub field_hlcs: BTreeMap<String, Hlc>,
}

pub const SYNC_RECORD_SCHEMA_VERSION: i32 = 1;

impl SyncRecord {
    pub fn new(
        id: &str,
        rtype: SyncRecordType,
        hlc: Hlc,
        base_hlc: Option<Hlc>,
        deleted: bool,
        fields: BTreeMap<String, JsonValue>,
        field_hlcs: BTreeMap<String, Hlc>,
    ) -> Self {
        Self {
            id: id.to_string(),
            rtype,
            hlc,
            base_hlc,
            deleted,
            schema_version: SYNC_RECORD_SCHEMA_VERSION,
            fields,
            field_hlcs,
        }
    }

    pub fn tombstone(id: &str, rtype: SyncRecordType, hlc: Hlc) -> Self {
        Self::new(id, rtype, hlc, None, true, BTreeMap::new(), BTreeMap::new())
    }

    /// The bytes SYNC-06 encrypts into `ct`; None for tombstones.
    pub fn plaintext(&self) -> Option<Vec<u8>> {
        if self.deleted {
            return None;
        }
        let mut field_hlcs: BTreeMap<String, JsonValue> = BTreeMap::new();
        for (key, hlc) in &self.field_hlcs {
            field_hlcs.insert(key.clone(), JsonValue::String(hlc.to_string()));
        }
        let mut root: BTreeMap<String, JsonValue> = BTreeMap::new();
        root.insert("fieldHlcs".into(), JsonValue::Object(field_hlcs));
        root.insert("fields".into(), JsonValue::Object(self.fields.clone()));
        root.insert("v".into(), JsonValue::Number(self.schema_version as f64));
        Some(JsonValue::Object(root).canonical().into_bytes())
    }

    /// Rebuild a record from a (decrypted) envelope and plaintext.
    pub fn decode(
        id: &str,
        rtype: SyncRecordType,
        hlc: Hlc,
        deleted: bool,
        plaintext: Option<&[u8]>,
    ) -> Result<Self, ModelError> {
        if deleted {
            return Ok(Self::tombstone(id, rtype, hlc));
        }
        let plaintext = plaintext.ok_or(ModelError::MissingFields)?;
        let text = std::str::from_utf8(plaintext).map_err(|_| ModelError::InvalidPayload)?;
        let root = JsonValue::parse(text).ok_or(ModelError::InvalidPayload)?;
        let object = root.as_object().ok_or(ModelError::InvalidPayload)?;
        let version = object
            .get("v")
            .and_then(JsonValue::as_f64)
            .map(|value| value as i32)
            .ok_or(ModelError::InvalidPayload)?;
        if version > SYNC_RECORD_SCHEMA_VERSION {
            return Err(ModelError::UnsupportedSchema(version));
        }
        let fields = match object.get("fields") {
            Some(JsonValue::Object(fields)) => fields.clone(),
            _ => return Err(ModelError::InvalidPayload),
        };
        let mut field_hlcs = BTreeMap::new();
        if let Some(JsonValue::Object(clocks)) = object.get("fieldHlcs") {
            for (key, value) in clocks {
                let raw = value.as_str().ok_or(ModelError::InvalidPayload)?;
                let hlc = Hlc::parse(raw).ok_or(ModelError::InvalidPayload)?;
                field_hlcs.insert(key.clone(), hlc);
            }
        }
        Ok(Self::new(id, rtype, hlc, None, false, fields, field_hlcs))
    }

    pub fn payload<T: for<'de> Deserialize<'de>>(&self) -> Result<T, ModelError> {
        payload_from_fields(&self.fields)
    }

    pub fn envelope(&self) -> SyncEnvelope {
        SyncEnvelope {
            id: self.id.clone(),
            rtype: self.rtype.raw(),
            hlc: self.hlc.to_string(),
            base_hlc: if self.rtype.uses_compare_and_swap() {
                self.base_hlc.as_ref().map(ToString::to_string)
            } else {
                None
            },
            deleted: self.deleted,
        }
    }

    pub fn context(&self, user_id: &str) -> RecordContext {
        RecordContext::new(user_id, &self.id, self.rtype.raw(), &self.hlc.to_string(), self.deleted)
    }
}

/// The cleartext part of a push change (wire format lives in `wire.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncEnvelope {
    pub id: String,
    #[serde(rename = "type")]
    pub rtype: u8,
    pub hlc: String,
    pub base_hlc: Option<String>,
    pub deleted: bool,
}

// MARK: - Framed plaintext (SYNC-07)

pub const FRAME_DEFLATE: u8 = 0x01;
pub const FRAME_BLOB_REFERENCE: u8 = 0x02;
pub const FRAME_JSON: u8 = b'{';
pub const FRAME_COMPRESSION_THRESHOLD: usize = 256;
pub const FRAME_MAX_INFLATED_BYTES: usize = 96 * 1024 * 1024;
pub const BLOB_FIELD: &str = "blob";
pub const BLOB_KEY_FIELD: &str = "blobKey";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    MalformedFrame,
    BlobMismatch,
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedFrame => write!(f, "malformed sync frame"),
            Self::BlobMismatch => write!(f, "blob reference mismatch"),
        }
    }
}

impl std::error::Error for CodecError {}

/// A blob that holds a record's framed plaintext because it is too large for a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncBlobReference {
    pub blob: String,
    pub key: [u8; crypto::KEY_SIZE],
    pub size: u64,
}

impl SyncBlobReference {
    /// Canonical JSON: `{"blob":"…","key":"<base64>","size":N}`.
    pub fn canonical(&self) -> String {
        let mut root = BTreeMap::new();
        root.insert("blob".to_string(), JsonValue::String(self.blob.clone()));
        root.insert("key".to_string(), JsonValue::String(b64_encode(&self.key)));
        root.insert("size".to_string(), JsonValue::Number(self.size as f64));
        JsonValue::Object(root).canonical()
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let root = JsonValue::parse(raw)?;
        let object = root.as_object()?;
        let blob = object.get("blob")?.as_str()?.to_string();
        let key = b64_decode(object.get("key")?.as_str()?)?;
        let size = object.get("size")?.as_f64()? as u64;
        let mut key_bytes = [0u8; crypto::KEY_SIZE];
        if key.len() != crypto::KEY_SIZE {
            return None;
        }
        key_bytes.copy_from_slice(&key);
        Some(Self { blob, key: key_bytes, size })
    }
}

/// Frames a plaintext, compressing it with raw DEFLATE when that pays off.
pub fn frame_plaintext(plaintext: &[u8], compress: bool) -> Vec<u8> {
    if compress && plaintext.len() >= FRAME_COMPRESSION_THRESHOLD {
        if let Ok(packed) = deflate_raw(plaintext) {
            if packed.len() + 1 < plaintext.len() - plaintext.len() / 10 {
                let mut out = Vec::with_capacity(packed.len() + 1);
                out.push(FRAME_DEFLATE);
                out.extend_from_slice(&packed);
                return out;
            }
        }
    }
    plaintext.to_vec()
}

/// Reads a `{` or 0x01 frame back into the record's JSON.
pub fn unframe_plaintext(framed: &[u8]) -> Result<Vec<u8>, CodecError> {
    match framed.first() {
        Some(&FRAME_JSON) => Ok(framed.to_vec()),
        Some(&FRAME_DEFLATE) => inflate_raw(&framed[1..]),
        _ => Err(CodecError::MalformedFrame),
    }
}

fn deflate_raw(data: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    encoder.finish()
}

fn inflate_raw(data: &[u8]) -> Result<Vec<u8>, CodecError> {
    let decoder = DeflateDecoder::new(data);
    let mut out = Vec::new();
    let mut limited = decoder.take((FRAME_MAX_INFLATED_BYTES + 1) as u64);
    limited.read_to_end(&mut out).map_err(|_| CodecError::MalformedFrame)?;
    if out.len() > FRAME_MAX_INFLATED_BYTES {
        return Err(CodecError::MalformedFrame);
    }
    Ok(out)
}

pub fn reference_frame(reference: &SyncBlobReference) -> Vec<u8> {
    let mut out = vec![FRAME_BLOB_REFERENCE];
    out.extend_from_slice(reference.canonical().as_bytes());
    out
}

/// The blob reference in a 0x02 frame, or None for an inline frame.
pub fn reference_in_frame(framed: &[u8]) -> Result<Option<SyncBlobReference>, CodecError> {
    if framed.first() != Some(&FRAME_BLOB_REFERENCE) {
        return Ok(None);
    }
    let text = std::str::from_utf8(&framed[1..]).map_err(|_| CodecError::MalformedFrame)?;
    let reference = SyncBlobReference::parse(text).ok_or(CodecError::MalformedFrame)?;
    crypto::validate_id(&reference.blob, "blob").map_err(|_| CodecError::MalformedFrame)?;
    Ok(Some(reference))
}

// MARK: - Merge (SYNC-07, SyncMerge.swift)

/// What this device knows about one record.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncLocalState {
    pub hlc: Hlc,
    /// The version the server last acknowledged or delivered.
    pub server_hlc: Option<Hlc>,
    pub deleted: bool,
    /// The current version with its fields; None when the entity cannot be read right now.
    pub record: Option<SyncRecord>,
}

impl SyncLocalState {
    pub fn pending(&self) -> bool {
        self.server_hlc.as_ref() != Some(&self.hlc)
    }
}

/// One instruction for the local store.
#[derive(Clone, Debug, PartialEq)]
pub enum SyncStep {
    /// Make the local entity match `record` (delete it for a tombstone) and remember `server`.
    Write { record: SyncRecord, server: Hlc },
    /// Only remember that the server now holds `server` (the local version stays pending).
    Acknowledge { id: String, server: Hlc },
    /// Keep this body's text as a new draft branched from the body's draft.
    ConflictCopy(SyncRecord),
}

impl SyncStep {
    pub fn record_id(&self) -> &str {
        match self {
            Self::Write { record, .. } => &record.id,
            Self::Acknowledge { id, .. } => id,
            Self::ConflictCopy(record) => &record.id,
        }
    }
}

pub const STASH_SEPARATOR: &str = "\n\n";

/// Pure resolution of a server version against the local copy (rules in docs/sync-client.md).
pub fn resolve(
    local: Option<&SyncLocalState>,
    remote: &SyncRecord,
    new_hlc: &mut dyn FnMut() -> Hlc,
) -> Vec<SyncStep> {
    let Some(local) = local else {
        return vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }];
    };
    if local.hlc == remote.hlc {
        return if local.server_hlc.as_ref() == Some(&remote.hlc) {
            Vec::new()
        } else {
            vec![SyncStep::Acknowledge { id: remote.id.clone(), server: remote.hlc.clone() }]
        };
    }
    // A version we already know the server has (our pending edit builds on it): nothing new.
    if local.server_hlc.as_ref() == Some(&remote.hlc) {
        return Vec::new();
    }
    if !local.pending() {
        // Newer server version: take it. Older (the server lost ours): push ours again.
        return if remote.hlc > local.hlc {
            vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }]
        } else {
            vec![SyncStep::Acknowledge { id: remote.id.clone(), server: remote.hlc.clone() }]
        };
    }
    if remote.rtype.uses_compare_and_swap() {
        resolve_compare_and_swap(local, remote, new_hlc)
    } else {
        resolve_last_writer_wins(local, remote, new_hlc)
    }
}

fn newer_wins(local: &SyncLocalState, remote: &SyncRecord) -> Vec<SyncStep> {
    if remote.hlc > local.hlc {
        vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }]
    } else {
        vec![SyncStep::Acknowledge { id: remote.id.clone(), server: remote.hlc.clone() }]
    }
}

fn resolve_last_writer_wins(
    local: &SyncLocalState,
    remote: &SyncRecord,
    new_hlc: &mut dyn FnMut() -> Hlc,
) -> Vec<SyncStep> {
    if local.deleted || remote.deleted {
        return newer_wins(local, remote);
    }
    let Some(current) = &local.record else {
        return vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }];
    };
    let merged = merge_fields(current, remote);
    if merged.0 == remote.fields {
        return vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }];
    }
    if merged.0 == current.fields && local.hlc > remote.hlc {
        return vec![SyncStep::Acknowledge { id: remote.id.clone(), server: remote.hlc.clone() }];
    }
    let record = SyncRecord::new(
        &remote.id,
        remote.rtype,
        new_hlc(),
        Some(remote.hlc.clone()),
        false,
        merged.0,
        merged.1,
    );
    vec![SyncStep::Write { record, server: remote.hlc.clone() }]
}

fn resolve_compare_and_swap(
    local: &SyncLocalState,
    remote: &SyncRecord,
    new_hlc: &mut dyn FnMut() -> Hlc,
) -> Vec<SyncStep> {
    let is_body = remote.rtype == SyncRecordType::Body;
    match (local.deleted, remote.deleted) {
        (true, true) => vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }],
        (false, true) => {
            // Deleted elsewhere, edited here.
            if !is_body {
                return vec![SyncStep::Acknowledge { id: remote.id.clone(), server: remote.hlc.clone() }];
            }
            match &local.record {
                Some(current) if !is_empty_text(current) => vec![
                    SyncStep::ConflictCopy(current.clone()),
                    SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() },
                ],
                _ => vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }],
            }
        }
        (true, false) => {
            // Deleted here, edited elsewhere.
            if !is_body {
                return vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }];
            }
            if is_empty_text(remote) {
                vec![SyncStep::Acknowledge { id: remote.id.clone(), server: remote.hlc.clone() }]
            } else {
                vec![
                    SyncStep::ConflictCopy(remote.clone()),
                    SyncStep::Acknowledge { id: remote.id.clone(), server: remote.hlc.clone() },
                ]
            }
        }
        (false, false) => {
            let Some(current) = &local.record else {
                return vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }];
            };
            if current.fields.get("text") == remote.fields.get("text") || is_empty_text(current) {
                return vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }];
            }
            if is_body {
                return vec![
                    SyncStep::ConflictCopy(current.clone()),
                    SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() },
                ];
            }
            let (Some(mine), Some(theirs)) = (
                current.fields.get("text").and_then(JsonValue::as_str),
                remote.fields.get("text").and_then(JsonValue::as_str),
            ) else {
                return vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }];
            };
            if theirs.is_empty() || theirs.contains(mine) {
                return vec![SyncStep::Write { record: remote.clone(), server: remote.hlc.clone() }];
            }
            let mut fields = remote.fields.clone();
            let text = if mine.contains(theirs) {
                mine.to_string()
            } else {
                format!("{theirs}{STASH_SEPARATOR}{mine}")
            };
            fields.insert("text".into(), JsonValue::String(text));
            let hlc = new_hlc();
            let mut clocks = remote.field_hlcs.clone();
            clocks.insert("text".into(), hlc.clone());
            let record = SyncRecord::new(&remote.id, remote.rtype, hlc, Some(remote.hlc.clone()), false, fields, clocks);
            vec![SyncStep::Write { record, server: remote.hlc.clone() }]
        }
    }
}

fn is_empty_text(record: &SyncRecord) -> bool {
    match record.fields.get("text").and_then(JsonValue::as_str) {
        Some(text) => text.trim().is_empty(),
        None => true,
    }
}

/// Field-level merge: every field keeps the side whose field clock is newer. A field missing
/// on one side counts as removed at that side's record HLC.
pub fn merge_fields(
    local: &SyncRecord,
    remote: &SyncRecord,
) -> (BTreeMap<String, JsonValue>, BTreeMap<String, Hlc>) {
    let mut fields = BTreeMap::new();
    let mut clocks = BTreeMap::new();
    let mut keys: Vec<&String> = local.fields.keys().chain(remote.fields.keys()).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        let local_clock = if local.fields.get(key).is_none() {
            &local.hlc
        } else {
            local.field_hlcs.get(key).unwrap_or(&local.hlc)
        };
        let remote_clock = if remote.fields.get(key).is_none() {
            &remote.hlc
        } else {
            remote.field_hlcs.get(key).unwrap_or(&remote.hlc)
        };
        let use_remote = remote_clock > local_clock || (remote_clock == local_clock && remote.hlc > local.hlc);
        let (value, clock) = if use_remote {
            (remote.fields.get(key), remote_clock)
        } else {
            (local.fields.get(key), local_clock)
        };
        if let Some(value) = value {
            fields.insert(key.clone(), value.clone());
            clocks.insert(key.clone(), clock.clone());
        }
    }
    (fields, clocks)
}

// MARK: - Codec helpers

/// Builds the encrypted push change for a record. Tombstones carry no ciphertext.
pub fn codec_change(
    record: &SyncRecord,
    framed: Option<&[u8]>,
    blob_id: Option<&str>,
    ring: &crypto::AccountKeyRing,
) -> CryptoResult<crate::sync::wire::SyncWireChange> {
    let envelope = record.envelope();
    let mut ct = None;
    if let (Some(framed), false) = (framed, record.deleted) {
        let context = record.context(&ring.user_id);
        let sealed = crypto::seal_record_random(framed, &context, &ring.current)?;
        ct = Some(b64_encode(&sealed));
    }
    Ok(crate::sync::wire::SyncWireChange {
        id: envelope.id,
        rtype: envelope.rtype as i64,
        hlc: envelope.hlc,
        base_hlc: envelope.base_hlc,
        deleted: record.deleted,
        key_id: ring.current.id,
        blob_id: if record.deleted { None } else { blob_id.map(str::to_string) },
        ct,
        rekey: false,
    })
}

/// Decrypts a row's ciphertext into its framed plaintext (None for tombstones).
pub fn codec_open(
    row: &crate::sync::wire::SyncWireRow,
    rtype: SyncRecordType,
    hlc: &Hlc,
    ring: &crypto::AccountKeyRing,
) -> CryptoResult<Option<Vec<u8>>> {
    if row.deleted {
        return Ok(None);
    }
    let text = row.ct.as_deref().ok_or(SyncCryptoError::Malformed)?;
    let ct = b64_decode(text).ok_or(SyncCryptoError::Malformed)?;
    let context = RecordContext::new(&ring.user_id, &row.id, rtype.raw(), &hlc.to_string(), false);
    Ok(Some(crypto::open_record(&ct, &context, row.key_id, ring)?))
}

// MARK: - Tests

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE_A: &str = "0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6";
    const DEVICE_B: &str = "1c4d2e3f-4051-4b62-8c73-8d94ea5fb607";

    #[test]
    fn hlc_formats_parses_and_orders_like_strings() {
        let hlc = Hlc::new(1763500000000, 42, DEVICE_A);
        assert_eq!(hlc.to_string(), "1763500000000.00042.0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6");
        assert_eq!(Hlc::parse(&hlc.to_string()).unwrap(), hlc);
        assert!(Hlc::parse("1763500000000.42.0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6").is_none());
        assert!(Hlc::parse("1763500000000.00042.0B3C1D2E-3F40-4A51-8B62-7C83D94EA5F6").is_none());
        let later = Hlc::new(1763500000000, 43, DEVICE_A);
        let next_ms = Hlc::new(1763500000001, 0, DEVICE_A);
        assert!(hlc < later && later < next_ms);
        assert!(hlc.to_string() < later.to_string());
        assert!(later.to_string() < next_ms.to_string());
    }

    #[test]
    fn hybrid_clock_never_goes_backwards_and_carries_counter() {
        let mut clock = HybridClock::new(DEVICE_A);
        let first = clock.next(1_000);
        assert_eq!(first.to_string(), format!("0000000001000.00000.{DEVICE_A}"));
        let second = clock.next(500);
        assert_eq!(second.counter, 1);
        assert_eq!(second.millis, 1_000);
        // Counter overflow carries into the next millisecond.
        let mut full = HybridClock::new(DEVICE_A);
        full.last = Some(Hlc::new(2_000, HLC_MAX_COUNTER, DEVICE_A));
        let carried = full.next(1_000);
        assert_eq!((carried.millis, carried.counter), (2_001, 0));
        // Observing a remote clock makes the next event order after it.
        let mut observing = HybridClock::new(DEVICE_B);
        observing.observe(&Hlc::new(9_999, 7, DEVICE_A));
        let next = observing.next(1_000);
        assert_eq!((next.millis, next.counter), (9_999, 8));
        assert!(next > Hlc::new(9_999, 7, DEVICE_A));
    }

    #[test]
    fn derived_ids_match_uuid_v5_reference_values() {
        assert_eq!(
            SyncId::derived("body", "a1b2c3d4-e5f6-4a07-8b18-c29d3e4f5a60"),
            "972a08f9-2db1-5d1e-aed6-4b60b0e81f1b"
        );
        assert_eq!(SyncId::derived("folder", "Essays"), "6566fdbe-386d-587b-9773-ce10a8577fb7");
        assert_eq!(
            SyncId::derived("stash", "b2c3d4e5-f6a7-4b18-8c29-d3e4f5a6b701"),
            "ad188e2e-e63d-54e2-8c05-c9c9d39cd29b"
        );
        // NFC: decomposed and precomposed spellings of a path agree.
        assert_eq!(SyncId::derived("folder", "Cafe\u{301}"), SyncId::derived("folder", "Caf\u{e9}"));
        assert_eq!(SyncId::canonical("A1B2C3D4-E5F6-4A07-8B18-C29D3E4F5A60").unwrap(), "a1b2c3d4-e5f6-4a07-8b18-c29d3e4f5a60");
        assert!(SyncId::canonical("not a uuid").is_none());
    }

    #[test]
    fn record_plaintext_is_canonical_sorted_json_and_decodes() {
        let hlc = Hlc::new(1_000, 0, DEVICE_A);
        let mut fields = BTreeMap::new();
        fields.insert("path".into(), JsonValue::String("Essays/Letter.md".into()));
        fields.insert("goal".into(), JsonValue::String("Say thanks".into()));
        fields.insert("created".into(), JsonValue::Number(1_763_500_000_000.0));
        let mut clocks = BTreeMap::new();
        clocks.insert("path".into(), hlc.clone());
        clocks.insert("goal".into(), hlc.clone());
        clocks.insert("created".into(), hlc.clone());
        let record = SyncRecord::new(
            "b2c3d4e5-f6a7-4b18-8c29-d3e4f5a6b701",
            SyncRecordType::Draft,
            hlc.clone(),
            None,
            false,
            fields,
            clocks,
        );
        let plaintext = record.plaintext().unwrap();
        let text = String::from_utf8(plaintext.clone()).unwrap();
        assert_eq!(
            text,
            format!(
                r#"{{"fieldHlcs":{{"created":"{hlc}","goal":"{hlc}","path":"{hlc}"}},"fields":{{"created":1763500000000,"goal":"Say thanks","path":"Essays/Letter.md"}},"v":1}}"#
            )
        );
        let decoded = SyncRecord::decode(
            &record.id,
            record.rtype,
            hlc.clone(),
            false,
            Some(&plaintext),
        )
        .unwrap();
        assert_eq!(decoded.fields, record.fields);
        assert_eq!(decoded.field_hlcs, record.field_hlcs);
        // A newer schema version is rejected; tombstones have no plaintext.
        let newer = text.replace(r#""v":1"#, r#""v":9"#);
        assert_eq!(
            SyncRecord::decode(&record.id, record.rtype, hlc.clone(), false, Some(newer.as_bytes())),
            Err(ModelError::UnsupportedSchema(9))
        );
        assert_eq!(record.clone().plaintext().map(|_| ()), Some(()));
        let tombstone = SyncRecord::tombstone(&record.id, record.rtype, hlc.clone());
        assert!(tombstone.plaintext().is_none());
        assert_eq!(
            SyncRecord::decode(&record.id, record.rtype, hlc, true, None).unwrap(),
            tombstone
        );
        // Slashes are not escaped in the canonical form.
        assert!(text.contains("Essays/Letter.md"));
    }

    #[test]
    fn payloads_serialize_with_camel_case_and_omit_nils() {
        let payload = DraftPayload {
            path: "Letter.md".into(),
            family: "a1b2c3d4-e5f6-4a07-8b18-c29d3e4f5a60".into(),
            parent: None,
            goal: "Say thanks".into(),
            created: Some(1_763_500_000_000.0),
        };
        let fields = payload_fields(&payload).unwrap();
        let canonical = JsonValue::Object(fields.clone()).canonical();
        assert_eq!(
            canonical,
            r#"{"created":1763500000000,"family":"a1b2c3d4-e5f6-4a07-8b18-c29d3e4f5a60","goal":"Say thanks","path":"Letter.md"}"#
        );
        let decoded: DraftPayload = payload_from_fields(&fields).unwrap();
        assert_eq!(decoded, payload);
        let body = BodyPayload { draft: "x".into(), text: "hi".into(), edited: None };
        let fields = payload_fields(&body).unwrap();
        assert!(!fields.contains_key("edited"));
        let comment = CommentPayload {
            draft: "d".into(), body: "b".into(), location: 0, length: 1, quote: "q".into(), prefix: "".into(),
            suffix: "".into(), created: 1.0, modified: 2.0, archived: false, author: None,
        };
        assert!(!JsonValue::Object(payload_fields(&comment).unwrap()).canonical().contains("author"));
    }

    #[test]
    fn frames_round_trip_and_compress_large_plaintext() {
        let small = br#"{"v":1}"#;
        assert_eq!(frame_plaintext(small, true), small);
        assert_eq!(unframe_plaintext(&frame_plaintext(small, true)).unwrap(), small);
        let big = format!("{{\"text\":\"{}\"}}", "hello world ".repeat(400));
        let framed = frame_plaintext(big.as_bytes(), true);
        assert_eq!(framed[0], FRAME_DEFLATE);
        assert!(framed.len() < big.len() / 2);
        assert_eq!(unframe_plaintext(&framed).unwrap(), big.as_bytes());
        assert!(unframe_plaintext(b"not a frame").is_err());
        let reference = SyncBlobReference {
            blob: "17a8b9c0-d1e2-4f3a-8b4c-5d6e7f8a9b02".into(),
            key: [7u8; 32],
            size: 4096,
        };
        let frame = reference_frame(&reference);
        assert_eq!(reference_in_frame(&frame).unwrap(), Some(reference));
        assert_eq!(reference_in_frame(small).unwrap(), None);
    }

    #[test]
    fn merge_takes_newer_fields_and_flags_conflicts() {
        let device = DEVICE_A;
        let hlc_1 = Hlc::new(10, 0, device);
        let hlc_2 = Hlc::new(20, 0, device);
        let id = "b2c3d4e5-f6a7-4b18-8c29-d3e4f5a6b701";

        let mut local_fields = BTreeMap::new();
        local_fields.insert("goal".into(), JsonValue::String("Local goal".into()));
        local_fields.insert("path".into(), JsonValue::String("Local.md".into()));
        let mut local_clocks = BTreeMap::new();
        local_clocks.insert("goal".into(), hlc_2.clone());
        local_clocks.insert("path".into(), hlc_1.clone());
        let local_record = SyncRecord::new(id, SyncRecordType::Draft, hlc_2.clone(), Some(hlc_1.clone()), false, local_fields, local_clocks);
        let local_state = SyncLocalState {
            hlc: hlc_2.clone(),
            server_hlc: Some(hlc_1.clone()),
            deleted: false,
            record: Some(local_record),
        };

        let mut remote_fields = BTreeMap::new();
        remote_fields.insert("goal".into(), JsonValue::String("Remote goal".into()));
        remote_fields.insert("path".into(), JsonValue::String("Remote.md".into()));
        let hlc_remote = Hlc::new(15, 0, device);
        let mut remote_clocks = BTreeMap::new();
        remote_clocks.insert("goal".into(), hlc_1.clone());
        remote_clocks.insert("path".into(), hlc_remote.clone());
        let remote = SyncRecord::new(id, SyncRecordType::Draft, hlc_remote.clone(), None, false, remote_fields, remote_clocks);

        let mut counter = 0;
        let mut new_hlc = || {
            counter += 1;
            Hlc::new(30 + counter, 0, device)
        };
        let steps = resolve(Some(&local_state), &remote, &mut new_hlc);
        match steps.as_slice() {
            [SyncStep::Write { record, server }] => {
                assert_eq!(server, &hlc_remote);
                assert_eq!(record.fields.get("goal").unwrap().as_str(), Some("Local goal"));
                assert_eq!(record.fields.get("path").unwrap().as_str(), Some("Remote.md"));
                assert_eq!(record.base_hlc, Some(hlc_remote.clone()));
                assert!(record.hlc > hlc_2);
                assert_eq!(record.field_hlcs.get("goal"), Some(&hlc_2));
                assert_eq!(record.field_hlcs.get("path"), Some(&hlc_remote));
            }
            other => panic!("unexpected steps: {other:?}"),
        }

        // A body conflict becomes a conflict copy plus the server's text as the draft.
        let mut body_fields = BTreeMap::new();
        body_fields.insert("draft".into(), JsonValue::String(id.into()));
        body_fields.insert("text".into(), JsonValue::String("local text".into()));
        let local_body = SyncRecord::new("x", SyncRecordType::Body, hlc_2.clone(), None, false, body_fields.clone(), BTreeMap::new());
        let state = SyncLocalState { hlc: hlc_2.clone(), server_hlc: Some(hlc_1.clone()), deleted: false, record: Some(local_body) };
        let mut remote_fields = BTreeMap::new();
        remote_fields.insert("draft".into(), JsonValue::String(id.into()));
        remote_fields.insert("text".into(), JsonValue::String("remote text".into()));
        let remote_body = SyncRecord::new("x", SyncRecordType::Body, hlc_remote.clone(), None, false, remote_fields, BTreeMap::new());
        let steps = resolve(Some(&state), &remote_body, &mut new_hlc);
        assert!(matches!(steps[0], SyncStep::ConflictCopy(_)));
        assert!(matches!(steps[1], SyncStep::Write { .. }));

        // Unknown locally: take the server version.
        let steps = resolve(None, &remote, &mut new_hlc);
        assert_eq!(steps, vec![SyncStep::Write { record: remote.clone(), server: hlc_remote.clone() }]);
        // Already acknowledged a newer remote: take it without conflict.
        let clean = SyncLocalState { hlc: hlc_1.clone(), server_hlc: Some(hlc_1.clone()), deleted: false, record: None };
        let mut remote_newer = remote.clone();
        remote_newer.hlc = hlc_2.clone();
        let steps = resolve(Some(&clean), &remote_newer, &mut new_hlc);
        assert!(matches!(&steps[0], SyncStep::Write { record, .. } if record == &remote_newer));
        // Equal HLCs from our own push are acknowledged without decrypting.
        let own = SyncLocalState { hlc: hlc_2.clone(), server_hlc: Some(hlc_1.clone()), deleted: false, record: None };
        assert_eq!(
            resolve(Some(&own), &remote_newer, &mut new_hlc),
            vec![SyncStep::Acknowledge { id: id.to_string(), server: hlc_2.clone() }]
        );
    }
}
