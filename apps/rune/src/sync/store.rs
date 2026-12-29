//! The local side of sync (SYNC-07, `WorkspaceSyncStore`): applies pulled records to the
//! Markdown files and tables (the mirror) and keeps the change ledger in step so an applied
//! record is never sent back as a local change.
//!
//! Safety rules:
//! - A body file is overwritten only if it is unchanged since the ledger last saw it;
//!   otherwise the local edit stays and the next push turns it into a conflict branch.
//! - Deleted drafts go to the native Trash, never straight to deletion.
//! - A record whose parent isn't here yet (a body before its draft) waits in `sync_inbox`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use chrono::{SecondsFormat, Utc};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::assist::{ReviewComment, ReviewMessage, ReviewSuggestion, WritingReview};
use crate::sync::ledger::{Source, file_fingerprint, now_ms};
use crate::sync::records::{
    AssetPayload, BodyPayload, CommentPayload, DraftPayload, FolderPayload, Hlc, JsonValue,
    MessagePayload, ReadMarkerPayload, SnapshotPayload, StashPayload, SyncBlobReference,
    SyncLocalState, SyncRecord, SyncRecordType, SyncStep, ThreadPayload, TrashedPayload,
};
use crate::sync::wire::{SyncError, SyncLimits};
use crate::trash::native_trash_move;
use crate::workspace::Workspace;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ApplyReport {
    pub applied: usize,
    pub conflicts: usize,
    pub parked: usize,
}

/// The local side of sync. Calls are synchronous and may block (database, files); the engine
/// calls them from its worker thread, never on the UI thread.
pub trait SyncLocalStore {
    /// Bring the change ledger up to date with the local data.
    fn track(&mut self) -> Result<(), SyncError>;
    /// Records whose current version the server hasn't acknowledged, oldest first.
    fn pending_records(&mut self, limit: usize) -> Result<Vec<SyncRecord>, SyncError>;
    /// What this device knows about these records (missing ids are unknown locally).
    fn local_states(&mut self, ids: &[String]) -> Result<HashMap<String, SyncLocalState>, SyncError>;
    /// Apply resolved steps. `blobs` holds decrypted asset files by record id.
    fn apply(
        &mut self,
        steps: &[SyncStep],
        blobs: &HashMap<String, Vec<u8>>,
    ) -> Result<ApplyReport, SyncError>;
    fn mark_accepted(&mut self, versions: &[(String, Hlc)]) -> Result<(), SyncError>;
    fn observe_clock(&mut self, remote: &Hlc) -> Result<(), SyncError>;
    /// A fresh local HLC (for merged versions).
    fn next_hlc(&mut self) -> Result<Hlc, SyncError>;
    fn device_id(&self) -> String;
    fn cursor(&mut self) -> Result<crate::sync::ledger::SyncCursor, SyncError>;
    fn save_cursor(&mut self, cursor: &crate::sync::ledger::SyncCursor) -> Result<(), SyncError>;
    /// Forget every server acknowledgement and the cursor. For a different account, local
    /// tombstones are dropped too.
    fn reset_server_state(&mut self, user_id: &str, account_changed: bool) -> Result<(), SyncError>;
    /// The file behind an asset record; None if it can't be read right now.
    fn asset_data(&mut self, _payload: &AssetPayload) -> Result<Option<Vec<u8>>, SyncError> {
        Ok(None)
    }
    fn cached_blob(&mut self, record_id: &str, hlc: &Hlc) -> Result<Option<SyncBlobReference>, SyncError>;
    fn cache_blob(&mut self, reference: &SyncBlobReference, record_id: &str, hlc: &Hlc) -> Result<(), SyncError>;
    fn forget_blob(&mut self, record_id: &str) -> Result<(), SyncError>;
}

// MARK: - Workspace mirror

struct DraftRow {
    id: String,
    path: String,
    family: String,
    parent: Option<String>,
    goal: String,
}

pub struct WorkspaceSyncStore {
    pub workspace: Workspace,
    pub device_id: String,
    /// Name used for conflict branches made from this device's text.
    pub device_name: String,
    /// Fixed test clock; `None` reads the system clock.
    pub fixed_now_ms: Option<i64>,
    /// Test override for the Trash destination; None uses the native Trash.
    pub trash_override: Option<std::path::PathBuf>,
}

impl WorkspaceSyncStore {
    pub fn open(root: &Path, store_base: &Path, device_id: &str, device_name: &str) -> Result<Self, SyncError> {
        let workspace = Workspace::open(root, store_base)?;
        workspace.ensure_sync_ledger()?;
        workspace.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS sync_inbox (id TEXT PRIMARY KEY, type INTEGER NOT NULL, hlc TEXT NOT NULL,
                server_hlc TEXT NOT NULL, record TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS trashed_drafts AS SELECT *, '' AS trashed_at FROM drafts WHERE 0;",
        )?;
        Ok(Self {
            workspace,
            device_id: device_id.to_string(),
            device_name: device_name.to_string(),
            fixed_now_ms: None,
            trash_override: None,
        })
    }

    fn clock_now(&self) -> i64 {
        self.fixed_now_ms.unwrap_or_else(now_ms)
    }

