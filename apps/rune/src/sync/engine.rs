//! The push/pull loop (SYNC-07, `SyncEngine.swift`). Runs on the sync worker thread, talks to
//! the server through a `SyncTransport` and to the local data through a `SyncLocalStore`.
//! Holds no plaintext beyond one batch at a time and logs nothing.
//!
//! One `sync()`:
//! 1. Bind the account: a different user forgets every server acknowledgement and the cursor.
//! 2. Pull pages since the cursor. Each row is decrypted, resolved with `resolve` and applied.
//! 3. Push pending records in batches; stale/conflict rejections carry a server row that is
//!    resolved like a pulled row and sent again in the next round.

use std::collections::{HashMap, HashSet};

use crate::sync::crypto::{
    self, AccountKeyRing, BLOB_DEFAULT_CHUNK_SIZE, BlobKey, SyncCryptoError, open_blob,
    seal_blob_random,
};
use crate::sync::ledger::{SyncCursor, now_ms};
use crate::sync::records::{
    BLOB_FIELD, BLOB_KEY_FIELD, CodecError, Hlc, JsonValue, ModelError,
    SyncBlobReference, SyncRecord, SyncRecordType, SyncStep, codec_change, codec_open,
    frame_plaintext, reference_frame, reference_in_frame, resolve, unframe_plaintext,
};
use crate::sync::store::{SyncLocalStore, ApplyReport};
use crate::sync::wire::{
    SyncError, SyncLimits, SyncPullResponse, SyncPushResponse, SyncTransport, SyncWireChange,
    SyncWireRow,
};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub pushed: usize,
    pub pulled: usize,
    pub applied: usize,
    pub conflicts: usize,
    /// Rows that failed authentication (tampered, wrong key, another account): skipped.
    pub unreadable: usize,
    /// Records the server refused for a clock too far ahead; retried next time.
    pub clock_rejected: usize,
    pub requests: usize,
    pub blobs_uploaded: usize,
    pub blobs_downloaded: usize,
    pub quota_exceeded: bool,
}

pub const MAX_PUSH_ROUNDS: usize = 10;
pub const PUSH_WINDOW: usize = 5_000;

/// A decrypted row, ready to resolve.
struct Decoded {
    record: SyncRecord,
    asset: Option<SyncBlobReference>,
}

struct Outgoing {
    record: SyncRecord,
    change: SyncWireChange,
}

pub struct SyncEngine<'a, T: SyncTransport, S: SyncLocalStore> {
    transport: &'a T,
    store: &'a mut S,
    ring: AccountKeyRing,
    report: SyncReport,
}

impl<'a, T: SyncTransport, S: SyncLocalStore> SyncEngine<'a, T, S> {
    pub fn new(transport: &'a T, store: &'a mut S, ring: AccountKeyRing) -> Self {
        Self { transport, store, ring, report: SyncReport::default() }
    }

    pub fn update_ring(&mut self, ring: AccountKeyRing) {
        self.ring = ring;
    }

    /// Pull, then push. Whatever was applied or acknowledged before an error stays.
    pub fn sync(&mut self) -> Result<SyncReport, SyncError> {
        self.report = SyncReport::default();
        self.bind_account()?;
        self.pull_all()?;
        self.push_all()?;
        Ok(self.report.clone())
    }

    fn bind_account(&mut self) -> Result<(), SyncError> {
        let cursor = self.store.cursor()?;
        if cursor.user_id.as_deref() != Some(self.ring.user_id.as_str()) {
            self.store.reset_server_state(&self.ring.user_id, true)?;
        }
        Ok(())
    }

    // MARK: Pull

    fn pull_all(&mut self) -> Result<(), SyncError> {
        self.store.track()?;
        let mut cursor = self.store.cursor()?;
        let mut restarted = false;
        loop {
            let page: SyncPullResponse = self.transport.pull(cursor.since, SyncLimits::PULL_PAGE_SIZE)?;
            self.report.requests += 1;
            let epoch_changed = cursor.epoch.is_some() && cursor.epoch.as_deref() != Some(page.epoch.as_str());
            if (page.resync || epoch_changed) && !restarted {
                // The server's store was reset or restored: read everything again.
                restarted = true;
                self.store.reset_server_state(&self.ring.user_id, false)?;
                cursor = SyncCursor { user_id: Some(self.ring.user_id.clone()), since: 0, epoch: Some(page.epoch.clone()) };
                self.store.save_cursor(&cursor)?;
                continue;
            }
            if !page.rows.is_empty() {
                self.store.track()?;
                self.apply_rows(&page.rows, true)?;
            }
            cursor = SyncCursor { user_id: Some(self.ring.user_id.clone()), since: page.next_since, epoch: Some(page.epoch.clone()) };
            self.store.save_cursor(&cursor)?;
            if !page.has_more {
                break;
            }
        }
        Ok(())
    }

