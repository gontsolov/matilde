//! End-to-end encryption for cloud sync (SYNC-06), byte-compatible with
//! `packages/MatildeKit/Sources/MatildeKit/SyncCrypto/` and the shared vectors in
//! `docs/sync-vectors/v1.json`.
//!
//! Nothing here logs, prints or describes keys or plaintext: key types redact themselves
//! in `Debug` and `Display`.

#![allow(dead_code)] // Complete SYNC-06 primitive set, mirrored from MatildeKit; verified by the shared vector tests.
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::sync::wordlist;

pub const FORMAT_VERSION: u8 = 1;
pub const SALT_SIZE: usize = 32;
pub const NONCE_SIZE: usize = 12;
pub const TAG_SIZE: usize = 16;
pub const KEY_SIZE: usize = 32;
pub const MINIMUM_PADDED_SIZE: usize = 32;
pub const MAX_KEY_ID: u16 = u16::MAX;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncCryptoError {
    Malformed,
    UnsupportedVersion(u8),
    UnknownKey(u16),
    KeyIdMismatch,
    AuthenticationFailed,
    InvalidPadding,
    InvalidContext(String),
    InvalidRecoveryCode,
    RecoveryCodeTypo,
    NoSlot,
    KeyCheckMismatch,
}

impl std::fmt::Display for SyncCryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncCryptoError::Malformed => write!(f, "malformed sync data"),
            SyncCryptoError::UnsupportedVersion(version) => write!(f, "unsupported sync version {version}"),
            SyncCryptoError::UnknownKey(id) => write!(f, "unknown account key {id}"),
            SyncCryptoError::KeyIdMismatch => write!(f, "key id does not match the envelope"),
            SyncCryptoError::AuthenticationFailed => write!(f, "sync authentication failed"),
            SyncCryptoError::InvalidPadding => write!(f, "invalid sync padding"),
            SyncCryptoError::InvalidContext(detail) => write!(f, "invalid sync context: {detail}"),
            SyncCryptoError::InvalidRecoveryCode => write!(f, "invalid Matilde key"),
            SyncCryptoError::RecoveryCodeTypo => write!(f, "Matilde key checksum mismatch"),
            SyncCryptoError::NoSlot => write!(f, "no key slot"),
            SyncCryptoError::KeyCheckMismatch => write!(f, "account key check mismatch"),
        }
    }
}

impl std::error::Error for SyncCryptoError {}

pub type CryptoResult<T> = Result<T, SyncCryptoError>;

// MARK: - Bytes

/// Cryptographically secure random bytes from the system CSPRNG.
pub fn random_bytes(count: usize) -> Vec<u8> {
    let mut out = vec![0u8; count];
    getrandom::fill(&mut out).expect("system randomness");
    out
}

pub fn uint16_bytes(value: u16) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

pub fn uint32_bytes(value: u32) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

pub fn read_uint16(data: &[u8], offset: usize) -> usize {
    ((data[offset] as usize) << 8) | data[offset + 1] as usize
}

pub fn read_uint32(data: &[u8], offset: usize) -> usize {
    ((data[offset] as usize) << 24)
        | ((data[offset + 1] as usize) << 16)
        | ((data[offset + 2] as usize) << 8)
        | data[offset + 3] as usize
}

pub fn b64_encode(data: &[u8]) -> String {
    BASE64.encode(data)
}

pub fn b64_decode(text: &str) -> Option<Vec<u8>> {
    BASE64.decode(text).ok()
}

/// Unambiguous associated data: every field as a big-endian UInt16 byte length followed by
/// its UTF-8 bytes.
pub fn fields(values: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values {
        let bytes = value.as_bytes();
        assert!(bytes.len() <= 0xFFFF, "associated-data field too long");
        out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

// MARK: - Padding

/// Padmé padding: the padded size leaks only about log log of the length. The plaintext is
/// followed by 0x80 and zero bytes up to the bucket size (at least 32 bytes).
pub fn padded_length(length: usize) -> usize {
    let needed = length + 1;
    if needed <= MINIMUM_PADDED_SIZE {
        return MINIMUM_PADDED_SIZE;
    }
    let exponent = (usize::BITS - 1 - needed.leading_zeros()) as usize;
    let exponent_bits = (usize::BITS - exponent.leading_zeros()) as usize;
    let last_bits = exponent - exponent_bits;
    let mask = (1usize << last_bits) - 1;
    (needed + mask) & !mask
}

pub fn pad(data: &[u8]) -> Vec<u8> {
    let target = padded_length(data.len());
    let mut out = Vec::with_capacity(target);
    out.extend_from_slice(data);
    out.push(0x80);
    out.resize(target, 0);
    out
}

pub fn unpad(data: &[u8]) -> CryptoResult<Vec<u8>> {
    let mut end = data.len();
    while end > 0 && data[end - 1] == 0 {
        end -= 1;
    }
    if end == 0 || data[end - 1] != 0x80 {
        return Err(SyncCryptoError::InvalidPadding);
    }
    Ok(data[..end - 1].to_vec())
}

// MARK: - Validation

/// Ids are part of the associated data, so they must be byte-identical everywhere:
/// lowercase canonical UUIDs.
pub fn validate_id(id: &str, name: &str) -> CryptoResult<()> {
    if id.len() != 36 || id != id.to_lowercase() {
        return Err(SyncCryptoError::InvalidContext(format!("{name} must be a lowercase UUID")));
    }
    match uuid::Uuid::parse_str(id) {
        Ok(parsed) if parsed.hyphenated().to_string() == id => Ok(()),
        _ => Err(SyncCryptoError::InvalidContext(format!("{name} must be a lowercase UUID"))),
    }
}

pub fn validate_key_id(key_id: u16) -> CryptoResult<()> {
    if key_id == 0 {
        return Err(SyncCryptoError::InvalidContext("keyId out of range".into()));
    }
    Ok(())
}

// MARK: - AEAD primitives

pub fn derive_key(input: &[u8], salt: &[u8], info: &str) -> [u8; KEY_SIZE] {
    let hkdf = Hkdf::<Sha256>::new(Some(salt), input);
    let mut out = [0u8; KEY_SIZE];
    hkdf.expand(info.as_bytes(), &mut out).expect("32-byte HKDF output");
    out
}

/// Returns ciphertext followed by the 16-byte tag.
pub fn seal(plaintext: &[u8], key: &[u8; KEY_SIZE], nonce: &[u8], aad: &[u8]) -> CryptoResult<Vec<u8>> {
    if nonce.len() != NONCE_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| SyncCryptoError::Malformed)?;
    cipher
        .encrypt(Nonce::from_slice(nonce), Payload { msg: plaintext, aad })
        .map_err(|_| SyncCryptoError::AuthenticationFailed)
}

pub fn open(ciphertext_and_tag: &[u8], key: &[u8; KEY_SIZE], nonce: &[u8], aad: &[u8]) -> CryptoResult<Vec<u8>> {
    if ciphertext_and_tag.len() < TAG_SIZE || nonce.len() != NONCE_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| SyncCryptoError::Malformed)?;
    cipher
        .decrypt(Nonce::from_slice(nonce), Payload { msg: ciphertext_and_tag, aad })
        .map_err(|_| SyncCryptoError::AuthenticationFailed)
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

// MARK: - Account keys

/// One epoch of the 256-bit account key (AK). Made on the first device, kept on this device,
/// and sent to the server only wrapped (key slots). `id` is the `keyId` in record envelopes.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountKey {
    pub id: u16,
    pub key: [u8; KEY_SIZE],
}

