//! Sync change tracking (SYNC-02): the `sync_records` and `sync_meta` ledger in the
//! workspace database. The Markdown files and the app's own tables stay the source of
//! truth and are never rewritten by tracking.
//!
//! `track_sync_changes()` compares the current local data with `sync_records`: a changed
//! record gets a new HLC (only for the fields that changed), a vanished entity becomes a
//! tombstone. Records are pending while `hlc != server_hlc`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::comments::stored_id;
use crate::sync::records::{
    AssetPayload, BodyPayload, CommentPayload, DraftPayload, FolderPayload, Hlc, HybridClock,
    JsonValue, MessagePayload, ReadMarkerPayload, SnapshotPayload, StashPayload, SyncId, SyncRecord,
    SyncRecordType, ThreadPayload, TrashedPayload, payload_fields,
};
use crate::workspace::{Workspace, WorkspaceError};

pub const SYNC_LEDGER_VERSION: i64 = 1;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TrackResult {
    /// New records and new versions of changed records.
    pub updated: usize,
    /// Records whose entity disappeared.
    pub tombstoned: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDigest {
    /// SHA-256 of the field's canonical JSON.
    pub d: String,
    /// HLC of the field's last change.
    pub t: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerEntry {
    pub id: String,
    pub rtype: SyncRecordType,
    pub entity: String,
    pub hlc: Hlc,
    pub server_hlc: Option<Hlc>,
    pub deleted: bool,
    pub digest: Option<String>,
    pub fields: BTreeMap<String, FieldDigest>,
    pub fingerprint: Option<String>,
}

impl LedgerEntry {
    pub fn pending(&self) -> bool {
        self.server_hlc.as_ref() != Some(&self.hlc)
    }
}

/// The device-local sync position (stored in `sync_meta`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncCursor {
    pub user_id: Option<String>,
    pub since: i64,
    pub epoch: Option<String>,
}

/// One record as currently found in the local data.
pub(crate) enum Source {
    Present {
        id: String,
        rtype: SyncRecordType,
        entity: String,
        fingerprint: Option<String>,
        fields: BTreeMap<String, JsonValue>,
    },
    /// Exists but cannot be read right now (file missing, evicted, not UTF-8): keep the
    /// last known version, never tombstone it.
    Unavailable { id: String, rtype: SyncRecordType },
}

impl Source {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Present { id, .. } | Self::Unavailable { id, .. } => id,
        }
    }

    fn rtype(&self) -> SyncRecordType {
        match self {
            Self::Present { rtype, .. } | Self::Unavailable { rtype, .. } => *rtype,
        }
    }
}

/// An image in an `.assets` folder: its size and fingerprint, or None while it can't be read.
struct AssetFile {
    path: String,
    file: Option<(i64, String)>,
}

fn push_fields<T: Serialize>(sources: &mut Vec<Source>, rtype: SyncRecordType, id: String, entity: String, payload: &T) {
    if let Ok(fields) = payload_fields(payload) {
        sources.push(Source::Present { id, rtype, entity, fingerprint: None, fields });
    }
}

/// Size and modification time of a regular file, or None when it isn't one.
pub fn file_fingerprint(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
    Some(format!("{}:{modified}", meta.len()))
}

pub fn unix_seconds(time: std::time::SystemTime) -> f64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs_f64(),
        Err(error) => -error.duration().as_secs_f64(),
    }
}

fn ms_from_iso(raw: &str) -> Option<f64> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|date| date.timestamp_millis() as f64)
}

impl Workspace {
    // MARK: Ledger schema