    fn apply_rows(&mut self, rows: &[SyncWireRow], pulled: bool) -> Result<(), SyncError> {
        // The newest row per id wins (a page never holds two, but rejected rows can repeat).
        let mut latest: HashMap<&str, &SyncWireRow> = HashMap::new();
        for row in rows {
            match latest.get(row.id.as_str()) {
                Some(existing) if existing.hlc >= row.hlc => {}
                _ => {
                    latest.insert(&row.id, row);
                }
            }
        }
        let ordered: Vec<&SyncWireRow> = rows.iter().filter(|row| latest.get(row.id.as_str()) == Some(row)).collect();
        let ids: Vec<String> = ordered.iter().map(|row| row.id.clone()).collect();
        let states = self.store.local_states(&ids)?;
        let mut steps: Vec<SyncStep> = Vec::new();
        let mut assets: HashMap<String, SyncBlobReference> = HashMap::new();
        if let Some(newest) = ordered.iter().filter_map(|row| Hlc::parse(&row.hlc)).max() {
            self.store.observe_clock(&newest)?;
        }
        for row in &ordered {
            let (Some(rtype), Some(hlc)) = (SyncRecordType::from_raw(row.rtype), Hlc::parse(&row.hlc)) else {
                self.report.unreadable += 1;
                continue;
            };
            if pulled {
                self.report.pulled += 1;
            }
            let state = states.get(&row.id);
            // Our own version coming back: no need to decrypt it.
            if let Some(state) = state {
                if state.hlc == hlc {
                    if state.server_hlc.as_ref() != Some(&hlc) {
                        steps.push(SyncStep::Acknowledge { id: row.id.clone(), server: hlc });
                    }
                    continue;
                }
                if state.server_hlc.as_ref() == Some(&hlc) {
                    continue;
                }
            }
            let Some(decoded) = self.decode(row, rtype, &hlc)? else {
                continue;
            };
            if let Some(asset) = &decoded.asset {
                assets.insert(row.id.clone(), asset.clone());
            }
            // Generate fresh local clocks for merged records.
            let mut new_hlc = || -> Hlc {
                match self.store.next_hlc() {
                    Ok(hlc) => hlc,
                    Err(_) => {
                        let device = self.store.device_id();
                        Hlc::new(now_ms().max(0) as u64, 0, &device)
                    }
                }
            };
            let resolved = resolve(state, &decoded.record, &mut new_hlc);
            steps.extend(resolved);
        }
        if steps.is_empty() {
            return Ok(());
        }
        let mut blobs: HashMap<String, Vec<u8>> = HashMap::new();
        for step in &steps {
            if let SyncStep::Write { record, .. } = step {
                if record.rtype == SyncRecordType::Asset && !record.deleted {
                    if let Some(reference) = assets.get(&record.id) {
                        if let Some(data) = self.download_blob(reference)? {
                            blobs.insert(record.id.clone(), data);
                        }
                    }
                }
            }
        }
        let report: ApplyReport = self.store.apply(&steps, &blobs)?;
        self.report.applied += report.applied;
        self.report.conflicts += report.conflicts;
        Ok(())
    }