impl AccountKey {
    pub fn new(id: u16, key: [u8; KEY_SIZE]) -> CryptoResult<Self> {
        validate_key_id(id)?;
        Ok(Self { id, key })
    }

    pub fn from_bytes(id: u16, bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != KEY_SIZE {
            return Err(SyncCryptoError::Malformed);
        }
        let mut key = [0u8; KEY_SIZE];
        key.copy_from_slice(bytes);
        Self::new(id, key)
    }

    pub fn generate(id: u16) -> CryptoResult<Self> {
        validate_key_id(id)?;
        let mut key = [0u8; KEY_SIZE];
        getrandom::fill(&mut key).expect("system randomness");
        Ok(Self { id, key })
    }

    /// The value stored on the server as `keyCheck`: HMAC-SHA256(AK, fields("matilde/v1/key-check", keyId)).
    pub fn check(&self) -> [u8; 32] {
        hmac_sha256(&self.key, &fields(&["matilde/v1/key-check", &self.id.to_string()]))
    }

    pub fn verify(&self, expected: &[u8]) -> bool {
        let actual = self.check();
        actual.len() == expected.len() && actual.iter().zip(expected).all(|(a, b)| a == b)
    }
}

impl std::fmt::Debug for AccountKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AccountKey(id: {}, <redacted>)", self.id)
    }
}

/// The account keys a device holds: the current epoch plus older epochs still needed to read
/// records that were not re-encrypted after a rotation.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AccountKeyRing {
    pub user_id: String,
    pub current: AccountKey,
    pub previous: Vec<AccountKey>,
}

impl AccountKeyRing {
    pub fn new(user_id: &str, current: AccountKey, mut previous: Vec<AccountKey>) -> CryptoResult<Self> {
        validate_id(user_id, "userId")?;
        if previous.iter().any(|key| key.id >= current.id) {
            return Err(SyncCryptoError::InvalidContext(
                "previous keys must be older than the current key".into(),
            ));
        }
        previous.sort_by_key(|key| key.id);
        let mut seen = std::collections::HashSet::new();
        if !previous.iter().all(|key| seen.insert(key.id)) {
            return Err(SyncCryptoError::InvalidContext("duplicate key id".into()));
        }
        Ok(Self { user_id: user_id.to_string(), current, previous })
    }

    pub fn key(&self, id: u16) -> CryptoResult<&AccountKey> {
        if self.current.id == id {
            return Ok(&self.current);
        }
        self.previous
            .iter()
            .find(|key| key.id == id)
            .ok_or(SyncCryptoError::UnknownKey(id))
    }

    pub fn dropping(&self, ids: &[u16]) -> CryptoResult<AccountKeyRing> {
        let kept: Vec<AccountKey> = self
            .previous
            .iter()
            .filter(|key| !ids.contains(&key.id))
            .cloned()
            .collect();
        AccountKeyRing::new(&self.user_id, self.current.clone(), kept)
    }
}

// MARK: - Record envelope v1

/// The cleartext envelope fields a record's ciphertext is bound to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordContext {
    pub user_id: String,
    pub record_id: String,
    pub rtype: u8,
    pub hlc: String,
    pub deleted: bool,
}

impl RecordContext {
    pub fn new(user_id: &str, record_id: &str, rtype: u8, hlc: &str, deleted: bool) -> Self {
        Self {
            user_id: user_id.to_string(),
            record_id: record_id.to_string(),
            rtype,
            hlc: hlc.to_string(),
            deleted,
        }
    }

    pub fn validate(&self) -> CryptoResult<()> {
        validate_id(&self.user_id, "userId")?;
        validate_id(&self.record_id, "recordId")?;
        if !(1..=63).contains(&self.rtype) {
            return Err(SyncCryptoError::InvalidContext("type out of range".into()));
        }
        if self.hlc.is_empty() || self.hlc.len() > 128 {
            return Err(SyncCryptoError::InvalidContext("hlc malformed".into()));
        }
        Ok(())
    }

    pub fn associated_data(&self, key_id: u16) -> Vec<u8> {
        fields(&[
            "matilde/v1",
            &self.user_id,
            &self.record_id,
            &self.rtype.to_string(),
            &self.hlc,
            if self.deleted { "1" } else { "0" },
            &key_id.to_string(),
        ])
    }
}

pub const RECORD_INFO: &str = "matilde/v1/record";
pub const RECORD_HEADER_SIZE: usize = 1 + 2 + SALT_SIZE + NONCE_SIZE;