    fn draft_row(&self, id_lower: &str) -> Result<Option<DraftRow>, SyncError> {
        Ok(self
            .workspace
            .db
            .query_row(
                "SELECT id, path, family, parent, goal FROM drafts WHERE lower(id) = ?1",
                params![id_lower],
                |row| {
                    Ok(DraftRow {
                        id: row.get(0)?,
                        path: row.get(1)?,
                        family: row.get(2)?,
                        parent: row.get(3)?,
                        goal: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    fn ledger_fingerprint(&self, id: &str) -> Result<Option<String>, SyncError> {
        Ok(self
            .workspace
            .sync_ledger_entries(Some(id))?
            .into_iter()
            .next()
            .and_then(|entry| entry.fingerprint))
    }

    fn file_unchanged(&self, id: &str, url: &Path) -> Result<bool, SyncError> {
        if fs::symlink_metadata(url).is_err() {
            return Ok(true);
        }
        Ok(self.ledger_fingerprint(id)? == file_fingerprint(url))
    }

    /// A free path in the same folder: "Title.md", "Title 2.md", ...
    fn free_path(&self, wanted: &str, except_id: Option<&str>) -> Result<String, SyncError> {
        let taken = |path: &str| -> Result<bool, SyncError> {
            let row: Option<String> = self
                .workspace
                .db
                .query_row("SELECT id FROM drafts WHERE path = ?1", params![path], |row| row.get(0))
                .optional()?;
            if let Some(id) = row {
                if except_id.map(|except| except.eq_ignore_ascii_case(&id)) != Some(true) {
                    return Ok(true);
                }
            }
            if self.workspace.url(path).is_ok() {
                if fs::symlink_metadata(self.workspace.root.join(path)).is_ok() {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        if !taken(wanted)? {
            return Ok(wanted.to_string());
        }
        let (folder, file) = match wanted.rsplit_once('/') {
            Some((folder, file)) => (folder, file),
            None => ("", wanted),
        };
        let stem = file.strip_suffix(".md").unwrap_or(file);
        for number in 2..10_000 {
            let candidate = if folder.is_empty() {
                format!("{stem} {number}.md")
            } else {
                format!("{folder}/{stem} {number}.md")
            };
            if !taken(&candidate)? {
                return Ok(candidate);
            }
        }
        Ok(wanted.to_string())
    }

    fn trash_file(&self, path: &str) {
        if let Ok(url) = self.workspace.url(path) {
            self.trash_url(&url);
        }
    }

    fn trash_url(&self, url: &Path) {
        if fs::symlink_metadata(url).is_err() {
            return;
        }
        match &self.trash_override {
            Some(directory) => {
                let _ = fs::create_dir_all(directory);
                let name = url.file_name().and_then(|name| name.to_str()).unwrap_or("Untitled.md");
                let _ = fs::rename(url, crate::trash::unique_trash_destination(directory, name));
            }
            None => {
                let _ = native_trash_move(url);
            }
        }
    }

    /// Keep a body's text as a new draft branched from its draft (a conflict branch).
    fn conflict_branch(&self, copy: &SyncRecord) -> Result<bool, SyncError> {
        let Some(text) = copy.fields.get("text").and_then(JsonValue::as_str) else {
            return Ok(false);
        };
        if text.trim().is_empty() {
            return Ok(false);
        }
        let draft_id = copy
            .fields
            .get("draft")
            .and_then(JsonValue::as_str)
            .map(str::to_string)
            .or_else(|| {
                self.workspace
                    .sync_ledger_entries(Some(&copy.id))
                    .ok()
                    .and_then(|entries| entries.into_iter().next())
                    .map(|entry| entry.entity.to_lowercase())
            })
            .unwrap_or_default();
        let original = self.draft_row(&draft_id)?;
        let (original_path, original_family, original_id, original_goal) = match original {
            Some(row) => (row.path, row.family, row.id, row.goal),
            None => {
                let trashed: Option<(String, String, String, String)> = self
                    .workspace
                    .db
                    .query_row(
                        "SELECT id, path, family, goal FROM trashed_drafts WHERE lower(id) = ?1 ORDER BY rowid DESC LIMIT 1",
                        params![draft_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                    )
                    .optional()?;
                match trashed {
                    Some((id, path, family, goal)) => (path, family, id, goal),
                    None => ("Recovered draft.md".to_string(), draft_id.clone(), draft_id.clone(), String::new()),
                }
            }
        };
        let (folder, file) = match original_path.rsplit_once('/') {
            Some((folder, file)) => (folder, file),
            None => ("", original_path.as_str()),
        };
        let title = file.strip_suffix(".md").unwrap_or(file);
        let local = copy.hlc.device == self.device_id;
        let name = if local {
            format!("{title} — from {}", self.device_name)
        } else {
            format!("{title} — recovered")
        };
        let safe = name.replace(['/', ':'], "-");
        let wanted = if folder.is_empty() { format!("{safe}.md") } else { format!("{folder}/{safe}.md") };
        let path = self.free_path(&wanted, None)?;
        let id = crate::workspace::new_id();
        let url = self.workspace.url(&path)?;
        if let Some(parent) = url.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&url, text.as_bytes())?;
        let family = if original_family.is_empty() { id.clone() } else { original_family };
        let inserted = self.workspace.db.execute(
            "INSERT INTO drafts (id, path, family, parent, goal) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, path, family, original_id, original_goal],
        );
        if inserted.is_err() {
            let _ = fs::remove_file(&url);
        }
        inserted?;
        Ok(true)
    }

    fn write_record(&self, record: &SyncRecord, blob: Option<&[u8]>) -> Result<Outcome, SyncError> {
        match record.rtype {
            SyncRecordType::Folder => self.write_folder(record),
            SyncRecordType::Draft => self.write_draft(record),
            SyncRecordType::Body => self.write_body(record),
            SyncRecordType::Snapshot => self.write_snapshot(record),
            SyncRecordType::Asset => self.write_asset(record, blob),
            SyncRecordType::Trashed => self.write_trashed(record),
            SyncRecordType::Stash => self.write_stash(record),
            SyncRecordType::Comment => self.write_comment(record),
            SyncRecordType::Thread => self.write_thread(record),
            SyncRecordType::Message => self.write_message(record),
            SyncRecordType::ReadMarker => self.write_read_marker(record),
            SyncRecordType::Settings => Ok(Outcome::Skipped),
        }
    }

    fn write_folder(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        let payload: FolderPayload = record.payload().map_err(|_| SyncError::Protocol("invalid folder payload"))?;
        let url = self.workspace.url(&payload.path)?;
        if record.deleted {
            if let Ok(entries) = fs::read_dir(&url) {
                let mut names = entries.flatten().filter(|entry| entry.file_name() != ".DS_Store");
                if names.next().is_none() {
                    let _ = fs::remove_dir(&url);
                }
            }
            return Ok(Outcome::Written);
        }
        fs::create_dir_all(&url)?;
        Ok(Outcome::Written)
    }

    fn write_draft(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        let row = self.draft_row(&record.id.to_lowercase())?;
        if record.deleted {
            if let Some(row) = row {
                self.workspace
                    .db
                    .execute("UPDATE drafts SET parent = ?1 WHERE parent = ?2", params![row.parent, row.id])?;
                self.workspace.db.execute("DELETE FROM drafts WHERE id = ?1", params![row.id])?;
                self.trash_file(&row.path);
            }
            return Ok(Outcome::Written);
        }
        let payload: DraftPayload = record.payload().map_err(|_| SyncError::Protocol("invalid draft payload"))?;
        if !payload.path.to_lowercase().ends_with(".md") || self.workspace.url(&payload.path).is_err() {
            return Ok(Outcome::Skipped);
        }
        let family = payload.family.to_uppercase();
        let parent = payload.parent.as_deref().map(str::to_uppercase);
        if let Some(row) = &row {
            let mut path = row.path.clone();
            if payload.path != row.path {
                let free = self.free_path(&payload.path, Some(&row.id))?;
                if free != row.path {
                    let from = self.workspace.url(&row.path)?;
                    let to = self.workspace.url(&free)?;
                    if fs::symlink_metadata(&from).is_ok() {
                        if let Some(parent) = to.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::rename(&from, &to)?;
                    }
                    path = free;
                }
            }
            self.workspace.db.execute(
                "UPDATE drafts SET path = ?1, family = ?2, parent = ?3, goal = ?4 WHERE id = ?5",
                params![path, family, parent, payload.goal, row.id],
            )?;
        } else {
            let id = record.id.to_uppercase();
            let path = self.free_path(&payload.path, None)?;
            self.workspace.db.execute(
                "INSERT INTO drafts (id, path, family, parent, goal) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, path, family, parent, payload.goal],
            )?;
        }
        if let Some(created) = payload.created {
            let id = match &row {
                Some(row) => row.id.clone(),
                None => record.id.to_uppercase(),
            };
            let seconds = created / 1000.0;
            self.workspace.db.execute(
                "INSERT INTO draft_dates (id, created, edited) VALUES (?1, ?2, ?2)
                 ON CONFLICT(id) DO UPDATE SET created = excluded.created",
                params![id, seconds],
            )?;
        }
        Ok(Outcome::Written)
    }

    fn write_body(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        if record.deleted {
            return Ok(Outcome::Written);
        }
        let payload: BodyPayload = record.payload().map_err(|_| SyncError::Protocol("invalid body payload"))?;
        let Some(row) = self.draft_row(&payload.draft)? else {
            return Ok(Outcome::Parked);
        };
        let url = self.workspace.url(&row.path)?;
        if !self.file_unchanged(&record.id, &url)? {
            return Ok(Outcome::Skipped);
        }
        if fs::read_to_string(&url).ok().as_deref() != Some(payload.text.as_str()) {
            if let Some(parent) = url.parent() {
                fs::create_dir_all(parent)?;
            }
            crate::workspace::write_atomic(&url, payload.text.as_bytes())?;
            if let Some(edited) = payload.edited {
                set_file_mtime(&url, edited / 1000.0);
            }
        }
        Ok(Outcome::Written)
    }

    fn write_snapshot(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        let raw_id = record.id.to_uppercase();
        if record.deleted {
            let existing: Option<String> = self
                .workspace
                .db
                .query_row("SELECT path FROM snapshots WHERE lower(id) = ?1", params![record.id], |row| row.get(0))
                .optional()?;
            if let Some(path) = existing {
                if path.starts_with(".matilde/snapshots/") && !path.contains("..") {
                    let _ = fs::remove_file(self.workspace.root.join(path));
                }
            }
            self.workspace.db.execute("DELETE FROM snapshots WHERE lower(id) = ?1", params![record.id])?;
            return Ok(Outcome::Written);
        }
        let payload: SnapshotPayload = record.payload().map_err(|_| SyncError::Protocol("invalid snapshot payload"))?;
        let existing: Option<String> = self
            .workspace
            .db
            .query_row("SELECT path FROM snapshots WHERE lower(id) = ?1", params![record.id], |row| row.get(0))
            .optional()?;
        let path = existing
            .filter(|path| path.starts_with(".matilde/snapshots/") && !path.contains(".."))
            .unwrap_or_else(|| format!(".matilde/snapshots/{raw_id}.md"));
        let url = self.workspace.root.join(&path);
        if let Some(parent) = url.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&url, payload.text.as_bytes())?;
        let created = chrono::DateTime::<Utc>::from_timestamp_millis((payload.created.unwrap_or(0.0)) as i64)
            .unwrap_or_else(Utc::now)
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        self.workspace.db.execute("DELETE FROM snapshots WHERE lower(id) = ?1", params![record.id])?;
        self.workspace.db.execute(
            "INSERT INTO snapshots (id, source, child, path, created) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![raw_id, payload.source.to_uppercase(), payload.child.to_uppercase(), path, created],
        )?;
        Ok(Outcome::Written)
    }

    fn write_asset(&self, record: &SyncRecord, blob: Option<&[u8]>) -> Result<Outcome, SyncError> {
        if record.deleted {
            if let Some(entry) = self.workspace.sync_ledger_entries(Some(&record.id))?.into_iter().next() {
                self.trash_file(&entry.entity);
            }
            return Ok(Outcome::Written);
        }
        let payload: AssetPayload = record.payload().map_err(|_| SyncError::Protocol("invalid asset payload"))?;
        let url = self.workspace.url(&payload.path)?;
        let in_assets = url
            .parent()
            .and_then(|parent| parent.file_name())
            .map(|name| name == ".assets")
            .unwrap_or(false);
        if !in_assets {
            return Ok(Outcome::Skipped);
        }
        let Some(blob) = blob else {
            return Ok(if fs::symlink_metadata(&url).is_ok() { Outcome::Written } else { Outcome::Skipped });
        };
        if let Some(parent) = url.parent() {
            fs::create_dir_all(parent)?;
        }
        if fs::read(&url).ok().as_deref() != Some(blob) {
            crate::workspace::write_atomic(&url, blob)?;
        }
        Ok(Outcome::Written)
    }

    /// The stash file of a family, keeping an existing file's spelling of the family id.
    fn stash_file(&self, family: &str) -> Result<std::path::PathBuf, SyncError> {
        let directory = self.workspace.stash_directory()?;
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.strip_suffix(".md").is_some_and(|stem| stem.eq_ignore_ascii_case(family)) {
                return Ok(self.workspace.stash_url(name.trim_end_matches(".md"))?);
            }
        }
        Ok(self.workspace.stash_url(&family.to_uppercase())?)
    }

    fn write_stash(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        if record.deleted {
            let Some(entry) = self.workspace.sync_ledger_entries(Some(&record.id))?.into_iter().next() else {
                return Ok(Outcome::Skipped);
            };
            let url = self.stash_file(&entry.entity)?;
            if !self.file_unchanged(&record.id, &url)? {
                return Ok(Outcome::Skipped);
            }
            self.trash_url(&url);
            return Ok(Outcome::Written);
        }
        let payload: StashPayload = record.payload().map_err(|_| SyncError::Protocol("invalid stash payload"))?;
        let url = self.stash_file(&payload.family)?;
        if !self.file_unchanged(&record.id, &url)? {
            return Ok(Outcome::Skipped);
        }
        if fs::read_to_string(&url).ok().as_deref() != Some(payload.text.as_str()) {
            if let Some(parent) = url.parent() {
                fs::create_dir_all(parent)?;
            }
            crate::workspace::write_atomic(&url, payload.text.as_bytes())?;
        }
        Ok(Outcome::Written)
    }

    fn write_comment(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        self.workspace.ensure_user_comments()?;
        let delete = "DELETE FROM user_comments WHERE lower(id) = ?1";
        if record.deleted {
            self.workspace.db.execute(delete, params![record.id])?;
            return Ok(Outcome::Written);
        }
        let payload: CommentPayload = record.payload().map_err(|_| SyncError::Protocol("invalid comment payload"))?;
        self.workspace.db.execute(delete, params![record.id])?;
        self.workspace.db.execute(
            "INSERT INTO user_comments (id, draft_id, body, location, length, quote, prefix, suffix, created, modified, archived, author)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                record.id.to_uppercase(),
                payload.draft.to_uppercase(),
                payload.body,
                payload.location,
                payload.length,
                payload.quote,
                payload.prefix,
                payload.suffix,
                payload.created / 1000.0,
                payload.modified / 1000.0,
                i64::from(payload.archived),
                payload.author,
            ],
        )?;
        Ok(Outcome::Written)
    }

    /// The review holding a thread, and the thread's place in it.
    fn locate_thread(&self, thread: Uuid) -> Result<Option<(WritingReview, usize)>, SyncError> {
        for review in self.workspace.stored_reviews(None)? {
            if let Some(index) = review.comments.iter().position(|comment| comment.id == thread) {
                return Ok(Some((review, index)));
            }
        }
        Ok(None)
    }

    fn write_thread(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        let Ok(thread_id) = Uuid::parse_str(&record.id) else { return Ok(Outcome::Skipped) };
        let found = self.locate_thread(thread_id)?;
        if record.deleted {
            if let Some((mut review, index)) = found {
                review.comments.remove(index);
                if review.comments.is_empty() {
                    self.workspace.db.execute(
                        "DELETE FROM writing_reviews WHERE lower(id) = ?1",
                        params![review.id.to_string()],
                    )?;
                } else {
                    self.workspace.save_stored_review(&review)?;
                }
            }
            return Ok(Outcome::Written);
        }
        let payload: ThreadPayload = record.payload().map_err(|_| SyncError::Protocol("invalid thread payload"))?;
        let Ok(review_id) = Uuid::parse_str(&payload.review) else { return Ok(Outcome::Skipped) };
        let draft_id = payload.draft.to_uppercase();
        let mut review = self
            .workspace
            .stored_reviews(None)?
            .into_iter()
            .find(|review| review.id == review_id)
            .unwrap_or_else(|| WritingReview {
                id: review_id,
                draft_id,
                created: payload.review_created / 1000.0,
                model: payload.model.clone(),
                revision: payload.revision.clone(),
                stale: payload.stale,
                comments: Vec::new(),
                source: None,
            });
        // A thread that moved to another review leaves the old one.
        if let Some((mut other, index)) = found
            && other.id != review_id
        {
            other.comments.remove(index);
            self.workspace.save_stored_review(&other)?;
        }
        if review.revision != payload.revision {
            // The passages now belong to a text this device's copy no longer matches.
            review.source = None;
        }
        review.revision = payload.revision;
        review.stale = payload.stale;
        let suggestion = ReviewSuggestion {
            quote: payload.quote,
            prefix: payload.prefix,
            suffix: payload.suffix,
            explanation: payload.explanation,
            replacement: payload.replacement,
        };
        let index = match review.comments.iter().position(|comment| comment.id == thread_id) {
            Some(index) => index,
            None => {
                let mut comment = ReviewComment::new(suggestion.clone(), 0, 0);
                comment.id = thread_id;
                review.comments.push(comment);
                review.comments.len() - 1
            }
        };
        let comment = &mut review.comments[index];
        comment.suggestion = suggestion;
        comment.location = payload.location.max(0) as usize;
        comment.length = payload.length.max(0) as usize;
        comment.status = payload.status;
        comment.user_initiated = payload.user_initiated;
        comment.rewrite_quote = payload.rewrite_quote;
        comment.rewrite_message_id = payload.rewrite_message.as_deref().and_then(|id| Uuid::parse_str(id).ok());
        comment.initial_replacement = payload.initial_replacement;
        self.workspace.save_stored_review(&review)?;
        Ok(Outcome::Written)
    }

    fn write_message(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        let Ok(message_id) = Uuid::parse_str(&record.id) else { return Ok(Outcome::Skipped) };
        if record.deleted {
            for mut review in self.workspace.stored_reviews(None)? {
                let mut removed = false;
                for messages in review.comments.iter_mut().filter_map(|comment| comment.messages.as_mut()) {
                    let before = messages.len();
                    messages.retain(|message| message.id != message_id);
                    removed |= messages.len() != before;
                }
                if removed {
                    self.workspace.save_stored_review(&review)?;
                    break;
                }
            }
            return Ok(Outcome::Written);
        }
        let payload: MessagePayload = record.payload().map_err(|_| SyncError::Protocol("invalid message payload"))?;
        let Ok(thread_id) = Uuid::parse_str(&payload.thread) else { return Ok(Outcome::Skipped) };
        let Some((mut review, index)) = self.locate_thread(thread_id)? else {
            return Ok(Outcome::Parked);
        };
        let messages = review.comments[index].messages.get_or_insert_with(Vec::new);
        let mut message = ReviewMessage::new(&payload.role, &payload.text);
        message.id = message_id;
        message.delivery = payload.delivery;
        message.replacement = payload.replacement;
        if let Some(existing) = messages.iter().position(|message| message.id == message_id) {
            message.prompt = messages.remove(existing).prompt;
        }
        messages.insert((payload.index.max(0) as usize).min(messages.len()), message);
        self.workspace.save_stored_review(&review)?;
        Ok(Outcome::Written)
    }

    fn write_read_marker(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        if record.deleted {
            return Ok(Outcome::Written);
        }
        let payload: ReadMarkerPayload = record.payload().map_err(|_| SyncError::Protocol("invalid read marker payload"))?;
        let Ok(thread_id) = Uuid::parse_str(&payload.thread) else { return Ok(Outcome::Skipped) };
        let Some((mut review, index)) = self.locate_thread(thread_id)? else {
            return Ok(Outcome::Parked);
        };
        review.comments[index].unread = payload.unread.then_some(true);
        self.workspace.save_stored_review(&review)?;
        Ok(Outcome::Written)
    }

    fn write_trashed(&self, record: &SyncRecord) -> Result<Outcome, SyncError> {
        self.workspace.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS trashed_drafts AS SELECT *, '' AS trashed_at FROM drafts WHERE 0;",
        )?;
        if record.deleted {
            if let Some(entry) = self.workspace.sync_ledger_entries(Some(&record.id))?.into_iter().next() {
                self.workspace
                    .db
                    .execute("DELETE FROM trashed_drafts WHERE lower(id) = ?1", params![entry.entity.to_lowercase()])?;
            }
            return Ok(Outcome::Written);
        }
        let payload: TrashedPayload = record.payload().map_err(|_| SyncError::Protocol("invalid trashed payload"))?;
        let trashed_at = payload
            .trashed_at
            .and_then(|ms| chrono::DateTime::<Utc>::from_timestamp_millis(ms as i64))
            .map(|date| date.to_rfc3339_opts(SecondsFormat::Secs, true))
            .unwrap_or_default();
        self.workspace
            .db
            .execute("DELETE FROM trashed_drafts WHERE lower(id) = ?1", params![payload.draft.to_lowercase()])?;
        self.workspace.db.execute(
            "INSERT INTO trashed_drafts (id, path, family, parent, goal, cursor, scroll, trashed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, ?6)",
            params![
                payload.draft.to_uppercase(),
                payload.path,
                payload.family.to_uppercase(),
                payload.parent.as_deref().map(str::to_uppercase),
                payload.goal,
                trashed_at
            ],
        )?;
        Ok(Outcome::Written)
    }

    fn park(&self, record: &SyncRecord, server: &Hlc) -> Result<(), SyncError> {
        let Some(plaintext) = record.plaintext() else { return Ok(()) };
        let text = String::from_utf8_lossy(&plaintext).to_string();
        self.workspace.db.execute(
            "DELETE FROM sync_inbox WHERE id = ?1 AND hlc < ?2",
            params![record.id, record.hlc.to_string()],
        )?;
        self.workspace.db.execute(
            "INSERT OR IGNORE INTO sync_inbox (id, type, hlc, server_hlc, record) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![record.id, record.rtype.raw() as i64, record.hlc.to_string(), server.to_string(), text],
        )?;
        Ok(())
    }

    fn retry_inbox(&mut self) -> Result<Vec<(SyncRecord, Hlc)>, SyncError> {
        let mut applied = Vec::new();
        let mut progress = true;
        while progress {
            progress = false;
            let rows: Vec<(String, i64, String, String, String)> = {
                let mut statement = self
                    .workspace
                    .db
                    .prepare("SELECT id, type, hlc, server_hlc, record FROM sync_inbox ORDER BY type, hlc")?;
                let mapped = statement
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                mapped
            };
            for (id, raw_type, raw_hlc, raw_server, parked) in rows {
                let (Some(rtype), Some(hlc), Some(server)) = (
                    SyncRecordType::from_raw(raw_type),
                    Hlc::parse(&raw_hlc),
                    Hlc::parse(&raw_server),
                ) else {
                    continue;
                };
                if let Some(entry) = self.workspace.sync_ledger_entries(Some(&id))?.into_iter().next() {
                    if entry.hlc >= hlc {
                        self.workspace.db.execute("DELETE FROM sync_inbox WHERE id = ?1", params![id])?;
                        continue;
                    }
                }
                let Ok(record) = SyncRecord::decode(&id, rtype, hlc, false, Some(parked.as_bytes())) else {
                    continue;
                };
                let outcome = self.write_record(&record, None)?;
                if outcome == Outcome::Parked {
                    continue;
                }
                self.workspace.db.execute("DELETE FROM sync_inbox WHERE id = ?1", params![id])?;
                if outcome == Outcome::Written {
                    applied.push((record, server));
                    progress = true;
                }
            }
        }
        Ok(applied)
    }

    /// Update the ledger for applied records with the fields the local data now yields, so
    /// the next tracking run sees no echo.
    fn record_applied(&self, applied: &[(SyncRecord, Hlc)]) -> Result<(), SyncError> {
        if applied.is_empty() {
            return Ok(());
        }
        let sources: HashMap<String, Source> = self
            .workspace
            .sync_sources()?
            .into_iter()
            .map(|source| (source.id().to_string(), source))
            .collect();
        for (record, server) in applied {
            if record.deleted {
                self.workspace.upsert_sync_ledger_applied(record, server, None, None, "")?;
                continue;
            }
            match sources.get(&record.id) {
                Some(Source::Present { id: _, rtype: _, entity, fingerprint, fields }) => {
                    self.workspace.upsert_sync_ledger_applied(
                        record,
                        server,
                        Some(fields),
                        fingerprint.as_deref(),
                        entity,
                    )?;
                }
                _ => {
                    // Written but not visible (e.g. a file the scan skips): park so tracking
                    // never tombstones it.
                    if record.rtype != SyncRecordType::Settings {
                        self.park(record, server)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
enum Outcome {
    Written,
    Parked,
    Skipped,
}

fn set_file_mtime(url: &Path, seconds: f64) {
    if seconds <= 0.0 {
        return;
    }
    if let Some(time) = std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs_f64(seconds)) {
        if let Ok(file) = fs::OpenOptions::new().write(true).open(url) {
            let _ = file.set_modified(time);
        }
    }
}

impl SyncLocalStore for WorkspaceSyncStore {
    fn track(&mut self) -> Result<(), SyncError> {
        self.workspace.track_sync_changes(&self.device_id, self.clock_now())?;
        Ok(())
    }

    fn pending_records(&mut self, limit: usize) -> Result<Vec<SyncRecord>, SyncError> {
        Ok(self.workspace.pending_sync_records(&self.device_id, self.clock_now(), limit)?)
    }

    fn local_states(&mut self, ids: &[String]) -> Result<HashMap<String, SyncLocalState>, SyncError> {
        let mut states = HashMap::new();
        for id in ids {
            if let Some(state) = self.workspace.sync_local_state(id, &self.device_id, self.clock_now())? {
                states.insert(id.clone(), state);
            }
        }
        Ok(states)
    }

    fn apply(&mut self, steps: &[SyncStep], blobs: &HashMap<String, Vec<u8>>) -> Result<ApplyReport, SyncError> {
        let mut report = ApplyReport::default();
        // 1. Conflict branches, while the drafts they come from still exist.
        for step in steps {
            if let SyncStep::ConflictCopy(copy) = step {
                if self.conflict_branch(copy)? {
                    report.conflicts += 1;
                }
            }
        }
        // 2. Writes, parents first; then tombstones, children first.
        let mut writes: Vec<(SyncRecord, Hlc)> = Vec::new();
        let mut acknowledgements: Vec<(String, Hlc)> = Vec::new();
        for step in steps {
            match step {
                SyncStep::Write { record, server } => writes.push((record.clone(), server.clone())),
                SyncStep::Acknowledge { id, server } => acknowledgements.push((id.clone(), server.clone())),
                SyncStep::ConflictCopy(_) => {}
            }
        }
        let rank = |rtype: SyncRecordType| -> usize {
            match rtype {
                SyncRecordType::Folder => 0,
                SyncRecordType::Draft => 1,
                SyncRecordType::Body => 2,
                SyncRecordType::Snapshot => 3,
                SyncRecordType::Stash => 4,
                SyncRecordType::Asset => 5,
                SyncRecordType::Comment => 6,
                SyncRecordType::Thread => 7,
                SyncRecordType::Message => 8,
                SyncRecordType::ReadMarker => 9,
                SyncRecordType::Trashed => 10,
                SyncRecordType::Settings => 11,
            }
        };
        let mut live: Vec<(SyncRecord, Hlc)> = writes.iter().filter(|(record, _)| !record.deleted).cloned().collect();
        let mut gone: Vec<(SyncRecord, Hlc)> = writes.iter().filter(|(record, _)| record.deleted).cloned().collect();
        live.sort_by_key(|(record, _)| rank(record.rtype));
        gone.sort_by_key(|(record, _)| std::cmp::Reverse(rank(record.rtype)));

        let mut written: Vec<(SyncRecord, Hlc)> = Vec::new();
        for (record, server) in live.into_iter().chain(gone.into_iter()) {
            match self.write_record(&record, blobs.get(&record.id).map(Vec::as_slice))? {
                Outcome::Written => written.push((record, server)),
                Outcome::Parked => {
                    self.park(&record, &server)?;
                    report.parked += 1;
                }
                Outcome::Skipped => {}
            }
        }
        report.applied += written.len();

        // 3. Records waiting for a parent that may have just arrived.
        let retried = self.retry_inbox()?;
        report.applied += retried.len();
        written.extend(retried);

        // 4. Remember the applied versions in the ledger.
        self.record_applied(&written)?;
        for (id, server) in acknowledgements {
            self.workspace
                .db
                .execute("UPDATE sync_records SET server_hlc = ?1 WHERE id = ?2", params![server.to_string(), id])?;
        }
        Ok(report)
    }

    fn mark_accepted(&mut self, versions: &[(String, Hlc)]) -> Result<(), SyncError> {
        self.workspace.mark_sync_accepted(versions)?;
        Ok(())
    }

    fn observe_clock(&mut self, remote: &Hlc) -> Result<(), SyncError> {
        self.workspace.observe_sync_clock(&self.device_id, remote)?;
        Ok(())
    }

    fn next_hlc(&mut self) -> Result<Hlc, SyncError> {
        Ok(self.workspace.sync_next_hlc(&self.device_id, self.clock_now())?)
    }

    fn device_id(&self) -> String {
        self.device_id.clone()
    }

    fn cursor(&mut self) -> Result<crate::sync::ledger::SyncCursor, SyncError> {
        Ok(self.workspace.sync_cursor()?)
    }

    fn save_cursor(&mut self, cursor: &crate::sync::ledger::SyncCursor) -> Result<(), SyncError> {
        self.workspace.save_sync_cursor(cursor)?;
        Ok(())
    }

    fn reset_server_state(&mut self, user_id: &str, account_changed: bool) -> Result<(), SyncError> {
        self.workspace.reset_sync_server_state(user_id, account_changed)?;
        Ok(())
    }

    fn asset_data(&mut self, payload: &AssetPayload) -> Result<Option<Vec<u8>>, SyncError> {
        let Ok(url) = self.workspace.url(&payload.path) else { return Ok(None) };
        let Ok(meta) = fs::metadata(&url) else { return Ok(None) };
        if meta.len() as usize > SyncLimits::BLOB_MAX_BYTES {
            return Ok(None);
        }
        Ok(fs::read(&url).ok())
    }

    fn cached_blob(&mut self, record_id: &str, hlc: &Hlc) -> Result<Option<SyncBlobReference>, SyncError> {
        Ok(self
            .workspace
            .cached_sync_blob(record_id, hlc)?
            .and_then(|value| serde_json::from_value::<StoredBlobReference>(value).ok())
            .and_then(|stored| stored.into_reference()))
    }

    fn cache_blob(&mut self, reference: &SyncBlobReference, record_id: &str, hlc: &Hlc) -> Result<(), SyncError> {
        let stored = StoredBlobReference {
            blob: reference.blob.clone(),
            key: crate::sync::crypto::b64_encode(&reference.key),
            size: reference.size,
        };
        let text = serde_json::to_string(&stored).map_err(|_| SyncError::Protocol("blob cache"))?;
        self.workspace.cache_sync_blob(record_id, hlc, &text)?;
        Ok(())
    }

    fn forget_blob(&mut self, record_id: &str) -> Result<(), SyncError> {
        self.workspace.forget_sync_blob(record_id)?;
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredBlobReference {
    blob: String,
    key: String,
    size: u64,
}

impl StoredBlobReference {
    fn into_reference(self) -> Option<SyncBlobReference> {
        let bytes = crate::sync::crypto::b64_decode(&self.key)?;
        if bytes.len() != 32 {
            return None;
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        Some(SyncBlobReference { blob: self.blob, key, size: self.size })
    }
}

// MARK: - In-memory store for engine tests

#[cfg(test)]
#[derive(Clone, Debug)]
pub struct MemoryEntry {
    pub record: SyncRecord,
    pub server_hlc: Option<Hlc>,
}

/// A tiny in-memory local store for engine tests (mirrors MemorySyncStore in MatildeKitTesting).
#[cfg(test)]
pub struct MemorySyncStore {
    pub entries: HashMap<String, MemoryEntry>,
    pub cursor: crate::sync::ledger::SyncCursor,
    pub device_id: String,
    pub conflicts: Vec<SyncRecord>,
    pub clock: crate::sync::records::HybridClock,
    pub order: usize,
}

#[cfg(test)]
impl MemorySyncStore {
    pub fn new(device_id: &str) -> Self {
        Self {
            entries: HashMap::new(),
            cursor: Default::default(),
            device_id: device_id.to_string(),
            conflicts: Vec::new(),
            clock: crate::sync::records::HybridClock::new(device_id),
            order: 0,
        }
    }

    /// Track local edits: every record whose fields differ from what is stored is a new version.
    pub fn edit(&mut self, record: SyncRecord) {
        let pending = match self.entries.get(&record.id) {
            Some(entry) => entry.record.hlc != record.hlc,
            None => true,
        };
        if pending {
            self.entries.insert(
                record.id.clone(),
                MemoryEntry { server_hlc: self.entries.get(&record.id).and_then(|e| e.server_hlc.clone()), record },
            );
        }
    }
}

#[cfg(test)]
impl SyncLocalStore for MemorySyncStore {
    fn track(&mut self) -> Result<(), SyncError> {
        Ok(())
    }

    fn pending_records(&mut self, limit: usize) -> Result<Vec<SyncRecord>, SyncError> {
        let mut pending: Vec<&MemoryEntry> = self
            .entries
            .values()
            .filter(|entry| entry.server_hlc.as_ref() != Some(&entry.record.hlc))
            .collect();
        pending.sort_by(|a, b| a.record.hlc.cmp(&b.record.hlc));
        Ok(pending.into_iter().take(limit).map(|entry| entry.record.clone()).collect())
    }

    fn local_states(&mut self, ids: &[String]) -> Result<HashMap<String, SyncLocalState>, SyncError> {
        let mut states = HashMap::new();
        for id in ids {
            if let Some(entry) = self.entries.get(id) {
                states.insert(
                    id.clone(),
                    SyncLocalState {
                        hlc: entry.record.hlc.clone(),
                        server_hlc: entry.server_hlc.clone(),
                        deleted: entry.record.deleted,
                        record: if entry.record.deleted { Some(entry.record.clone()) } else { Some(entry.record.clone()) },
                    },
                );
            }
        }
        Ok(states)
    }

    fn apply(&mut self, steps: &[SyncStep], _blobs: &HashMap<String, Vec<u8>>) -> Result<ApplyReport, SyncError> {
        let mut report = ApplyReport::default();
        for step in steps {
            match step {
                SyncStep::ConflictCopy(record) => {
                    self.conflicts.push(record.clone());
                    report.conflicts += 1;
                }
                SyncStep::Write { record, server } => {
                    self.entries.insert(
                        record.id.clone(),
                        MemoryEntry { record: record.clone(), server_hlc: Some(server.clone()) },
                    );
                    report.applied += 1;
                }
                SyncStep::Acknowledge { id, server } => {
                    if let Some(entry) = self.entries.get_mut(id) {
                        entry.server_hlc = Some(server.clone());
                    }
                }
            }
        }
        Ok(report)
    }

    fn mark_accepted(&mut self, versions: &[(String, Hlc)]) -> Result<(), SyncError> {
        for (id, hlc) in versions {
            if let Some(entry) = self.entries.get_mut(id) {
                if &entry.record.hlc == hlc {
                    entry.server_hlc = Some(hlc.clone());
                }
            }
        }
        Ok(())
    }

    fn observe_clock(&mut self, remote: &Hlc) -> Result<(), SyncError> {
        self.clock.observe(remote);
        Ok(())
    }

    fn next_hlc(&mut self) -> Result<Hlc, SyncError> {
        self.order += 1;
        Ok(self.clock.next(now_ms() + self.order as i64))
    }

    fn device_id(&self) -> String {
        self.device_id.clone()
    }

    fn cursor(&mut self) -> Result<crate::sync::ledger::SyncCursor, SyncError> {
        Ok(self.cursor.clone())
    }

    fn save_cursor(&mut self, cursor: &crate::sync::ledger::SyncCursor) -> Result<(), SyncError> {
        self.cursor = cursor.clone();
        Ok(())
    }

    fn reset_server_state(&mut self, user_id: &str, account_changed: bool) -> Result<(), SyncError> {
        if account_changed {
            self.entries.retain(|_, entry| !entry.record.deleted);
        }
        for entry in self.entries.values_mut() {
            entry.server_hlc = None;
        }
        self.cursor = crate::sync::ledger::SyncCursor {
            user_id: Some(user_id.to_string()),
            since: 0,
            epoch: None,
        };
        Ok(())
    }

    fn asset_data(&mut self, _payload: &AssetPayload) -> Result<Option<Vec<u8>>, SyncError> {
        Ok(None)
    }

    fn cached_blob(&mut self, _record_id: &str, _hlc: &Hlc) -> Result<Option<SyncBlobReference>, SyncError> {
        Ok(None)
    }

    fn cache_blob(&mut self, _reference: &SyncBlobReference, _record_id: &str, _hlc: &Hlc) -> Result<(), SyncError> {
        Ok(())
    }

    fn forget_blob(&mut self, _record_id: &str) -> Result<(), SyncError> {
        Ok(())
    }
}