    /// Decrypts a row. None (counted unreadable) when it fails authentication or doesn't
    /// parse: a tampered or foreign row must never reach the local data.
    fn decode(&mut self, row: &SyncWireRow, rtype: SyncRecordType, hlc: &Hlc) -> Result<Option<Decoded>, SyncError> {
        if row.deleted {
            let record = SyncRecord::decode(&row.id, rtype, hlc.clone(), true, None)
                .map_err(|_| SyncError::Protocol("tombstone"))?;
            return Ok(Some(Decoded { record, asset: None }));
        }
        let framed = match codec_open(row, rtype, hlc, &self.ring) {
            Ok(Some(framed)) => framed,
            Ok(None) => return Ok(None),
            Err(SyncCryptoError::UnknownKey(id)) => return Err(SyncError::UnknownKey(id)),
            Err(_) => {
                self.report.unreadable += 1;
                return Ok(None);
            }
        };
        let mut framed = framed;
        match reference_in_frame(&framed) {
            Ok(Some(reference)) => {
                if row.blob_id.as_deref() != Some(reference.blob.as_str()) {
                    self.report.unreadable += 1;
                    return Ok(None);
                }
                match self.download_blob(&reference)? {
                    Some(data) => framed = data,
                    None => return Ok(None),
                }
            }
            Ok(None) => {}
            Err(CodecError::MalformedFrame) => {
                self.report.unreadable += 1;
                return Ok(None);
            }
            Err(_) => unreachable!(),
        }
        let plaintext = match unframe_plaintext(&framed) {
            Ok(plaintext) => plaintext,
            Err(_) => {
                self.report.unreadable += 1;
                return Ok(None);
            }
        };
        let mut record = match SyncRecord::decode(&row.id, rtype, hlc.clone(), false, Some(&plaintext)) {
            Ok(record) => record,
            Err(ModelError::InvalidPayload) | Err(ModelError::UnsupportedSchema(_)) | Err(ModelError::MissingFields) => {
                self.report.unreadable += 1;
                return Ok(None);
            }
        };
        let mut asset = None;
        if rtype == SyncRecordType::Asset {
            let blob = record.fields.remove(BLOB_FIELD);
            let key = record.fields.remove(BLOB_KEY_FIELD);
            record.field_hlcs.remove(BLOB_FIELD);
            record.field_hlcs.remove(BLOB_KEY_FIELD);
            if let (Some(id), Some(key_text)) = (blob.as_ref().and_then(JsonValue::as_str), key.as_ref().and_then(JsonValue::as_str)) {
                if row.blob_id.as_deref() == Some(id) {
                    if let Some(key_bytes) = crypto::b64_decode(key_text) {
                        if let Ok(blob_key) = BlobKey::from_bytes(&key_bytes) {
                            let size = record
                                .fields
                                .get("size")
                                .and_then(JsonValue::as_f64)
                                .map(|value| value as u64)
                                .unwrap_or(0);
                            asset = Some(SyncBlobReference { blob: id.to_string(), key: blob_key.key, size });
                        }
                    }
                }
            }
        }
        Ok(Some(Decoded { record, asset }))
    }