/// Record envelope v1 (`ct` in push/pull):
/// `version(1)=0x01 | keyId(2, big-endian) | salt(32) | nonce(12) | ciphertext | tag(16)`.
pub fn seal_record(
    plaintext: &[u8],
    context: &RecordContext,
    key: &AccountKey,
    salt: &[u8],
    nonce: &[u8],
) -> CryptoResult<Vec<u8>> {
    context.validate()?;
    if salt.len() != SALT_SIZE || nonce.len() != NONCE_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    let record_key = derive_key(&key.key, salt, RECORD_INFO);
    let mut out = Vec::with_capacity(RECORD_HEADER_SIZE + plaintext.len() + 64);
    out.push(FORMAT_VERSION);
    out.extend_from_slice(&key.id.to_be_bytes());
    out.extend_from_slice(salt);
    out.extend_from_slice(nonce);
    let sealed = seal(&pad(plaintext), &record_key, nonce, &context.associated_data(key.id))?;
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Seals with fresh random salt and nonce.
pub fn seal_record_random(plaintext: &[u8], context: &RecordContext, key: &AccountKey) -> CryptoResult<Vec<u8>> {
    let salt = random_bytes(SALT_SIZE);
    let nonce = random_bytes(NONCE_SIZE);
    seal_record(plaintext, context, key, &salt, &nonce)
}

/// The key id written in an envelope's header (for choosing a key before opening it).
pub fn record_key_id(envelope: &[u8]) -> CryptoResult<u16> {
    if envelope.len() < RECORD_HEADER_SIZE + TAG_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    if envelope[0] != FORMAT_VERSION {
        return Err(SyncCryptoError::UnsupportedVersion(envelope[0]));
    }
    Ok(read_uint16(envelope, 1) as u16)
}

/// Opens a record. `key_id` is the cleartext envelope field from the server row; it must
/// match the header.
pub fn open_record(
    envelope: &[u8],
    context: &RecordContext,
    key_id: u16,
    ring: &AccountKeyRing,
) -> CryptoResult<Vec<u8>> {
    context.validate()?;
    if context.user_id != ring.user_id {
        return Err(SyncCryptoError::AuthenticationFailed);
    }
    if record_key_id(envelope)? != key_id {
        return Err(SyncCryptoError::KeyIdMismatch);
    }
    let key = ring.key(key_id)?;
    let salt = &envelope[3..3 + SALT_SIZE];
    let nonce = &envelope[3 + SALT_SIZE..RECORD_HEADER_SIZE];
    let body = &envelope[RECORD_HEADER_SIZE..];
    let record_key = derive_key(&key.key, salt, RECORD_INFO);
    let padded = open(body, &record_key, nonce, &context.associated_data(key_id))?;
    unpad(&padded)
}

/// Re-encrypts a record under the ring's current key for a `rekey` push (same HLC, newer keyId).
pub fn rekey_record(
    envelope: &[u8],
    context: &RecordContext,
    key_id: u16,
    ring: &AccountKeyRing,
) -> CryptoResult<Vec<u8>> {
    let plaintext = open_record(envelope, context, key_id, ring)?;
    seal_record_random(&plaintext, context, &ring.current)
}

// MARK: - Fields (small values outside records)

pub const FIELD_INFO: &str = "matilde/v1/field";
pub const DEVICE_NAME_PURPOSE: &str = "device-name";

pub fn field_associated_data(user_id: &str, purpose: &str, subject: &str, key_id: u16) -> Vec<u8> {
    fields(&[FIELD_INFO, user_id, purpose, subject, &key_id.to_string()])
}

/// Same envelope as records, key info `matilde/v1/field`.
pub fn seal_field(
    value: &[u8],
    purpose: &str,
    subject: &str,
    ring: &AccountKeyRing,
    salt: &[u8],
    nonce: &[u8],
) -> CryptoResult<Vec<u8>> {
    if salt.len() != SALT_SIZE || nonce.len() != NONCE_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    let key = &ring.current;
    let field_key = derive_key(&key.key, salt, FIELD_INFO);
    let mut out = Vec::new();
    out.push(FORMAT_VERSION);
    out.extend_from_slice(&key.id.to_be_bytes());
    out.extend_from_slice(salt);
    out.extend_from_slice(nonce);
    let sealed = seal(
        &pad(value),
        &field_key,
        nonce,
        &field_associated_data(&ring.user_id, purpose, subject, key.id),
    )?;
    out.extend_from_slice(&sealed);
    Ok(out)
}

pub fn seal_field_random(value: &[u8], purpose: &str, subject: &str, ring: &AccountKeyRing) -> CryptoResult<Vec<u8>> {
    let salt = random_bytes(SALT_SIZE);
    let nonce = random_bytes(NONCE_SIZE);
    seal_field(value, purpose, subject, ring, &salt, &nonce)
}

pub fn open_field(envelope: &[u8], purpose: &str, subject: &str, ring: &AccountKeyRing) -> CryptoResult<Vec<u8>> {
    let key_id = record_key_id(envelope)?;
    let key = ring.key(key_id)?;
    let salt = &envelope[3..3 + SALT_SIZE];
    let nonce = &envelope[3 + SALT_SIZE..RECORD_HEADER_SIZE];
    let body = &envelope[RECORD_HEADER_SIZE..];
    let field_key = derive_key(&key.key, salt, FIELD_INFO);
    let padded = open(
        body,
        &field_key,
        nonce,
        &field_associated_data(&ring.user_id, purpose, subject, key_id),
    )?;
    unpad(&padded)
}

pub fn seal_device_name(name: &str, device_id: &str, ring: &AccountKeyRing) -> CryptoResult<Vec<u8>> {
    validate_id(device_id, "deviceId")?;
    seal_field_random(name.as_bytes(), DEVICE_NAME_PURPOSE, device_id, ring)
}

pub fn open_device_name(envelope: &[u8], device_id: &str, ring: &AccountKeyRing) -> CryptoResult<String> {
    let bytes = open_field(envelope, DEVICE_NAME_PURPOSE, device_id, ring)?;
    String::from_utf8(bytes).map_err(|_| SyncCryptoError::Malformed)
}

// MARK: - Blobs

/// A random per-file key, carried inside the encrypted asset record that references the blob.
#[derive(Clone, PartialEq, Eq)]
pub struct BlobKey {
    pub key: [u8; KEY_SIZE],
}

impl BlobKey {
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != KEY_SIZE {
            return Err(SyncCryptoError::Malformed);
        }
        let mut key = [0u8; KEY_SIZE];
        key.copy_from_slice(bytes);
        Ok(Self { key })
    }

    pub fn generate() -> Self {
        let mut key = [0u8; KEY_SIZE];
        getrandom::fill(&mut key).expect("system randomness");
        Self { key }
    }
}

impl std::fmt::Debug for BlobKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BlobKey(<redacted>)")
    }
}

pub const BLOB_DEFAULT_CHUNK_SIZE: usize = 64 * 1024;
pub const BLOB_HEADER_SIZE: usize = 1 + 4 + 8;

pub fn blob_chunk_size_allowed(chunk_size: usize) -> bool {
    (1024..=1024 * 1024).contains(&chunk_size)
}

pub fn blob_associated_data(blob_id: &str, index: usize, is_final: bool) -> Vec<u8> {
    fields(&["matilde/v1/blob", blob_id, &index.to_string(), if is_final { "1" } else { "0" }])
}