    pub fn ensure_sync_ledger(&self) -> Result<(), WorkspaceError> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS sync_records (
                id TEXT PRIMARY KEY, type INTEGER NOT NULL, entity TEXT NOT NULL,
                hlc TEXT NOT NULL, server_hlc TEXT, deleted INTEGER NOT NULL DEFAULT 0,
                schema_version INTEGER NOT NULL, digest TEXT, fields TEXT NOT NULL DEFAULT '{}', fingerprint TEXT);
             CREATE TABLE IF NOT EXISTS sync_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS sync_blobs (id TEXT PRIMARY KEY, hlc TEXT NOT NULL, reference TEXT NOT NULL);",
        )?;
        self.db.execute(
            "INSERT OR IGNORE INTO sync_meta VALUES ('ledger_version', ?1)",
            params![SYNC_LEDGER_VERSION.to_string()],
        )?;
        Ok(())
    }

    pub fn sync_meta(&self, key: &str) -> Result<Option<String>, WorkspaceError> {
        Ok(self
            .db
            .query_row("SELECT value FROM sync_meta WHERE key = ?1", params![key], |row| row.get(0))
            .optional()?)
    }

    pub fn set_sync_meta(&self, key: &str, value: Option<&str>) -> Result<(), WorkspaceError> {
        match value {
            Some(value) => {
                self.db.execute(
                    "INSERT INTO sync_meta VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![key, value],
                )?;
            }
            None => {
                self.db.execute("DELETE FROM sync_meta WHERE key = ?1", params![key])?;
            }
        }
        Ok(())
    }

    pub fn encode_ledger_fields(fields: &BTreeMap<String, FieldDigest>) -> String {
        serde_json::to_string(fields).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn sync_ledger_entries(&self, id: Option<&str>) -> Result<Vec<LedgerEntry>, WorkspaceError> {
        self.ensure_sync_ledger()?;
        let mut statement = match id {
            Some(_) => self.db.prepare("SELECT id, type, entity, hlc, server_hlc, deleted, digest, fields, fingerprint FROM sync_records WHERE id = ?1")?,
            None => self.db.prepare("SELECT id, type, entity, hlc, server_hlc, deleted, digest, fields, fingerprint FROM sync_records")?,
        };
        let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<(String, i64, String, String, Option<String>, i64, Option<String>, String, Option<String>)> {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
            ))
        };
        let rows: Vec<_> = if let Some(id) = id {
            statement.query_map(params![id], map_row)?.collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            statement.query_map([], map_row)?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut out = Vec::new();
        for (id, raw_type, entity, hlc, server_hlc, deleted, digest, fields, fingerprint) in rows {
            let Some(rtype) = SyncRecordType::from_raw(raw_type) else { continue };
            let Some(hlc) = Hlc::parse(&hlc) else { continue };
            let fields: BTreeMap<String, FieldDigest> = serde_json::from_str(&fields).unwrap_or_default();
            out.push(LedgerEntry {
                id,
                rtype,
                entity,
                hlc,
                server_hlc: server_hlc.and_then(|value| Hlc::parse(&value)),
                deleted: deleted != 0,
                digest,
                fields,
                fingerprint,
            });
        }
        Ok(out)
    }

    // MARK: Clock

    pub fn sync_clock(&self, device_id: &str) -> Result<HybridClock, WorkspaceError> {
        self.ensure_sync_ledger()?;
        let mut clock = HybridClock::new(device_id);
        if let Some(stored) = self.sync_meta("clock")? {
            if let Some(hlc) = Hlc::parse(&stored) {
                clock.observe(&hlc);
            }
        }
        let newest: Option<String> = self
            .db
            .query_row("SELECT max(hlc) FROM sync_records", [], |row| row.get(0))
            .optional()?
            .flatten();
        if let Some(raw) = newest {
            if let Some(hlc) = Hlc::parse(&raw) {
                clock.observe(&hlc);
            }
        }
        Ok(clock)
    }

    pub fn save_sync_clock(&self, clock: &HybridClock) -> Result<(), WorkspaceError> {
        if let Some(last) = &clock.last {
            self.set_sync_meta("clock", Some(&last.to_string()))?;
        }
        Ok(())
    }

    pub fn sync_next_hlc(&self, device_id: &str, now_ms: i64) -> Result<Hlc, WorkspaceError> {
        let mut clock = self.sync_clock(device_id)?;
        let hlc = clock.next(now_ms);
        self.save_sync_clock(&clock)?;
        Ok(hlc)
    }

    pub fn observe_sync_clock(&self, device_id: &str, remote: &Hlc) -> Result<(), WorkspaceError> {
        let mut clock = self.sync_clock(device_id)?;
        clock.observe(remote);
        self.save_sync_clock(&clock)
    }

    // MARK: Sources

    pub(crate) fn sync_sources(&self) -> Result<Vec<Source>, WorkspaceError> {
        let mut sources = Vec::new();

        // Drafts and their bodies.
        let mut date_statement = self.db.prepare("SELECT created FROM draft_dates WHERE id = ?1")?;
        let mut draft_statement = self.db.prepare("SELECT id, path, family, parent, goal FROM drafts")?;
        let draft_rows: Vec<(String, String, String, Option<String>, String)> = draft_statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (raw_id, path, family, parent, goal) in draft_rows {
            let Some(id) = SyncId::canonical(&raw_id) else { continue };
            let Some(family) = SyncId::canonical(&family) else { continue };
            let created: Option<f64> = date_statement
                .query_row(params![raw_id], |row| row.get::<_, f64>(0))
                .optional()?
                .map(|seconds| (seconds * 1000.0).round());
            let draft_payload = DraftPayload {
                path: path.clone(),
                family,
                parent: parent.as_deref().and_then(SyncId::canonical),
                goal,
                created,
            };
            if let Ok(fields) = payload_fields(&draft_payload) {
                sources.push(Source::Present { id: id.clone(), rtype: SyncRecordType::Draft, entity: raw_id.clone(), fingerprint: None, fields });
            }

            // The draft's body lives in its Markdown file.
            let body_id = SyncId::derived("body", &id);
            match self.url(&path).ok().and_then(|url| file_fingerprint(&url).map(|fingerprint| (url, fingerprint))) {
                Some((url, fingerprint)) => match fs::read_to_string(&url) {
                    Ok(text) => {
                        let edited = fs::metadata(&url)
                            .ok()
                            .and_then(|meta| meta.modified().ok())
                            .map(|modified| (unix_seconds(modified) * 1000.0).round());
                        let payload = BodyPayload { draft: id.clone(), text, edited };
                        if let Ok(fields) = payload_fields(&payload) {
                            sources.push(Source::Present { id: body_id, rtype: SyncRecordType::Body, entity: raw_id, fingerprint: Some(fingerprint), fields });
                        }
                    }
                    Err(_) => sources.push(Source::Unavailable { id: body_id, rtype: SyncRecordType::Body }),
                },
                None => sources.push(Source::Unavailable { id: body_id, rtype: SyncRecordType::Body }),
            }
        }

        // Branch snapshots (immutable files in .matilde/snapshots).
        let mut snapshot_statement = self.db.prepare("SELECT id, source, child, path, created FROM snapshots")?;
        let snapshot_rows: Vec<(String, String, String, String, String)> = snapshot_statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (raw_id, raw_source, raw_child, path, created) in snapshot_rows {
            let (Some(id), Some(source), Some(child)) = (
                SyncId::canonical(&raw_id),
                SyncId::canonical(&raw_source),
                SyncId::canonical(&raw_child),
            ) else {
                continue;
            };
            let file = if path.starts_with(".matilde/snapshots/") && !path.contains("..") {
                self.root.join(&path)
            } else {
                continue;
            };
            match file_fingerprint(&file) {
                Some(fingerprint) => match fs::read_to_string(&file) {
                    Ok(text) => {
                        let payload = SnapshotPayload { source, child, text, created: ms_from_iso(&created) };
                        if let Ok(fields) = payload_fields(&payload) {
                            sources.push(Source::Present { id, rtype: SyncRecordType::Snapshot, entity: raw_id, fingerprint: Some(fingerprint), fields });
                        }
                    }
                    Err(_) => sources.push(Source::Unavailable { id, rtype: SyncRecordType::Snapshot }),
                },
                None => sources.push(Source::Unavailable { id, rtype: SyncRecordType::Snapshot }),
            }
        }

        self.stash_sources(&mut sources)?;
        self.comment_sources(&mut sources)?;
        self.review_sources(&mut sources)?;

        // Folders and images (relative paths; hidden folders and symlinks skipped).
        let (folders, assets) = self.sync_files()?;
        for asset in assets {
            let id = SyncId::derived("asset", &asset.path);
            let present = asset.file.and_then(|(size, fingerprint)| {
                let fields = payload_fields(&AssetPayload { path: asset.path.clone(), size }).ok()?;
                Some((fingerprint, fields))
            });
            sources.push(match present {
                Some((fingerprint, fields)) => Source::Present {
                    id,
                    rtype: SyncRecordType::Asset,
                    entity: asset.path,
                    fingerprint: Some(fingerprint),
                    fields,
                },
                None => Source::Unavailable { id, rtype: SyncRecordType::Asset },
            });
        }
        for folder in folders {
            let id = SyncId::derived("folder", &folder);
            if let Ok(fields) = payload_fields(&FolderPayload { path: folder.clone() }) {
                sources.push(Source::Present { id, rtype: SyncRecordType::Folder, entity: folder, fingerprint: None, fields });
            }
        }

        // The Trash archive (newest row per draft wins).
        if self.sync_table_exists("trashed_drafts")? {
            let mut statement = self.db.prepare("SELECT id, path, family, parent, goal, trashed_at FROM trashed_drafts ORDER BY rowid")?;
            let rows: Vec<(String, String, String, Option<String>, String, Option<String>)> = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (raw_id, path, family, parent, goal, trashed_at) in rows {
                let (Some(draft), Some(family)) = (SyncId::canonical(&raw_id), SyncId::canonical(&family)) else {
                    continue;
                };
                let id = SyncId::derived("trashed", &draft);
                sources.retain(|source| source.id() != id);
                let payload = TrashedPayload {
                    draft,
                    path,
                    family,
                    parent: parent.as_deref().and_then(SyncId::canonical),
                    goal,
                    trashed_at: trashed_at.as_deref().and_then(ms_from_iso),
                };
                if let Ok(fields) = payload_fields(&payload) {
                    sources.push(Source::Present { id, rtype: SyncRecordType::Trashed, entity: raw_id, fingerprint: None, fields });
                }
            }
        }
        Ok(sources)
    }

    fn sync_table_exists(&self, name: &str) -> Result<bool, WorkspaceError> {
        let count: i64 = self.db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![name],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// Stashes: one file per family in `.matilde/stashes`.
    fn stash_sources(&self, sources: &mut Vec<Source>) -> Result<(), WorkspaceError> {
        let Ok(directory) = self.stash_directory() else {
            return Ok(());
        };
        let Ok(entries) = fs::read_dir(&directory) else { return Ok(()) };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            // A stash file iCloud evicted (`.name.md.icloud`) is still there.
            let evicted = name.strip_prefix('.').and_then(|name| name.strip_suffix(".md.icloud"));
            if let Some(family) = evicted.and_then(SyncId::canonical) {
                sources.push(Source::Unavailable { id: SyncId::derived("stash", &family), rtype: SyncRecordType::Stash });
                continue;
            }
            let Some(family) = name.strip_suffix(".md").and_then(SyncId::canonical) else { continue };
            let path = entry.path();
            if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
                continue;
            }
            let id = SyncId::derived("stash", &family);
            let fields = fs::read_to_string(&path)
                .ok()
                .and_then(|text| payload_fields(&StashPayload { family: family.clone(), text }).ok());
            sources.push(match (file_fingerprint(&path), fields) {
                (Some(fingerprint), Some(fields)) => Source::Present {
                    id,
                    rtype: SyncRecordType::Stash,
                    entity: family,
                    fingerprint: Some(fingerprint),
                    fields,
                },
                _ => Source::Unavailable { id, rtype: SyncRecordType::Stash },
            });
        }
        Ok(())
    }

    fn comment_sources(&self, sources: &mut Vec<Source>) -> Result<(), WorkspaceError> {
        if !self.sync_table_exists("user_comments")? {
            return Ok(());
        }
        self.ensure_user_comments()?;
        let mut statement = self.db.prepare(
            "SELECT id, draft_id, body, location, length, quote, prefix, suffix, created, modified, archived, author FROM user_comments",
        )?;
        let rows = statement.query_map([], |row| {
            let raw: String = row.get(0)?;
            let draft: String = row.get(1)?;
            Ok((
                raw,
                CommentPayload {
                    draft,
                    body: row.get(2)?,
                    location: row.get(3)?,
                    length: row.get(4)?,
                    quote: row.get(5)?,
                    prefix: row.get(6)?,
                    suffix: row.get(7)?,
                    created: (row.get::<_, f64>(8)? * 1000.0).round(),
                    modified: (row.get::<_, f64>(9)? * 1000.0).round(),
                    archived: row.get::<_, i64>(10)? != 0,
                    author: row.get::<_, Option<String>>(11)?.filter(|author| !author.is_empty()),
                },
            ))
        })?;
        for row in rows {
            let (raw, mut payload) = row?;
            let (Some(id), Some(draft)) = (SyncId::canonical(&raw), SyncId::canonical(&payload.draft)) else {
                continue;
            };
            payload.draft = draft;
            push_fields(sources, SyncRecordType::Comment, id, raw, &payload);
        }
        Ok(())
    }

    /// Ask Matilde reviews, normalised into threads, messages and read markers.
    fn review_sources(&self, sources: &mut Vec<Source>) -> Result<(), WorkspaceError> {
        if !self.sync_table_exists("writing_reviews")? {
            return Ok(());
        }
        for review in self.stored_reviews(None)? {
            let Some(draft) = SyncId::canonical(&review.draft_id) else { continue };
            for comment in &review.comments {
                let thread = comment.id.to_string();
                let entity = stored_id(&comment.id);
                push_fields(
                    sources,
                    SyncRecordType::Thread,
                    thread.clone(),
                    entity.clone(),
                    &ThreadPayload {
                        review: review.id.to_string(),
                        draft: draft.clone(),
                        review_created: (review.created * 1000.0).round(),
                        model: review.model.clone(),
                        revision: review.revision.clone(),
                        stale: review.stale,
                        quote: comment.suggestion.quote.clone(),
                        prefix: comment.suggestion.prefix.clone(),
                        suffix: comment.suggestion.suffix.clone(),
                        explanation: comment.suggestion.explanation.clone(),
                        replacement: comment.suggestion.replacement.clone(),
                        location: comment.location as i64,
                        length: comment.length as i64,
                        status: comment.status.clone(),
                        user_initiated: comment.user_initiated,
                        rewrite_quote: comment.rewrite_quote.clone(),
                        rewrite_message: comment.rewrite_message_id.map(|id| id.to_string()),
                        initial_replacement: comment.initial_replacement.clone(),
                    },
                );
                push_fields(
                    sources,
                    SyncRecordType::ReadMarker,
                    SyncId::derived("read", &thread),
                    entity,
                    &ReadMarkerPayload { thread: thread.clone(), unread: comment.is_unread() },
                );
                for (index, message) in comment.messages.iter().flatten().enumerate() {
                    push_fields(
                        sources,
                        SyncRecordType::Message,
                        message.id.to_string(),
                        stored_id(&message.id),
                        &MessagePayload {
                            thread: thread.clone(),
                            index: index as i64,
                            role: message.role.clone(),
                            text: message.text.clone(),
                            delivery: message.delivery.clone(),
                            replacement: message.replacement.clone(),
                        },
                    );
                }
            }
        }
        Ok(())
    }

    /// Folders, and the files in every `.assets` folder.
    fn sync_files(&self) -> Result<(Vec<String>, Vec<AssetFile>), WorkspaceError> {
        let mut folders = Vec::new();
        let mut assets = Vec::new();
        let mut pending: Vec<(std::path::PathBuf, String)> = vec![(self.root.clone(), String::new())];
        while let Some((directory, relative)) = pending.pop() {
            let Ok(entries) = fs::read_dir(&directory) else { continue };
            for entry in entries.flatten() {
                let name = crate::platform::note_name(&entry.file_name().to_string_lossy());
                if name.starts_with('.') && name != ".assets" {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    continue;
                }
                let path = if relative.is_empty() { name.clone() } else { format!("{relative}/{name}") };
                if name == ".assets" {
                    for file in fs::read_dir(entry.path()).into_iter().flatten().flatten() {
                        let file_name = crate::platform::note_name(&file.file_name().to_string_lossy());
                        if let Some(hidden) = file_name.strip_prefix('.') {
                            // `.name.png.icloud`: an evicted image keeps its record.
                            if let Some(original) = hidden.strip_suffix(".icloud").filter(|name| !name.is_empty()) {
                                assets.push(AssetFile { path: format!("{path}/{original}"), file: None });
                            }
                            continue;
                        }
                        let Some(fingerprint) = file_fingerprint(&file.path()) else { continue };
                        let Ok(meta) = fs::metadata(file.path()) else { continue };
                        assets.push(AssetFile {
                            path: format!("{path}/{file_name}"),
                            file: Some((meta.len() as i64, fingerprint)),
                        });
                    }
                    continue;
                }
                folders.push(path.clone());
                pending.push((entry.path(), path));
            }
        }
        Ok((folders, assets))
    }

    // MARK: Tracking

    /// Bring the ledger up to date with the local data. Safe to run at any time and any
    /// number of times; it never modifies the Markdown files or the app's own tables.
    pub fn track_sync_changes(&self, device_id: &str, now_ms: i64) -> Result<TrackResult, WorkspaceError> {
        self.ensure_sync_ledger()?;
        let mut sources = self.sync_sources()?;
        sources.sort_by(|a, b| (a.rtype().raw(), a.id()).cmp(&(b.rtype().raw(), b.id())));
        let entries: HashMap<String, LedgerEntry> =
            self.sync_ledger_entries(None)?.into_iter().map(|entry| (entry.id.clone(), entry)).collect();
        let mut clock = self.sync_clock(device_id)?;
        let mut result = TrackResult::default();
        let mut seen: HashSet<String> = HashSet::new();

        self.db.execute("BEGIN IMMEDIATE", [])?;
        let outcome = (|| -> Result<(), WorkspaceError> {
            for source in &sources {
                if !seen.insert(source.id().to_string()) {
                    continue;
                }
                let Source::Present { id, rtype, entity, fingerprint, fields } = source else {
                    continue;
                };
                let previous = entries.get(id);
                if let Some(previous) = previous {
                    if !previous.deleted && previous.fingerprint == *fingerprint && fingerprint.is_some() {
                        continue;
                    }
                }
                let mut digests: BTreeMap<String, String> = BTreeMap::new();
                for (key, value) in fields {
                    digests.insert(key.clone(), value.digest());
                }
                let digest = JsonValue::Object(fields.clone()).digest();
                if let Some(previous) = previous {
                    if !previous.deleted && previous.digest.as_deref() == Some(digest.as_str()) && previous.rtype == *rtype {
                        if previous.fingerprint != *fingerprint {
                            self.db.execute(
                                "UPDATE sync_records SET fingerprint = ?1 WHERE id = ?2",
                                params![fingerprint, id],
                            )?;
                        }
                        continue;
                    }
                }
                let hlc = clock.next(now_ms);
                let mut clocks: BTreeMap<String, FieldDigest> = BTreeMap::new();
                for (key, value) in &digests {
                    let reused = previous.and_then(|entry| {
                        if entry.deleted {
                            return None;
                        }
                        entry.fields.get(key).filter(|field| field.d == *value).cloned()
                    });
                    clocks.insert(
                        key.clone(),
                        reused.unwrap_or(FieldDigest { d: value.clone(), t: hlc.to_string() }),
                    );
                }
                self.db.execute(
                    "INSERT INTO sync_records (id, type, entity, hlc, server_hlc, deleted, schema_version, digest, fields, fingerprint)
                     VALUES (?1, ?2, ?3, ?4, NULL, 0, 1, ?5, ?6, ?7)
                     ON CONFLICT(id) DO UPDATE SET type = excluded.type, entity = excluded.entity, hlc = excluded.hlc,
                        deleted = 0, schema_version = excluded.schema_version, digest = excluded.digest,
                        fields = excluded.fields, fingerprint = excluded.fingerprint",
                    params![id, rtype.raw() as i64, entity, hlc.to_string(), digest, Self::encode_ledger_fields(&clocks), fingerprint],
                )?;
                result.updated += 1;
            }

            // Threads of a review this version can't read are still there.
            let unreadable_reviews = self.has_unreadable_reviews()?;
            let hidden = |rtype: SyncRecordType| {
                unreadable_reviews
                    && matches!(rtype, SyncRecordType::Thread | SyncRecordType::Message | SyncRecordType::ReadMarker)
            };
            let mut vanished: Vec<&LedgerEntry> = entries
                .values()
                .filter(|entry| !entry.deleted && !seen.contains(&entry.id) && !hidden(entry.rtype))
                .collect();
            vanished.sort_by(|a, b| (a.rtype.raw(), &a.id).cmp(&(b.rtype.raw(), &b.id)));
            for entry in vanished {
                let hlc = clock.next(now_ms);
                self.db.execute(
                    "UPDATE sync_records SET hlc = ?1, deleted = 1, digest = NULL, fields = '{}', fingerprint = NULL WHERE id = ?2",
                    params![hlc.to_string(), entry.id],
                )?;
                result.tombstoned += 1;
            }
            self.save_sync_clock(&clock)?;
            Ok(())
        })();
        match outcome {
            Ok(()) => {
                self.db.execute("COMMIT", [])?;
                Ok(result)
            }
            Err(error) => {
                let _ = self.db.execute("ROLLBACK", []);
                Err(error)
            }
        }
    }

    // MARK: Reading records for sync

    fn record_from_entry(&self, entry: &LedgerEntry, fields: BTreeMap<String, JsonValue>) -> SyncRecord {
        let mut clocks = BTreeMap::new();
        if !entry.deleted {
            for key in fields.keys() {
                let clock = entry
                    .fields
                    .get(key)
                    .and_then(|field| Hlc::parse(&field.t))
                    .unwrap_or_else(|| entry.hlc.clone());
                clocks.insert(key.clone(), clock);
            }
        }
        SyncRecord::new(
            &entry.id,
            entry.rtype,
            entry.hlc.clone(),
            entry.server_hlc.clone(),
            entry.deleted,
            if entry.deleted { BTreeMap::new() } else { fields },
            clocks,
        )
    }

    /// Records with local changes the server has not acknowledged yet, oldest first.
    pub fn pending_sync_records(&self, device_id: &str, now_ms: i64, limit: usize) -> Result<Vec<SyncRecord>, WorkspaceError> {
        self.track_sync_changes(device_id, now_ms)?;
        self.collect_pending_sync_records(limit)
    }

    /// The outbox without re-tracking (after tracking already ran in this sync round).
    pub fn collect_pending_sync_records(&self, limit: usize) -> Result<Vec<SyncRecord>, WorkspaceError> {
        let mut pending: Vec<LedgerEntry> = self.sync_ledger_entries(None)?.into_iter().filter(LedgerEntry::pending).collect();
        pending.sort_by(|a, b| a.hlc.cmp(&b.hlc));
        pending.truncate(limit);
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let sources: HashMap<String, Source> = self
            .sync_sources()?
            .into_iter()
            .map(|source| (source.id().to_string(), source))
            .collect();
        let mut records = Vec::new();
        for entry in pending {
            if entry.deleted {
                records.push(self.record_from_entry(&entry, BTreeMap::new()));
                continue;
            }
            let Some(Source::Present { fields, .. }) = sources.get(&entry.id) else {
                continue;
            };
            if JsonValue::Object(fields.clone()).digest() != entry.digest.clone().unwrap_or_default() {
                // Changed again since tracking; the next round picks it up.
                continue;
            }
            records.push(self.record_from_entry(&entry, fields.clone()));
        }
        Ok(records)
    }

    /// The current version of one record, or None if the ledger does not know it.
    pub fn sync_record(&self, id: &str) -> Result<Option<SyncRecord>, WorkspaceError> {
        let Some(entry) = self.sync_ledger_entries(Some(id))?.into_iter().next() else {
            return Ok(None);
        };
        if entry.deleted {
            return Ok(Some(self.record_from_entry(&entry, BTreeMap::new())));
        }
        let sources = self.sync_sources()?;
        let Some(Source::Present { fields, .. }) = sources.into_iter().find(|source| source.id() == id) else {
            return Ok(None);
        };
        if JsonValue::Object(fields.clone()).digest() != entry.digest.clone().unwrap_or_default() {
            return Ok(None);
        }
        Ok(Some(self.record_from_entry(&entry, fields)))
    }

    /// What this device knows about one record (missing ids are unknown locally).
    pub fn sync_local_state(&self, id: &str, device_id: &str, now_ms: i64) -> Result<Option<crate::sync::records::SyncLocalState>, WorkspaceError> {
        let Some(entry) = self.sync_ledger_entries(Some(id))?.into_iter().next() else {
            return Ok(None);
        };
        let mut record = None;
        if entry.deleted {
            record = Some(self.record_from_entry(&entry, BTreeMap::new()));
        } else if entry.pending() {
            if let Some(found) = self.sync_record(id)? {
                record = Some(found);
            }
        }
        let _ = (device_id, now_ms);
        Ok(Some(crate::sync::records::SyncLocalState {
            hlc: entry.hlc,
            server_hlc: entry.server_hlc,
            deleted: entry.deleted,
            record,
        }))
    }

    /// The server accepted these versions. A record changed again since keeps its newer version pending.
    pub fn mark_sync_accepted(&self, versions: &[(String, Hlc)]) -> Result<(), WorkspaceError> {
        self.ensure_sync_ledger()?;
        self.db.execute("BEGIN IMMEDIATE", [])?;
        let outcome = (|| -> Result<(), WorkspaceError> {
            for (id, hlc) in versions {
                self.db.execute(
                    "UPDATE sync_records SET server_hlc = ?1 WHERE id = ?2 AND hlc = ?1",
                    params![hlc.to_string(), id],
                )?;
            }
            Ok(())
        })();
        match outcome {
            Ok(()) => {
                self.db.execute("COMMIT", [])?;
                Ok(())
            }
            Err(error) => {
                let _ = self.db.execute("ROLLBACK", []);
                Err(error)
            }
        }
    }

    // MARK: Cursor & account binding

    pub fn sync_cursor(&self) -> Result<SyncCursor, WorkspaceError> {
        let since = self.sync_meta("sync_cursor")?.and_then(|value| value.parse::<i64>().ok()).unwrap_or(0);
        Ok(SyncCursor {
            user_id: self.sync_meta("sync_user")?,
            since,
            epoch: self.sync_meta("sync_epoch")?,
        })
    }

    pub fn save_sync_cursor(&self, cursor: &SyncCursor) -> Result<(), WorkspaceError> {
        self.set_sync_meta("sync_user", cursor.user_id.as_deref())?;
        self.set_sync_meta("sync_cursor", Some(&cursor.since.to_string()))?;
        self.set_sync_meta("sync_epoch", cursor.epoch.as_deref())?;
        Ok(())
    }

    /// Forget every server acknowledgement (all records become pending) and the cursor.
    /// For a different account, local tombstones and the parked inbox are dropped too.
    pub fn reset_sync_server_state(&self, user_id: &str, account_changed: bool) -> Result<(), WorkspaceError> {
        self.ensure_sync_ledger()?;
        self.db.execute("BEGIN IMMEDIATE", [])?;
        let outcome = (|| -> Result<(), WorkspaceError> {
            if account_changed {
                self.db.execute("DELETE FROM sync_records WHERE deleted = 1", [])?;
                let _ = self.db.execute("DELETE FROM sync_inbox", []);
            }
            self.db.execute("UPDATE sync_records SET server_hlc = NULL", [])?;
            self.db.execute("DELETE FROM sync_blobs", [])?;
            Ok(())
        })();
        match outcome {
            Ok(()) => {
                self.db.execute("COMMIT", [])?;
                self.set_sync_meta("sync_user", Some(user_id))?;
                self.set_sync_meta("sync_cursor", Some("0"))?;
                self.set_sync_meta("sync_epoch", None)?;
                Ok(())
            }
            Err(error) => {
                let _ = self.db.execute("ROLLBACK", []);
                Err(error)
            }
        }
    }

    // MARK: Blob cache

    pub fn cached_sync_blob(&self, record_id: &str, hlc: &Hlc) -> Result<Option<serde_json::Value>, WorkspaceError> {
        self.ensure_sync_ledger()?;
        let found: Option<String> = self
            .db
            .query_row(
                "SELECT reference FROM sync_blobs WHERE id = ?1 AND hlc = ?2",
                params![record_id, hlc.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.and_then(|text| serde_json::from_str(&text).ok()))
    }

    pub fn cache_sync_blob(&self, record_id: &str, hlc: &Hlc, reference: &str) -> Result<(), WorkspaceError> {
        self.ensure_sync_ledger()?;
        self.db.execute(
            "INSERT OR REPLACE INTO sync_blobs (id, hlc, reference) VALUES (?1, ?2, ?3)",
            params![record_id, hlc.to_string(), reference],
        )?;
        Ok(())
    }

    pub fn forget_sync_blob(&self, record_id: &str) -> Result<(), WorkspaceError> {
        self.ensure_sync_ledger()?;
        self.db.execute("DELETE FROM sync_blobs WHERE id = ?1", params![record_id])?;
        Ok(())
    }

    /// Overwrite a ledger row with an applied record, as the local data now shows it, so
    /// the next tracking run sees no echo.
    pub fn upsert_sync_ledger_applied(
        &self,
        record: &SyncRecord,
        server: &Hlc,
        fields: Option<&BTreeMap<String, JsonValue>>,
        fingerprint: Option<&str>,
        entity: &str,
    ) -> Result<(), WorkspaceError> {
        let mut clocks: BTreeMap<String, FieldDigest> = BTreeMap::new();
        let mut digest: Option<String> = None;
        if let Some(fields) = fields {
            for (key, value) in fields {
                clocks.insert(
                    key.clone(),
                    FieldDigest {
                        d: value.digest(),
                        t: record.field_hlcs.get(key).unwrap_or(&record.hlc).to_string(),
                    },
                );
            }
            digest = Some(JsonValue::Object(fields.clone()).digest());
        }
        self.db.execute(
            "INSERT INTO sync_records (id, type, entity, hlc, server_hlc, deleted, schema_version, digest, fields, fingerprint)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET type = excluded.type,
                entity = CASE WHEN excluded.entity = '' THEN sync_records.entity ELSE excluded.entity END,
                hlc = excluded.hlc, server_hlc = excluded.server_hlc, deleted = excluded.deleted,
                schema_version = excluded.schema_version, digest = excluded.digest,
                fields = excluded.fields, fingerprint = excluded.fingerprint",
            params![
                record.id,
                record.rtype.raw() as i64,
                entity,
                record.hlc.to_string(),
                server.to_string(),
                record.deleted as i64,
                record.schema_version,
                digest,
                Self::encode_ledger_fields(&clocks),
                fingerprint
            ],
        )?;
        Ok(())
    }

}

/// The current time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    match std::time::SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i64,
        Err(_) => 0,
    }
}