    /// None when the blob is gone from the server (counted unreadable).
    fn download_blob(&mut self, reference: &SyncBlobReference) -> Result<Option<Vec<u8>>, SyncError> {
        let sealed = match self.transport.download_blob(&reference.blob) {
            Ok(data) => {
                self.report.requests += 1;
                data
            }
            Err(SyncError::Server(error)) if error.status == 404 => {
                self.report.requests += 1;
                self.report.unreadable += 1;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        self.report.blobs_downloaded += 1;
        let key = BlobKey { key: reference.key };
        match open_blob(&sealed, &reference.blob, &key) {
            Ok(data) => Ok(Some(data)),
            Err(_) => {
                self.report.unreadable += 1;
                Ok(None)
            }
        }
    }

    // MARK: Push

    fn push_all(&mut self) -> Result<(), SyncError> {
        let mut skipped: HashSet<String> = HashSet::new();
        for _ in 0..MAX_PUSH_ROUNDS {
            let records: Vec<SyncRecord> = self
                .store
                .pending_records(PUSH_WINDOW)?
                .into_iter()
                .filter(|record| !skipped.contains(&record.id))
                .collect();
            if records.is_empty() {
                return Ok(());
            }
            let mut batch: Vec<Outgoing> = Vec::new();
            let mut bytes = 0usize;
            let mut progressed = false;
            for record in records.iter() {
                let Some(outgoing) = self.prepare(record.clone())? else {
                    skipped.insert(record.id.clone());
                    continue;
                };
                let size = outgoing.change.ciphertext_bytes();
                if !batch.is_empty()
                    && (batch.len() >= SyncLimits::PUSH_MAX_CHANGES
                        || bytes + size > SyncLimits::PUSH_MAX_CIPHERTEXT_BYTES)
                {
                    if self.send(&batch, &mut skipped)? {
                        progressed = true;
                    }
                    batch.clear();
                    bytes = 0;
                }
                batch.push(outgoing);
                bytes += size;
            }
            if !batch.is_empty() && self.send(&batch, &mut skipped)? {
                progressed = true;
            }
            if !progressed && records.iter().all(|record| skipped.contains(&record.id)) {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Encrypts one record (uploading its blob first for assets and oversize records). None
    /// when it can't be sent right now (an asset file that can't be read).
    fn prepare(&mut self, record: SyncRecord) -> Result<Option<Outgoing>, SyncError> {
        if record.deleted {
            let change = codec_change(&record, None, None, &self.ring)?;
            return Ok(Some(Outgoing { record, change }));
        }
        let mut sending = record.clone();
        let mut blob_id: Option<String> = None;
        if record.rtype == SyncRecordType::Asset {
            let reference = if let Some(cached) = self.store.cached_blob(&record.id, &record.hlc)? {
                cached
            } else {
                let payload = match record.payload::<crate::sync::records::AssetPayload>() {
                    Ok(payload) => payload,
                    Err(_) => return Ok(None),
                };
                let Some(data) = self.store.asset_data(&payload)? else {
                    return Ok(None);
                };
                if data.len() > SyncLimits::BLOB_MAX_BYTES - 64 * 1024 {
                    return Ok(None);
                }
                let reference = self.upload_blob(&data)?;
                self.store.cache_blob(&reference, &record.id, &record.hlc)?;
                reference
            };
            sending.fields.insert(BLOB_FIELD.into(), JsonValue::String(reference.blob.clone()));
            sending.fields.insert(BLOB_KEY_FIELD.into(), JsonValue::String(crypto::b64_encode(&reference.key)));
            sending.field_hlcs.insert(BLOB_FIELD.into(), record.hlc.clone());
            sending.field_hlcs.insert(BLOB_KEY_FIELD.into(), record.hlc.clone());
            blob_id = Some(reference.blob);
        }
        let Some(plaintext) = sending.plaintext() else {
            return Ok(None);
        };
        let mut framed = frame_plaintext(&plaintext, true);
        if framed.len() > SyncLimits::RECORD_MAX_CIPHERTEXT_BYTES - 64 * 1024 {
            if framed.len() > SyncLimits::BLOB_MAX_BYTES - 64 * 1024 {
                return Ok(None);
            }
            let reference = if let Some(cached) = self.store.cached_blob(&record.id, &record.hlc)? {
                cached
            } else {
                let reference = self.upload_blob(&framed)?;
                self.store.cache_blob(&reference, &record.id, &record.hlc)?;
                reference
            };
            framed = reference_frame(&reference);
            blob_id = Some(reference.blob);
        }
        let change = codec_change(&sending, Some(&framed), blob_id.as_deref(), &self.ring)?;
        Ok(Some(Outgoing { record: sending, change }))
    }

    fn upload_blob(&mut self, data: &[u8]) -> Result<SyncBlobReference, SyncError> {
        let id = uuid::Uuid::new_v4().hyphenated().to_string();
        let key = BlobKey::generate();
        let sealed = seal_blob_random(data, &id, &key, BLOB_DEFAULT_CHUNK_SIZE)?;
        self.transport.upload_blob(&id, &sealed)?;
        self.report.requests += 1;
        self.report.blobs_uploaded += 1;
        Ok(SyncBlobReference { blob: id, key: key.key, size: data.len() as u64 })
    }

    /// Sends one batch. True if anything was accepted or resolved (so another round makes sense).
    fn send(&mut self, batch: &[Outgoing], skipped: &mut HashSet<String>) -> Result<bool, SyncError> {
        let changes: Vec<SyncWireChange> = batch.iter().map(|outgoing| outgoing.change.clone()).collect();
        let response: SyncPushResponse = self.transport.push(&changes)?;
        self.report.requests += 1;
        let sent: HashMap<&str, &SyncRecord> =
            batch.iter().map(|outgoing| (outgoing.record.id.as_str(), &outgoing.record)).collect();
        let mut accepted: Vec<(String, Hlc)> = Vec::new();
        for item in &response.accepted {
            if let Some(record) = sent.get(item.id.as_str()) {
                accepted.push((record.id.clone(), record.hlc.clone()));
            }
        }
        self.store.mark_accepted(&accepted)?;
        self.report.pushed += accepted.len();
        let mut rows: Vec<SyncWireRow> = Vec::new();
        let mut blob_missing = false;
        for rejection in &response.rejected {
            match rejection.reason.as_str() {
                "stale" | "conflict" => match &rejection.row {
                    Some(row) => rows.push(row.clone()),
                    None => {
                        skipped.insert(rejection.id.clone());
                    }
                },
                "blob_missing" => {
                    // The blob expired or never arrived: upload it again next round.
                    self.store.forget_blob(&rejection.id)?;
                    blob_missing = true;
                }
                "clock" => {
                    self.report.clock_rejected += 1;
                    skipped.insert(rejection.id.clone());
                }
                "quota" => {
                    self.report.quota_exceeded = true;
                    skipped.insert(rejection.id.clone());
                }
                _ => {
                    skipped.insert(rejection.id.clone());
                }
            }
        }
        if !rows.is_empty() {
            self.store.track()?;
            self.apply_rows(&rows, false)?;
        }
        Ok(!accepted.is_empty() || !rows.is_empty() || blob_missing)
    }
}

#[allow(dead_code)]
fn _assert_sync_error_send(_: &(dyn Fn() -> SyncError + Send)) {}