/// Blob format v1: version | chunkSize(4) | noncePrefix(8) | chunks of ciphertext + tag.
pub fn seal_blob(
    plaintext: &[u8],
    blob_id: &str,
    key: &BlobKey,
    chunk_size: usize,
    nonce_prefix: &[u8],
) -> CryptoResult<Vec<u8>> {
    validate_id(blob_id, "blobId")?;
    if !blob_chunk_size_allowed(chunk_size) || nonce_prefix.len() != 8 {
        return Err(SyncCryptoError::Malformed);
    }
    let padded = pad(plaintext);
    let mut out = Vec::new();
    out.push(FORMAT_VERSION);
    out.extend_from_slice(&(chunk_size as u32).to_be_bytes());
    out.extend_from_slice(nonce_prefix);
    let count = padded.len().div_ceil(chunk_size);
    for index in 0..count {
        let start = index * chunk_size;
        let end = (start + chunk_size).min(padded.len());
        let mut nonce = Vec::with_capacity(NONCE_SIZE);
        nonce.extend_from_slice(nonce_prefix);
        nonce.extend_from_slice(&(index as u32).to_be_bytes());
        let sealed = seal(
            &padded[start..end],
            &key.key,
            &nonce,
            &blob_associated_data(blob_id, index, index == count - 1),
        )?;
        out.extend_from_slice(&sealed);
    }
    Ok(out)
}

pub fn seal_blob_random(plaintext: &[u8], blob_id: &str, key: &BlobKey, chunk_size: usize) -> CryptoResult<Vec<u8>> {
    let nonce_prefix = random_bytes(8);
    seal_blob(plaintext, blob_id, key, chunk_size, &nonce_prefix)
}

pub fn open_blob(data: &[u8], blob_id: &str, key: &BlobKey) -> CryptoResult<Vec<u8>> {
    validate_id(blob_id, "blobId")?;
    if data.len() <= BLOB_HEADER_SIZE + TAG_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    if data[0] != FORMAT_VERSION {
        return Err(SyncCryptoError::UnsupportedVersion(data[0]));
    }
    let chunk_size = read_uint32(data, 1);
    if !blob_chunk_size_allowed(chunk_size) {
        return Err(SyncCryptoError::Malformed);
    }
    let nonce_prefix = &data[5..13];
    let sealed_chunk = chunk_size + TAG_SIZE;
    let body = data.len() - BLOB_HEADER_SIZE;
    let count = body.div_ceil(sealed_chunk);
    let mut padded = Vec::with_capacity(body);
    for index in 0..count {
        let start = BLOB_HEADER_SIZE + index * sealed_chunk;
        let length = sealed_chunk.min(data.len() - start);
        if length <= TAG_SIZE {
            return Err(SyncCryptoError::Malformed);
        }
        let mut nonce = Vec::with_capacity(NONCE_SIZE);
        nonce.extend_from_slice(nonce_prefix);
        nonce.extend_from_slice(&(index as u32).to_be_bytes());
        let chunk = open(
            &data[start..start + length],
            &key.key,
            &nonce,
            &blob_associated_data(blob_id, index, index == count - 1),
        )?;
        padded.extend_from_slice(&chunk);
    }
    unpad(&padded)
}

// MARK: - Key slots

pub const KEY_SLOT_RECOVERY: &str = "recovery";
pub const KEY_SLOT_PREVIOUS_KEYS: &str = "previous-keys";
pub const RECOVERY_SLOT_PARAMS_WORDS: &str = "matilde-key/words-v1";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeySlot {
    pub slot_id: String,
    pub kind: String,
    pub key_id: u16,
    #[serde(default)]
    pub params: Option<String>,
    pub wrapped_key: String,
    #[serde(default)]
    pub updated_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeysResponse {
    #[serde(default)]
    pub key_id: Option<u16>,
    #[serde(default)]
    pub key_check: Option<String>,
    #[serde(default)]
    pub slots: Vec<KeySlot>,
}

impl KeysResponse {
    /// The unauthenticated hint for which entry form to show first; both formats are always accepted.
    pub fn recovery_key_format(&self) -> Option<RecoveryKeyFormat> {
        let key_id = self.key_id?;
        let slots: Vec<&KeySlot> = self
            .slots
            .iter()
            .filter(|slot| slot.kind == KEY_SLOT_RECOVERY && slot.key_id == key_id)
            .collect();
        if slots.is_empty() {
            return None;
        }
        if slots.iter().any(|slot| slot.params.as_deref() == Some(RECOVERY_SLOT_PARAMS_WORDS)) {
            Some(RecoveryKeyFormat::Words)
        } else {
            Some(RecoveryKeyFormat::Legacy)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PutKeySlot {
    pub slot_id: String,
    pub kind: String,
    pub params: Option<String>,
    pub wrapped_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PutKeysRequest {
    pub expected_key_id: Option<u16>,
    pub key_id: u16,
    pub key_check: String,
    pub slots: Vec<PutKeySlot>,
}

pub const KEY_WRAP_HEADER_SIZE: usize = 1 + SALT_SIZE + NONCE_SIZE;

pub fn slot_associated_data(user_id: &str, slot_id: &str, kind: &str, key_id: u16) -> Vec<u8> {
    fields(&["matilde/v1/slot", user_id, slot_id, kind, &key_id.to_string()])
}

/// Wrapped key v1: version(1) | salt(32) | nonce(12) | ciphertext | tag(16).
/// KEK = HKDF-SHA256(secret, salt, "matilde/v1/slot/<kind>").
pub fn wrap_key(
    plaintext: &[u8],
    secret: &[u8],
    user_id: &str,
    slot_id: &str,
    kind: &str,
    key_id: u16,
    salt: &[u8],
    nonce: &[u8],
) -> CryptoResult<Vec<u8>> {
    validate_id(user_id, "userId")?;
    validate_id(slot_id, "slotId")?;
    validate_key_id(key_id)?;
    if salt.len() != SALT_SIZE || nonce.len() != NONCE_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    let kek = derive_key(secret, salt, &format!("matilde/v1/slot/{kind}"));
    let mut out = Vec::new();
    out.push(FORMAT_VERSION);
    out.extend_from_slice(salt);
    out.extend_from_slice(nonce);
    let sealed = seal(plaintext, &kek, nonce, &slot_associated_data(user_id, slot_id, kind, key_id))?;
    out.extend_from_slice(&sealed);
    Ok(out)
}

pub fn unwrap_key(
    wrapped: &[u8],
    secret: &[u8],
    user_id: &str,
    slot_id: &str,
    kind: &str,
    key_id: u16,
) -> CryptoResult<Vec<u8>> {
    if wrapped.len() < KEY_WRAP_HEADER_SIZE + TAG_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    if wrapped[0] != FORMAT_VERSION {
        return Err(SyncCryptoError::UnsupportedVersion(wrapped[0]));
    }
    let salt = &wrapped[1..1 + SALT_SIZE];
    let nonce = &wrapped[1 + SALT_SIZE..KEY_WRAP_HEADER_SIZE];
    let body = &wrapped[KEY_WRAP_HEADER_SIZE..];
    let kek = derive_key(secret, salt, &format!("matilde/v1/slot/{kind}"));
    open(body, &kek, nonce, &slot_associated_data(user_id, slot_id, kind, key_id))
}

pub fn encode_previous_keys(keys: &[AccountKey]) -> Vec<u8> {
    let mut sorted: Vec<&AccountKey> = keys.iter().collect();
    sorted.sort_by_key(|key| key.id);
    let mut out = Vec::new();
    for key in sorted {
        out.extend_from_slice(&key.id.to_be_bytes());
        out.extend_from_slice(&key.key);
    }
    out
}

pub fn decode_previous_keys(data: &[u8]) -> CryptoResult<Vec<AccountKey>> {
    let entry = 2 + KEY_SIZE;
    if data.len() % entry != 0 {
        return Err(SyncCryptoError::Malformed);
    }
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < data.len() {
        let id = read_uint16(data, offset) as u16;
        let key = AccountKey::from_bytes(id, &data[offset + 2..offset + entry])?;
        out.push(key);
        offset += entry;
    }
    Ok(out)
}

pub const MAX_PREVIOUS_KEYS: usize = 20;

/// A first-device enrollment or a rotation: the fresh ring, the PUT /v1/keys body and, when
/// a new Matilde key was made, the key to show once.
pub struct Enrollment {
    pub ring: AccountKeyRing,
    pub request: PutKeysRequest,
    pub recovery_key: Option<SyncRecoveryKey>,
}

fn previous_keys_slot(ring: &AccountKeyRing) -> CryptoResult<Option<PutKeySlot>> {
    if ring.previous.is_empty() {
        return Ok(None);
    }
    if ring.previous.len() > MAX_PREVIOUS_KEYS {
        return Err(SyncCryptoError::InvalidContext(
            "too many previous keys; finish re-encrypting first".into(),
        ));
    }
    let slot_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let salt = random_bytes(SALT_SIZE);
    let nonce = random_bytes(NONCE_SIZE);
    let wrapped = wrap_key(
        &encode_previous_keys(&ring.previous),
        &ring.current.key,
        &ring.user_id,
        &slot_id,
        KEY_SLOT_PREVIOUS_KEYS,
        ring.current.id,
        &salt,
        &nonce,
    )?;
    Ok(Some(PutKeySlot {
        slot_id,
        kind: KEY_SLOT_PREVIOUS_KEYS.to_string(),
        params: None,
        wrapped_key: b64_encode(&wrapped),
    }))
}

pub fn keys_request(ring: &AccountKeyRing, expected_key_id: Option<u16>, recovery: &SyncRecoveryKey) -> CryptoResult<PutKeysRequest> {
    let slot_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let salt = random_bytes(SALT_SIZE);
    let nonce = random_bytes(NONCE_SIZE);
    let wrapped = wrap_key(
        &ring.current.key,
        &recovery.key,
        &ring.user_id,
        &slot_id,
        KEY_SLOT_RECOVERY,
        ring.current.id,
        &salt,
        &nonce,
    )?;
    let mut slots = vec![PutKeySlot {
        slot_id,
        kind: KEY_SLOT_RECOVERY.to_string(),
        params: if recovery.format == RecoveryKeyFormat::Words {
            Some(RECOVERY_SLOT_PARAMS_WORDS.to_string())
        } else {
            None
        },
        wrapped_key: b64_encode(&wrapped),
    }];
    if let Some(previous) = previous_keys_slot(ring)? {
        slots.push(previous);
    }
    Ok(PutKeysRequest {
        expected_key_id,
        key_id: ring.current.id,
        key_check: b64_encode(&ring.current.check()),
        slots,
    })
}

/// First device: a new account key (epoch 1) and a new 12-word Matilde key.
pub fn enrollment_create(user_id: &str) -> CryptoResult<Enrollment> {
    let current = AccountKey::generate(1)?;
    let ring = AccountKeyRing::new(user_id, current, Vec::new())?;
    let recovery = SyncRecoveryKey::generate();
    let request = keys_request(&ring, None, &recovery)?;
    Ok(Enrollment { ring, request, recovery_key: Some(recovery) })
}

/// New device, or a device that lost its copy: unwrap the account key with the Matilde key.
pub fn enrollment_recover(user_id: &str, keys: &KeysResponse, recovery: &SyncRecoveryKey) -> CryptoResult<AccountKeyRing> {
    validate_id(user_id, "userId")?;
    let key_id = keys.key_id.ok_or(SyncCryptoError::NoSlot)?;
    let slots: Vec<&KeySlot> = keys
        .slots
        .iter()
        .filter(|slot| slot.kind == KEY_SLOT_RECOVERY && slot.key_id == key_id)
        .collect();
    if slots.is_empty() {
        return Err(SyncCryptoError::NoSlot);
    }
    let mut last_error = SyncCryptoError::AuthenticationFailed;
    for slot in slots {
        let result = (|| -> CryptoResult<AccountKeyRing> {
            let wrapped = b64_decode(&slot.wrapped_key).ok_or(SyncCryptoError::Malformed)?;
            let bytes = unwrap_key(
                &wrapped,
                &recovery.key,
                user_id,
                &slot.slot_id,
                &slot.kind,
                key_id,
            )?;
            let current = AccountKey::from_bytes(key_id, &bytes)?;
            enrollment_ring(user_id, current, keys)
        })();
        match result {
            Ok(ring) => return Ok(ring),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

/// Checks a key this device already holds against the server and adds older epochs from the
/// `previous-keys` slot.
pub fn enrollment_ring(user_id: &str, current: AccountKey, keys: &KeysResponse) -> CryptoResult<AccountKeyRing> {
    if keys.key_id != Some(current.id) {
        return Err(SyncCryptoError::UnknownKey(keys.key_id.unwrap_or(0)));
    }
    let check_text = keys.key_check.as_deref().ok_or(SyncCryptoError::KeyCheckMismatch)?;
    let check = b64_decode(check_text).ok_or(SyncCryptoError::Malformed)?;
    if !current.verify(&check) {
        return Err(SyncCryptoError::KeyCheckMismatch);
    }
    let mut previous = Vec::new();
    if let Some(slot) = keys
        .slots
        .iter()
        .find(|slot| slot.kind == KEY_SLOT_PREVIOUS_KEYS && slot.key_id == current.id)
    {
        let wrapped = b64_decode(&slot.wrapped_key).ok_or(SyncCryptoError::Malformed)?;
        let bytes = unwrap_key(
            &wrapped,
            &current.key,
            user_id,
            &slot.slot_id,
            &slot.kind,
            current.id,
        )?;
        previous = decode_previous_keys(&bytes)?;
    }
    AccountKeyRing::new(user_id, current, previous)
}

/// A new Matilde key for the same account key (the old code stops working once stored).
pub fn regenerate_recovery_key(ring: &AccountKeyRing) -> CryptoResult<Enrollment> {
    let recovery = SyncRecoveryKey::generate();
    let request = keys_request(ring, Some(ring.current.id), &recovery)?;
    Ok(Enrollment { ring: ring.clone(), request, recovery_key: Some(recovery) })
}

/// Full rotation: a new account key epoch; older epochs move to the `previous-keys` slot.
pub fn rotate_keys(ring: &AccountKeyRing, recovery: Option<SyncRecoveryKey>) -> CryptoResult<Enrollment> {
    let next_id = ring
        .current
        .id
        .checked_add(1)
        .filter(|id| *id <= MAX_KEY_ID)
        .ok_or_else(|| SyncCryptoError::InvalidContext("keyId exhausted".into()))?;
    let current = AccountKey::generate(next_id)?;
    let mut previous = ring.previous.clone();
    previous.push(ring.current.clone());
    let next = AccountKeyRing::new(&ring.user_id, current, previous)?;
    let made_new = recovery.is_none();
    let recovery = recovery.unwrap_or_else(SyncRecoveryKey::generate);
    let request = keys_request(&next, Some(ring.current.id), &recovery)?;
    Ok(Enrollment { ring: next, request, recovery_key: if made_new { Some(recovery) } else { None } })
}

// MARK: - Matilde key (recovery key)

pub const RECOVERY_PREFIX: &str = "MTLD";
pub const RECOVERY_GROUP_COUNT: usize = 13;
pub const RECOVERY_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const RECOVERY_WORD_COUNT: usize = 12;
pub const RECOVERY_ENTROPY_SIZE: usize = 16;
const WORDS_SALT: &[u8] = b"matilde/matilde-key/v1";
const WORDS_INFO: &str = "matilde/matilde-key/v1/slot-secret";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryKeyFormat {
    Words,
    Legacy,
}

/// The Matilde key: the secret wrapping the account key in a `recovery` key slot. Shown once.
/// Redacts itself in `Debug`; never log it.
#[derive(Clone, PartialEq, Eq)]
pub struct SyncRecoveryKey {
    pub key: [u8; KEY_SIZE],
    pub format: RecoveryKeyFormat,
    entropy: Option<[u8; RECOVERY_ENTROPY_SIZE]>,
}

impl std::fmt::Debug for SyncRecoveryKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SyncRecoveryKey(<redacted>)")
    }
}

impl SyncRecoveryKey {
    /// A legacy key from its 32 bytes.
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != KEY_SIZE {
            return Err(SyncCryptoError::Malformed);
        }
        let mut key = [0u8; KEY_SIZE];
        key.copy_from_slice(bytes);
        Ok(Self { key, format: RecoveryKeyFormat::Legacy, entropy: None })
    }

    /// A words key from its 16 random bytes.
    pub fn from_entropy(entropy: &[u8; RECOVERY_ENTROPY_SIZE]) -> Self {
        let key = derive_key(entropy, WORDS_SALT, WORDS_INFO);
        Self { key, format: RecoveryKeyFormat::Words, entropy: Some(*entropy) }
    }

    /// A new Matilde key in the words format.
    pub fn generate() -> Self {
        let mut entropy = [0u8; RECOVERY_ENTROPY_SIZE];
        getrandom::fill(&mut entropy).expect("system randomness");
        Self::from_entropy(&entropy)
    }

    /// A new key in the legacy format (accounts made before 0.3).
    pub fn generate_legacy() -> Self {
        let bytes = random_bytes(KEY_SIZE);
        Self::from_bytes(&bytes).expect("32 bytes")
    }

    /// Which format some typed or pasted text is in, or None when there is nothing to tell yet.
    pub fn format_of(input: &str) -> Option<RecoveryKeyFormat> {
        let runs = letter_runs(input);
        let compact: String = input
            .to_uppercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect();
        if compact.is_empty() {
            return None;
        }
        if compact.starts_with(RECOVERY_PREFIX) {
            return Some(RecoveryKeyFormat::Legacy);
        }
        let lowered = input.to_lowercase();
        let tokens: Vec<&str> = lowered
            .split(|c: char| !c.is_alphanumeric())
            .filter(|token| !token.is_empty())
            .collect();
        if tokens
            .iter()
            .any(|token| token.chars().any(|c| c.is_alphabetic()) && token.chars().any(|c| c.is_numeric()))
        {
            return Some(RecoveryKeyFormat::Legacy);
        }
        if runs.is_empty() {
            return Some(RecoveryKeyFormat::Legacy);
        }
        if runs.iter().filter(|run| resolve_word(run).is_some()).count() >= 2 {
            return Some(RecoveryKeyFormat::Words);
        }
        for (index, run) in runs.iter().enumerate() {
            if !is_word_prefix(run) {
                return Some(RecoveryKeyFormat::Legacy);
            }
            if index < runs.len() - 1 && run.chars().count() < 3 {
                return Some(RecoveryKeyFormat::Legacy);
            }
        }
        Some(RecoveryKeyFormat::Words)
    }

    /// Parses what the user typed, in either format.
    pub fn parse(code: &str) -> CryptoResult<Self> {
        match Self::format_of(code) {
            Some(RecoveryKeyFormat::Words) => {
                let entropy = entropy_from_words(code)?;
                Ok(Self::from_entropy(&entropy))
            }
            _ => Self::parse_legacy(code),
        }
    }

    fn parse_legacy(code: &str) -> CryptoResult<Self> {
        let mut characters: Vec<char> = code
            .to_uppercase()
            .chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '–' | '—'))
            .collect();
        if characters.len() == 52 + RECOVERY_PREFIX.len()
            && characters.iter().take(RECOVERY_PREFIX.len()).collect::<String>() == RECOVERY_PREFIX
        {
            characters.drain(..RECOVERY_PREFIX.len());
        }
        if characters.len() != 52 {
            return Err(SyncCryptoError::InvalidRecoveryCode);
        }
        let mut bits = [false; 260];
        for (char_index, character) in characters.into_iter().enumerate() {
            let normalized = match character {
                'O' => '0',
                'I' | 'L' => '1',
                other => other,
            };
            let value = RECOVERY_ALPHABET
                .iter()
                .position(|&b| b as char == normalized)
                .ok_or(SyncCryptoError::InvalidRecoveryCode)?;
            for shift in 0..5 {
                bits[char_index * 5 + shift] = (value >> (4 - shift)) & 1 == 1;
            }
        }
        let mut bytes = [0u8; KEY_SIZE];
        for (index, bit) in bits.iter().take(256).enumerate() {
            if *bit {
                bytes[index / 8] |= 0x80 >> (index % 8);
            }
        }
        let check = ((bits[256] as u8) << 3)
            | ((bits[257] as u8) << 2)
            | ((bits[258] as u8) << 1)
            | (bits[259] as u8);
        if check != check_bits(&bytes) {
            return Err(SyncCryptoError::RecoveryCodeTypo);
        }
        Self::from_bytes(&bytes)
    }

    /// The 12 words, in order; empty for a legacy key.
    pub fn words(&self) -> Vec<String> {
        match self.entropy {
            Some(entropy) => words_for_entropy(&entropy),
            None => Vec::new(),
        }
    }

    /// The key to show, print or save once. Never log it.
    pub fn code(&self) -> String {
        if self.format == RecoveryKeyFormat::Words {
            return self.words().join(" ");
        }
        let mut bits = [false; 260];
        for (byte_index, byte) in self.key.iter().enumerate() {
            for shift in 0..8 {
                bits[byte_index * 8 + shift] = (byte >> (7 - shift)) & 1 == 1;
            }
        }
        let check = check_bits(&self.key);
        for shift in 0..4 {
            bits[256 + shift] = (check >> (3 - shift)) & 1 == 1;
        }
        let mut characters = String::new();
        for chunk in bits.chunks(5) {
            let mut value = 0usize;
            for bit in chunk {
                value = (value << 1) | usize::from(*bit);
            }
            characters.push(RECOVERY_ALPHABET[value] as char);
        }
        let groups: Vec<String> = characters
            .as_bytes()
            .chunks(4)
            .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default().to_string())
            .collect();
        format!("{}-{}", RECOVERY_PREFIX, groups.join("-"))
    }
}

fn check_bits(bytes: &[u8]) -> u8 {
    sha256(bytes)[0] >> 4
}

/// The runs of letters in some text, lowercased: the words someone typed or pasted, without
/// spaces, newlines, punctuation or numbering.
pub fn letter_runs(input: &str) -> Vec<String> {
    input
        .to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|run| !run.is_empty())
        .map(str::to_string)
        .collect()
}

fn word_index(word: &str) -> Option<usize> {
    wordlist::WORDS.binary_search(&word).ok()
}

/// The list word a typed word stands for: the word itself, or a unique start of at least four
/// letters (every BIP-0039 word is identified by its first four).
pub fn resolve_word(typed: &str) -> Option<String> {
    let word = typed.to_lowercase();
    if word_index(&word).is_some() {
        return Some(word);
    }
    if word.chars().count() < 4 {
        return None;
    }
    let matches = completions(&word, 2);
    if matches.len() == 1 {
        Some(matches[0].to_string())
    } else {
        None
    }
}

/// Whether some word in the list starts with `typed`.
pub fn is_word_prefix(typed: &str) -> bool {
    !completions(typed, 1).is_empty()
}

/// Words starting with `prefix`, in list order, for autocomplete.
pub fn completions(prefix: &str, limit: usize) -> Vec<&'static str> {
    let prefix = prefix.to_lowercase();
    if prefix.is_empty() {
        return Vec::new();
    }
    let list = &wordlist::WORDS;
    let mut low = 0usize;
    let mut high = list.len();
    while low < high {
        let mid = (low + high) / 2;
        if list[mid] < prefix.as_str() {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    let mut out = Vec::new();
    let mut position = low;
    while position < list.len() && out.len() < limit && list[position].starts_with(&prefix) {
        out.push(list[position]);
        position += 1;
    }
    out
}

/// The words for 16 bytes of entropy: 128 bits plus the first 4 bits of SHA-256(entropy).
pub fn words_for_entropy(entropy: &[u8; RECOVERY_ENTROPY_SIZE]) -> Vec<String> {
    let mut bits = [false; 132];
    for (byte_index, byte) in entropy.iter().enumerate() {
        for shift in 0..8 {
            bits[byte_index * 8 + shift] = (byte >> (7 - shift)) & 1 == 1;
        }
    }
    let check = sha256(entropy)[0];
    for shift in 0..4 {
        bits[128 + shift] = (check >> (7 - shift)) & 1 == 1;
    }
    bits.chunks(11)
        .map(|chunk| {
            let mut value = 0usize;
            for bit in chunk {
                value = (value << 1) | usize::from(*bit);
            }
            wordlist::WORDS[value].to_string()
        })
        .collect()
}

/// The 16 bytes behind a typed sentence.
pub fn entropy_from_words(input: &str) -> CryptoResult<[u8; RECOVERY_ENTROPY_SIZE]> {
    let typed = letter_runs(input);
    if typed.len() != RECOVERY_WORD_COUNT {
        return Err(SyncCryptoError::InvalidRecoveryCode);
    }
    let mut bits = [false; 132];
    for (word_index_in_phrase, word) in typed.iter().enumerate() {
        let resolved = resolve_word(word).ok_or(SyncCryptoError::InvalidRecoveryCode)?;
        let index = word_index(&resolved).ok_or(SyncCryptoError::InvalidRecoveryCode)?;
        for shift in 0..11 {
            bits[word_index_in_phrase * 11 + shift] = (index >> (10 - shift)) & 1 == 1;
        }
    }
    let mut entropy = [0u8; RECOVERY_ENTROPY_SIZE];
    for (index, bit) in bits.iter().take(128).enumerate() {
        if *bit {
            entropy[index / 8] |= 0x80 >> (index % 8);
        }
    }
    let expected = sha256(&entropy)[0] >> 4;
    let typed_check = ((bits[128] as u8) << 3)
        | ((bits[129] as u8) << 2)
        | ((bits[130] as u8) << 1)
        | (bits[131] as u8);
    if expected != typed_check {
        return Err(SyncCryptoError::RecoveryCodeTypo);
    }
    Ok(entropy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_matches_shared_buckets() {
        for (length, expected) in [
            (0usize, 32usize),
            (1, 32),
            (30, 32),
            (31, 32),
            (32, 36),
            (100, 104),
            (1000, 1024),
            (65535, 65536),
            (1_000_000, 1_015_808),
        ] {
            assert_eq!(padded_length(length), expected, "length {length}");
        }
        for length in [0usize, 1, 15, 31, 32, 100, 1000] {
            let data: Vec<u8> = (0..length).map(|i| (i * 7 + 3) as u8).collect();
            let padded = pad(&data);
            assert_eq!(padded.len(), padded_length(length));
            assert_eq!(unpad(&padded).unwrap(), data);
        }
        assert_eq!(unpad(&[0u8; 32]), Err(SyncCryptoError::InvalidPadding));
    }

    #[test]
    fn identifiers_and_associated_data_are_unambiguous() {
        assert!(validate_id("a1b2c3d4-e5f6-4a07-8b18-c29d3e4f5a60", "id").is_ok());
        assert!(validate_id("A1B2C3D4-E5F6-4A07-8B18-C29D3E4F5A60", "id").is_err());
        assert!(validate_id("not-a-uuid", "id").is_err());
        // Length prefixes stop field concatenation collisions.
        assert_ne!(fields(&["ab", "c"]), fields(&["a", "bc"]));
        let ctx = RecordContext::new(
            "6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5",
            "a1b2c3d4-e5f6-4a07-8b18-c29d3e4f5a60",
            2,
            "1763500000000.00042.0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6",
            false,
        );
        let aad = ctx.associated_data(1);
        // fields() length-prefixes every value (UInt16 big-endian), so field boundaries are unambiguous.
        assert_eq!(&aad[..2], &10u16.to_be_bytes());
        assert_eq!(&aad[2..12], b"matilde/v1");
        assert_ne!(aad, ctx.associated_data(2));
    }

    #[test]
    fn account_key_check_is_an_hmac_of_the_epoch() {
        let key = AccountKey::from_bytes(
            1,
            &b64_decode("P3qUz/mq08ec+IYgzmo7aCvNitxg6DD9+U5GzaOv3fI=").unwrap(),
        )
        .unwrap();
        let expected = b64_decode("Y5y3jwGF0wm69tGZglNOTw2sGEy0HzqDhnxSGak6Q44=").unwrap();
        assert!(key.verify(&expected));
        assert_eq!(b64_encode(&key.check()), b64_encode(&expected));
    }

    #[test]
    fn wordlist_is_sorted_and_complete() {
        assert_eq!(wordlist::WORDS.len(), 2048);
        assert!(wordlist::WORDS.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(wordlist::WORDS[0], "abandon");
        assert_eq!(wordlist::WORDS[2047], "zoo");
        assert_eq!(completions("aban", 4), vec!["abandon"]);
        assert_eq!(resolve_word("aban"), Some("abandon".to_string()));
        assert!(resolve_word("zzzz").is_none());
        assert!(is_word_prefix("case"));
    }

    #[test]
    fn recovery_words_round_trip() {
        let entropy: [u8; 16] = entropy_from_words(
            "HAWK jelly alone omit illness fee theme recall trouble govern aisle enhance",
        )
        .unwrap();
        assert_eq!(
            words_for_entropy(&entropy).join(" "),
            "hawk jelly alone omit illness fee theme recall trouble govern aisle enhance"
        );
        let key = SyncRecoveryKey::from_entropy(&entropy);
        let parsed = SyncRecoveryKey::parse("1. hawk 2. jelly, 3. alone, 4. omit, 5. illness, 6. fee, 7. theme, 8. recall, 9. trouble, 10. govern, 11. aisle, 12. enhance").unwrap();
        assert_eq!(parsed.key, key.key);
        assert_eq!(parsed.code(), key.code());
        assert_eq!(SyncRecoveryKey::format_of(&key.code()), Some(RecoveryKeyFormat::Words));

        // A swapped pair is caught by the BIP-0039 checksum.
        let swapped = "jelly hawk alone omit illness fee theme recall trouble govern aisle enhance";
        assert_eq!(
            entropy_from_words(swapped),
            Err(SyncCryptoError::RecoveryCodeTypo)
        );
        assert_eq!(
            entropy_from_words("hawk jelly alone"),
            Err(SyncCryptoError::InvalidRecoveryCode)
        );
        // Prefixes of at least four letters work.
        let shortened = "hawk jell alon omit illn fee them reca trou gove aisl enha";
        assert_eq!(entropy_from_words(shortened).unwrap(), entropy);
    }

    #[test]
    fn legacy_mtld_codes_round_trip() {
        let key = SyncRecoveryKey::from_bytes(&[0u8; 32]).unwrap();
        assert_eq!(
            key.code(),
            "MTLD-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0006"
        );
        let all_ones = SyncRecoveryKey::from_bytes(&[0xffu8; 32]).unwrap();
        assert_eq!(
            all_ones.code(),
            "MTLD-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZT"
        );
        let sample = "MTLD-ZPGC-85M1-HADT-1DZW-FQ4P-M260-T07B-DNJ1-MHW4-TH06-7YM5-MHPK-0C6N";
        let parsed = SyncRecoveryKey::parse(sample).unwrap();
        assert_eq!(
            b64_encode(&parsed.key),
            "/aDEFoGKm6C3/H3JagjA0A621kGkeE1EBj+oWkbTAw0="
        );
        assert_eq!(parsed.code(), sample);
        assert_eq!(SyncRecoveryKey::format_of(sample), Some(RecoveryKeyFormat::Legacy));
        // Case-insensitive, prefix optional, look-alikes accepted.
        let loose = sample.to_lowercase().replace('-', " ").replace("mtld", "");
        assert_eq!(SyncRecoveryKey::parse(&loose).unwrap().key, parsed.key);
        // A flipped character fails the check bits.
        let typo = sample.replacen("ZPGC", "ZPGD", 1);
        assert_eq!(SyncRecoveryKey::parse(&typo), Err(SyncCryptoError::RecoveryCodeTypo));
    }
}
