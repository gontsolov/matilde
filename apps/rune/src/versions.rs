//! Versions of a sentence: alternate wordings kept beside the one shown on the page.
//!
//! A versioned passage is one sentence (or a selection the writer chose) with two or more
//! wordings. The Markdown file always holds exactly the wording currently shown, so it
//! stays an ordinary readable note. The other wordings live in the workspace database
//! (`sentence_versions`, local only, never synced), anchored with `CommentAnchor`: edits
//! before the passage move it, edits inside update the wording being shown, and deleting
//! the whole passage sends the other wordings to the note's Stash so nothing is lost.
//! Anchor offsets are stored as UTF-8 bytes (this module is their only reader anyway) and
//! never leave character boundaries.
//!
//! "Try another version" (⌥⌘V, the selection pill, the ⌘K palette, or the + on the floating
//! control) tucks the current wording behind and adds the same wording as a new version,
//! selected in the document so typing replaces it; the first edit turns it into the new
//! wording. If nothing is typed and the selection goes away, the unwritten duplicate
//! quietly disappears. ‹ and › (or ⌥⌘← / ⌥⌘→) swap the wordings in place as one undoable
//! edit. "Keep this one" drops the others into the Stash.

use std::ops::Range;

use rune::{Align, Color, Cursor, Cx, El, Side, TextDecoration, TextEdit, TextHighlight, Tx, el, icon, row, text};
use uuid::Uuid;

use crate::comments::{AnchoredPassage, CommentAnchor, TextEditDelta, clamp_range, relocate, track};
use crate::icons;
use crate::model::State;
use crate::theme::{BUTTON_MOTION, Paper, ui_font};
use crate::ui;
use crate::workspace::{Result, Workspace, now_seconds};

const MAX_VERSIONS: usize = 24;

/// One passage and its wordings; `versions[index]` is the wording shown in the document and
/// `anchor.quote` always equals it.
#[derive(Clone, Debug, PartialEq)]
pub struct SentenceVersion {
    pub id: Uuid,
    pub draft_id: String,
    pub anchor: CommentAnchor,
    pub versions: Vec<String>,
    pub index: usize,
    pub created: f64,
    pub modified: f64,
}

impl AnchoredPassage for SentenceVersion {
    fn anchor(&self) -> CommentAnchor {
        self.anchor.clone()
    }
    fn set_anchor(&mut self, anchor: CommentAnchor) {
        self.anchor = anchor;
    }
}

/// Versions of the active note, kept in memory while it is open.
#[derive(Default)]
pub struct VersionsState {
    /// The draft whose versions are loaded.
    pub draft: Option<String>,
    pub items: Vec<SentenceVersion>,
    /// A new version appended and selected but not typed into yet: (record, new index,
    /// previous index). Never saved while its wording still duplicates the previous one.
    pub fresh: Option<(Uuid, usize, usize)>,
    /// A record whose wording is being swapped by `flip`; its tracking is skipped on purpose.
    pub silent: Option<Uuid>,
    /// The last pointer position in window points, for showing the control on hover.
    pub pointer: Option<[f32; 2]>,
    /// The record whose floating control the pointer is over.
    pub control_hover: Option<Uuid>,
}

/// The session/database view of a note for versions.
pub fn draft_key(note: &crate::model::Note) -> String {
    if note.draft_id.is_empty() { format!("note-{}", note.id) } else { note.draft_id.clone() }
}

// ---------------------------------------------------------------------------
// Persistence: one local table in the workspace database
// ---------------------------------------------------------------------------

impl Workspace {
    pub fn ensure_sentence_versions(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS sentence_versions (
                id TEXT PRIMARY KEY,
                draft_id TEXT NOT NULL,
                location INTEGER NOT NULL,
                length INTEGER NOT NULL,
                quote TEXT NOT NULL,
                prefix TEXT NOT NULL,
                suffix TEXT NOT NULL,
                versions TEXT NOT NULL,
                current INTEGER NOT NULL DEFAULT 0,
                created REAL NOT NULL,
                modified REAL NOT NULL
            );
            CREATE INDEX IF NOT EXISTS sentence_versions_draft ON sentence_versions (draft_id);",
        )?;
        Ok(())
    }

    /// A draft's saved versions, re-anchored against `text`. A record whose passage is gone
    /// comes back detached (length 0) so the caller can move its wordings to the Stash.
    pub fn sentence_versions(&self, draft_id: &str, text: &str) -> Result<Vec<SentenceVersion>> {
        self.ensure_sentence_versions()?;
        let mut statement = self.db.prepare(
            "SELECT id, draft_id, location, length, quote, prefix, suffix, versions, current, created, modified
             FROM sentence_versions WHERE draft_id = ?1 ORDER BY location, created",
        )?;
        let rows = statement.query_map(rusqlite::params![draft_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, f64>(9)?,
                row.get::<_, f64>(10)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, draft_id, location, length, quote, prefix, suffix, versions, current, created, modified) = row?;
            let Ok(id) = Uuid::parse_str(&id) else { continue };
            let Ok(versions) = serde_json::from_str::<Vec<String>>(&versions) else { continue };
            if versions.is_empty() || location < 0 || length < 0 {
                continue;
            }
            let anchor = CommentAnchor {
                location: location as usize,
                length: length as usize,
                quote,
                prefix,
                suffix,
            };
            let index = (current.max(0) as usize).min(versions.len() - 1);
            let mut record = SentenceVersion {
                id,
                draft_id,
                anchor,
                versions,
                index,
                created,
                modified,
            };
            let attached = record.anchor.length > 0 && text.get(record.anchor.range()) == Some(record.anchor.quote.as_str());
            if !attached {
                match relocate(&record, text) {
                    Some(range) => record.apply_range(range, text),
                    None => record.anchor.length = 0,
                }
            }
            if record.anchor.length > 0 {
                let range = clamp_range(text, record.anchor.range());
                if range.is_empty() {
                    record.anchor.length = 0;
                    continue;
                }
                let shown = text[range.clone()].to_string();
                if record.versions.get(record.index) != Some(&shown) {
                    if let Some(other) = record.versions.iter().position(|word| *word == shown) {
                        record.index = other;
                    } else {
                        record.versions[record.index] = shown.clone();
                    }
                    record.apply_range(range, text);
                }
            }
            out.push(record);
        }
        Ok(out)
    }

    pub fn save_sentence_version(&self, record: &SentenceVersion) -> Result<()> {
        self.ensure_sentence_versions()?;
        let versions = serde_json::to_string(&record.versions)
            .map_err(|error| crate::workspace::WorkspaceError::Message(error.to_string()))?;
        self.db.execute(
            "INSERT INTO sentence_versions (id, draft_id, location, length, quote, prefix, suffix, versions, current, created, modified)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET draft_id = excluded.draft_id, location = excluded.location, length = excluded.length,
                quote = excluded.quote, prefix = excluded.prefix, suffix = excluded.suffix, versions = excluded.versions,
                current = excluded.current, modified = excluded.modified",
            rusqlite::params![
                record.id.to_string(),
                record.draft_id,
                record.anchor.location as i64,
                record.anchor.length as i64,
                record.anchor.quote,
                record.anchor.prefix,
                record.anchor.suffix,
                versions,
                record.index as i64,
                record.created,
                record.modified,
            ],
        )?;
        Ok(())
    }

    pub fn delete_sentence_version(&self, id: &Uuid) -> Result<()> {
        self.ensure_sentence_versions()?;
        self.db.execute(
            "DELETE FROM sentence_versions WHERE lower(id) = ?1",
            rusqlite::params![id.to_string()],
        )?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Loading and tracking
// ---------------------------------------------------------------------------

impl State {
    /// Show the versions of the active note, loading them from the workspace when the open
    /// note changes. Cheap when nothing changed, safe to call every poll.
    pub fn versions_bind_active(&mut self) {
        let Some(note) = self.notes.get(self.active) else {
            self.versions.draft = None;
            self.versions.items.clear();
            self.versions.fresh = None;
            return;
        };
        let key = draft_key(note);
        if self.versions.draft.as_deref() == Some(key.as_str()) {
            return;
        }
        self.versions.draft = Some(key);
        self.versions.items.clear();
        self.versions.fresh = None;
        self.versions.control_hover = None;
        let Some(note) = self.notes.get(self.active) else { return };
        if note.draft_id.is_empty() {
            return;
        }
        let Some(workspace) = self.workspace.as_ref() else { return };
        let mut detached = Vec::new();
        match workspace.sentence_versions(&note.draft_id, &note.body.text) {
            Ok(items) => {
                for record in items {
                    if record.anchor.length == 0 || record.versions.len() < 2 {
                        detached.push(record);
                    } else {
                        self.versions.items.push(record);
                    }
                }
            }
            Err(error) => eprintln!("Matilde: could not load sentence versions: {error}"),
        }
        // Passages that vanished while the note was closed: other wordings go to the Stash,
        // the record itself goes, so nothing is lost.
        for record in detached {
            let others: Vec<String> = record
                .versions
                .iter()
                .enumerate()
                .filter(|(index, word)| *index != record.index && !word.trim().is_empty())
                .map(|(_, word)| word.clone())
                .collect();
            stash_wordings(self, self.active, &others);
            if let Some(workspace) = self.workspace.as_ref() {
                let _ = workspace.delete_sentence_version(&record.id);
            }
        }
    }

    fn versions_ensure_loaded(&mut self) {
        let Some(note) = self.notes.get(self.active) else { return };
        let key = draft_key(note);
        if self.versions.draft.as_deref() != Some(key.as_str()) {
            self.versions_bind_active();
        }
    }

    fn save_version(&self, record: &SentenceVersion) {
        let Some(note) = self.notes.get(self.active) else { return };
        if self.versions.draft.as_deref() != Some(draft_key(note).as_str()) || note.draft_id.is_empty() {
            return;
        }
        let Some(workspace) = self.workspace.as_ref() else { return };
        if let Err(error) = workspace.save_sentence_version(record) {
            eprintln!("Matilde: could not save sentence versions: {error}");
        }
    }

    fn delete_version(&self, id: &Uuid) {
        let Some(note) = self.notes.get(self.active) else { return };
        if self.versions.draft.as_deref() != Some(draft_key(note).as_str()) || note.draft_id.is_empty() {
            return;
        }
        let Some(workspace) = self.workspace.as_ref() else { return };
        if let Err(error) = workspace.delete_sentence_version(id) {
            eprintln!("Matilde: could not delete sentence versions: {error}");
        }
    }
}

/// Append spare wordings to the note's Stash as quiet bullets. Never changes the note.
fn stash_wordings(state: &mut State, note_index: usize, words: &[String]) {
    let words: Vec<String> = words
        .iter()
        .map(|word| word.trim().replace('\n', " "))
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        return;
    }
    let family = state.notes.get(note_index).map(crate::keep_going::draft_key);
    if state.stash.family.as_deref() != family.as_deref() && note_index == state.active {
        state.stash_bind_active();
    }
    let mut text = state.stash.text.text.clone();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for word in &words {
        text.push_str("- ");
        text.push_str(word);
        text.push('\n');
    }
    let mut edit = TextEdit::new(text.clone()).with_return_inserts_newline(true);
    edit.set_caret(text.len());
    state.stash.text = edit;
    state.stash.cursor = text.len();
    state.stash_edited(now_seconds());
    if state.workspace.is_some() {
        state.stash_flush();
    }
}

/// Drop an unwritten new version once its passage is no longer selected for typing.
pub fn settle(state: &mut State) {
    let Some((id, index, prev)) = state.versions.fresh else { return };
    let Some(note) = state.notes.get(state.active) else {
        state.versions.fresh = None;
        return;
    };
    if state.versions.draft.as_deref() != Some(draft_key(note).as_str()) {
        return;
    }
    let Some(record) = state.versions.items.iter().find(|record| record.id == id).cloned() else {
        state.versions.fresh = None;
        return;
    };
    // The first edit turned the duplicate into the writer's new wording.
    if record.index != index || record.versions.get(index) != record.versions.get(prev) {
        state.versions.fresh = None;
        return;
    }
    let range = clamp_range(&note.body.text, record.anchor.range());
    let (anchor, focus) = note.body.range();
    if anchor.min(focus) == range.start && anchor.max(focus) == range.end {
        return;
    }
    // Nothing was written: drop the duplicate quietly; a lone wording keeps no record.
    let mut remove = None;
    let mut updated = None;
    if let Some(slot) = state.versions.items.iter_mut().find(|record| record.id == id) {
        if index > 0 && index == slot.versions.len().saturating_sub(1) {
            slot.versions.pop();
            slot.index = prev.min(slot.versions.len().saturating_sub(1));
            slot.modified = now_seconds();
            if slot.versions.len() >= 2 {
                updated = Some(slot.clone());
            } else {
                remove = Some(slot.id);
            }
        } else {
            state.versions.fresh = None;
            return;
        }
    }
    state.versions.fresh = None;
    if let Some(id) = remove {
        state.versions.items.retain(|record| record.id != id);
        state.delete_version(&id);
    } else if let Some(record) = updated {
        state.save_version(&record);
    }
}

/// Track this note's versions across one body change: edits shift or grow the passage, edits
/// inside update the wording shown, and deleting the whole passage moves the others to the
/// Stash.
pub fn after_body_change(state: &mut State, note_index: usize, old_body: &str, new_body: &str) {
    if state.versions.items.is_empty() {
        return;
    }
    let Some(note) = state.notes.get(note_index) else { return };
    if note_index != state.active || state.versions.draft.as_deref() != Some(draft_key(note).as_str()) {
        return;
    }
    let edit = TextEditDelta::between(old_body, new_body);
    let now = now_seconds();
    let mut fresh = state.versions.fresh;
    let silent = state.versions.silent;
    let mut removed: Vec<Uuid> = Vec::new();
    let mut changed: Vec<SentenceVersion> = Vec::new();
    let mut stash: Vec<String> = Vec::new();
    for record in state.versions.items.iter_mut() {
        if silent == Some(record.id) {
            continue;
        }
        let mut next = track(record, &edit, new_body);
        if next.anchor.length == 0 || next.anchor.range().end > new_body.len() {
            let others: Vec<String> = next
                .versions
                .iter()
                .enumerate()
                .filter(|(index, word)| *index != next.index && !word.trim().is_empty())
                .map(|(_, word)| word.clone())
                .collect();
            stash.extend(others);
            removed.push(next.id);
            continue;
        }
        if next.anchor == record.anchor && next.versions == record.versions && next.index == record.index {
            continue;
        }
        let range = clamp_range(new_body, next.anchor.range());
        if range.is_empty() {
            continue;
        }
        next.apply_range(range.clone(), new_body);
        let quote = new_body[range].to_string();
        let shown = next.versions.get(next.index).cloned().unwrap_or_default();
        if quote != shown {
            let fresh_here = matches!(fresh, Some((id, index, _)) if id == next.id && index == next.index);
            if fresh_here {
                next.versions[next.index] = quote.clone();
                fresh = None;
            } else if let Some(other) = next
                .versions
                .iter()
                .enumerate()
                .position(|(index, word)| index != next.index && *word == quote)
            {
                // The document now shows another existing version (Undo after a flip, say).
                next.index = other;
            } else if next.index < next.versions.len() {
                next.versions[next.index] = quote.clone();
            }
        }
        next.modified = now;
        let unresolved = matches!(fresh, Some((id, index, prev)) if id == next.id && index == next.index
            && next.versions.get(index) == next.versions.get(prev));
        *record = next.clone();
        if !unresolved && next.versions.len() >= 2 {
            changed.push(next);
        }
    }
    if !removed.is_empty() {
        state.versions.items.retain(|record| !removed.contains(&record.id));
        for id in &removed {
            if fresh.map(|(fresh_id, _, _)| fresh_id) == Some(*id) {
                fresh = None;
            }
            if state.versions.control_hover == Some(*id) {
                state.versions.control_hover = None;
            }
            state.delete_version(id);
        }
    }
    state.versions.fresh = fresh;
    for record in &changed {
        state.save_version(record);
    }
    stash_wordings(state, note_index, &stash);
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn record_at(records: &[SentenceVersion], text: &str, a: usize, b: usize) -> Option<Uuid> {
    let (start, end) = (a.min(b), a.max(b));
    records
        .iter()
        .filter(|record| record.versions.len() >= 2 && record.anchor.length > 0)
        .filter(|record| {
            let range = clamp_range(text, record.anchor.range());
            if range.is_empty() {
                return false;
            }
            if start == end {
                range.start <= start && start <= range.end
            } else {
                range.start < end && start < range.end
            }
        })
        .min_by_key(|record| record.anchor.length)
        .map(|record| record.id)
}

fn select_passage(state: &mut State, tx: &mut Tx, range: Range<usize>) {
    if let Some(note) = state.notes.get_mut(state.active) {
        note.body.set_selection(range.start, range.end);
        tx.focus(format!("body-{}", note.id), false);
    }
}

fn fresh_for(state: &mut State, tx: &mut Tx, id: Uuid) {
    // Settle a duplicate left over from an earlier press before starting another.
    if state.versions.fresh.is_some() {
        settle(state);
    }
    let Some(record) = state.versions.items.iter().find(|record| record.id == id).cloned() else {
        return;
    };
    let Some(note) = state.notes.get(state.active) else { return };
    let text = note.body.text.clone();
    let range = clamp_range(&text, record.anchor.range());
    if range.is_empty() {
        return;
    }
    let shown = text[range.clone()].to_string();
    let prev = record.index;
    let Some(slot) = state.versions.items.iter_mut().find(|record| record.id == id) else {
        return;
    };
    if slot.versions.len() >= MAX_VERSIONS {
        return;
    }
    slot.versions[prev] = shown.clone();
    slot.versions.push(shown);
    slot.index = slot.versions.len() - 1;
    slot.modified = now_seconds();
    let index = slot.index;
    state.versions.fresh = Some((id, index, prev));
    select_passage(state, tx, range);
}

/// "Try another version": tuck the current wording behind and leave a fresh version selected
/// so typing replaces it. Uses the selection when given or present, else the sentence at the
/// caret.
pub fn try_another_version(state: &mut State, tx: &mut Tx, selection: Option<Range<usize>>) -> bool {
    if state.screen != crate::model::Screen::Editor {
        return false;
    }
    state.versions_ensure_loaded();
    let Some(note) = state.notes.get(state.active) else { return false };
    let text = note.body.text.clone();
    let (anchor, focus) = note.body.range();
    let (start, end) = (anchor.min(focus), anchor.max(focus));
    let chosen = selection.or_else(|| (end > start).then_some(start..end));
    let target = match chosen {
        Some(range) => {
            let range = trim_range(&text, clamp_range(&text, range));
            if range.is_empty() {
                return false;
            }
            range
        }
        None => match crate::keep_going::sentence_range_at(&text, start) {
            Some(range) => range,
            None => return false,
        },
    };
    let existing = state
        .versions
        .items
        .iter()
        .filter(|record| record.versions.len() >= 2 && record.anchor.length > 0)
        .filter(|record| {
            let range = clamp_range(&text, record.anchor.range());
            !range.is_empty()
                && ((range.start <= target.start && target.end <= range.end)
                    || (target.start <= range.start && range.end <= target.end))
        })
        .min_by_key(|record| record.anchor.length)
        .cloned();
    if let Some(record) = existing {
        fresh_for(state, tx, record.id);
        return state.versions.fresh.is_some();
    }
    let shown = text[target.clone()].to_string();
    if shown.trim().is_empty() {
        return false;
    }
    let now = now_seconds();
    let draft_id = state.notes.get(state.active).map_or(String::new(), |note| note.draft_id.clone());
    let mut record = SentenceVersion {
        id: Uuid::new_v4(),
        draft_id,
        anchor: CommentAnchor::default(),
        versions: vec![shown.clone(), shown],
        index: 1,
        created: now,
        modified: now,
    };
    record.apply_range(target.clone(), &text);
    let id = record.id;
    state.versions.items.push(record);
    state.versions.fresh = Some((id, 1, 0));
    select_passage(state, tx, target);
    true
}

/// The + on the floating control: a new version for this particular passage.
pub fn add_version(state: &mut State, tx: &mut Tx, id: Uuid) {
    state.versions_ensure_loaded();
    fresh_for(state, tx, id);
}

fn trim_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut start = clamp_range(text, range.clone()).start;
    let mut end = clamp_range(text, range).end;
    while start < end {
        let ch = text[start..end].chars().next().unwrap();
        if ch.is_whitespace() {
            start += ch.len_utf8();
        } else {
            break;
        }
    }
    while end > start {
        let ch = text[start..end].chars().next_back().unwrap();
        if ch.is_whitespace() {
            end -= ch.len_utf8();
        } else {
            break;
        }
    }
    start..end
}

/// Swap the shown wording of `id` for the next or previous one, in place, as one undoable
/// edit. `delta` is -1 or +1; the wordings wrap around.
pub fn flip(state: &mut State, _tx: &mut Tx, id: Uuid, delta: isize) -> bool {
    state.versions_ensure_loaded();
    // An unwritten new version steps back quietly instead of flipping past it.
    if let Some((fresh_id, index, prev)) = state.versions.fresh
        && fresh_id == id
    {
        let mut keep = true;
        if let Some(slot) = state.versions.items.iter_mut().find(|record| record.id == id)
            && index > 0
            && index == slot.versions.len().saturating_sub(1)
            && slot.versions.get(index) == slot.versions.get(prev)
        {
            slot.versions.pop();
            slot.index = prev;
            slot.modified = now_seconds();
            keep = slot.versions.len() >= 2;
            if !keep {
                state.versions.items.retain(|record| record.id != id);
                state.delete_version(&id);
            }
        }
        state.versions.fresh = None;
        return keep;
    }
    let Some(record) = state.versions.items.iter().find(|record| record.id == id).cloned() else {
        return false;
    };
    if record.versions.len() < 2 {
        return false;
    }
    let Some(note) = state.notes.get(state.active) else { return false };
    let old_body = note.body.text.clone();
    // Trust the saved range when the quote is one edit behind (an Undo not yet observed).
    let Some(range) = relocate(&record, &old_body).or_else(|| {
        let saved = clamp_range(&old_body, record.anchor.range());
        (!saved.is_empty()).then_some(saved)
    }) else {
        return false;
    };
    let range = clamp_range(&old_body, range);
    if range.is_empty() {
        return false;
    }
    let mut record = record;
    let shown = old_body[range.clone()].to_string();
    if record.versions.get(record.index) != Some(&shown) {
        if let Some(other) = record.versions.iter().position(|word| *word == shown) {
            record.index = other;
        } else if record.index < record.versions.len() {
            record.versions[record.index] = shown.clone();
        }
        record.apply_range(range.clone(), &old_body);
    }
    let count = record.versions.len();
    let new_index = ((record.index as isize + delta).rem_euclid(count as isize)) as usize;
    if new_index == record.index {
        return false;
    }
    let new_text = record.versions[new_index].clone();
    let new_body = format!("{}{}{}", &old_body[..range.start], new_text, &old_body[range.end..]);
    let new_range = range.start..range.start + new_text.len();
    {
        let Some(note) = state.notes.get_mut(state.active) else { return false };
        note.body.replace_text_recorded(new_body.clone());
        note.body.set_caret(new_range.end);
        note.observed_body = new_body.clone();
    }
    // Comments and other passages move with the swap; this record is updated by hand.
    state.versions.silent = Some(id);
    state.track_note_anchors(state.active, &old_body, &new_body);
    state.versions.silent = None;
    record.index = new_index;
    record.apply_range(new_range, &new_body);
    record.modified = now_seconds();
    state.versions.fresh = None;
    if let Some(slot) = state.versions.items.iter_mut().find(|slot| slot.id == id) {
        *slot = record.clone();
    }
    state.save_version(&record);
    state.autosave_due = Some(now_seconds() + crate::model::AUTOSAVE_DEBOUNCE);
    true
}

/// ⌥⌘← / ⌥⌘→: flip the versioned passage the caret or selection is in.
pub fn flip_at_caret(state: &mut State, tx: &mut Tx, delta: isize) -> bool {
    if state.screen != crate::model::Screen::Editor {
        return false;
    }
    state.versions_ensure_loaded();
    let Some(note) = state.notes.get(state.active) else { return false };
    let (anchor, focus) = note.body.range();
    let Some(id) = record_at(&state.versions.items, &note.body.text, anchor, focus) else {
        return false;
    };
    flip(state, tx, id, delta)
}

/// "Keep this one": drop the other wordings into the note's Stash and forget the record. The
/// shown wording stays exactly as it is in the Markdown.
pub fn keep_this_one(state: &mut State, id: Uuid) {
    if let Some((fresh_id, ..)) = state.versions.fresh
        && fresh_id == id
    {
        settle_force(state);
    }
    let Some(record) = state.versions.items.iter().find(|record| record.id == id).cloned() else {
        return;
    };
    let shown = record.versions.get(record.index).cloned().unwrap_or_default();
    let others: Vec<String> = record
        .versions
        .iter()
        .enumerate()
        .filter(|(index, word)| *index != record.index && !word.trim().is_empty() && word.trim() != shown.trim())
        .map(|(_, word)| word.clone())
        .collect();
    stash_wordings(state, state.active, &others);
    state.versions.items.retain(|record| record.id != id);
    if state.versions.fresh.map(|(fresh_id, _, _)| fresh_id) == Some(id) {
        state.versions.fresh = None;
    }
    if state.versions.control_hover == Some(id) {
        state.versions.control_hover = None;
    }
    state.delete_version(&id);
}

/// Settle regardless of the selection (used before "Keep this one").
fn settle_force(state: &mut State) {
    let Some((id, index, prev)) = state.versions.fresh else { return };
    let mut keep = true;
    if let Some(slot) = state.versions.items.iter_mut().find(|record| record.id == id) {
        if index > 0 && index == slot.versions.len().saturating_sub(1) && slot.versions.get(index) == slot.versions.get(prev) {
            slot.versions.pop();
            slot.index = prev;
            slot.modified = now_seconds();
            keep = slot.versions.len() >= 2;
        }
    }
    state.versions.fresh = None;
    if !keep {
        state.versions.items.retain(|record| record.id != id);
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn caret_record(state: &State, note: &crate::model::Note) -> Option<Uuid> {
    if state.versions.draft.as_deref() != Some(draft_key(note).as_str()) {
        return None;
    }
    let (anchor, focus) = note.body.range();
    record_at(&state.versions.items, &note.body.text, anchor, focus)
}

/// The fine dotted accent underline under every passage that has more than one wording.
pub fn decorations(state: &State, note_index: usize, paper: Paper) -> Vec<TextDecoration> {
    let Some(note) = state.notes.get(note_index) else { return Vec::new() };
    if state.versions.draft.as_deref() != Some(draft_key(note).as_str()) {
        return Vec::new();
    }
    let active = caret_record(state, note);
    let mut out: Vec<(u32, TextDecoration)> = state
        .versions
        .items
        .iter()
        .filter(|record| record.versions.len() >= 2 && record.anchor.length > 0)
        .filter_map(|record| {
            let range = clamp_range(&note.body.text, record.anchor.range());
            if range.is_empty() {
                return None;
            }
            let strong = active == Some(record.id);
            let color = paper.accent.alpha(if strong { 0.72 } else { 0.42 });
            let decoration = TextDecoration::underline(range.clone())
                .dotted()
                .color(color)
                .thickness(1.0)
                .offset(3.5);
            Some((range.start as u32, decoration))
        })
        .collect();
    out.sort_by_key(|(start, _)| *start);
    out.into_iter().map(|(_, decoration)| decoration).collect()
}

/// Invisible keyed covers over each versioned passage, so the floating control knows where
/// the passage begins and where its last line ends. Each passage gets two: its whole range
/// (`versions-anchor-<id>`, laid out on its first line) and its final character
/// (`versions-tail-<id>`, laid out on its last line, for a sentence that wraps).
pub fn marks(state: &State, note_index: usize) -> Vec<TextHighlight> {
    let Some(note) = state.notes.get(note_index) else { return Vec::new() };
    if state.versions.draft.as_deref() != Some(draft_key(note).as_str()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for record in &state.versions.items {
        if record.versions.len() < 2 || record.anchor.length == 0 {
            continue;
        }
        let range = clamp_range(&note.body.text, record.anchor.range());
        if range.is_empty() {
            continue;
        }
        let tail_start = note.body.text[..range.end]
            .char_indices()
            .next_back()
            .map_or(range.start, |(at, _)| at)
            .max(range.start);
        let end = range.end;
        out.push(TextHighlight::new(range, Color::TRANSPARENT).pad(0.0).key(anchor_key(record.id)));
        out.push(
            TextHighlight::new(tail_start..end, Color::TRANSPARENT)
                .pad(0.0)
                .key(tail_key(record.id)),
        );
    }
    out
}

fn anchor_key(id: Uuid) -> String {
    format!("versions-anchor-{id}")
}

fn tail_key(id: Uuid) -> String {
    format!("versions-tail-{id}")
}

fn mini_button(
    glyph: &'static rune::Icon,
    label: &'static str,
    glyph_size: f32,
    paper: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el()
        .size(23.0, 23.0)
        .center()
        .radius(ui::RADIUS_PILL)
        .hover(paper.ink.alpha(0.07))
        .press_scale(0.94)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(label)
        .help(label)
        .on_press(on_press)
        .child(icon(glyph, glyph_size).color(paper.muted.alpha(0.92)))
}

fn hover_hit(rects: &[[f32; 4]], pointer: Option<[f32; 2]>, on_control: bool) -> bool {
    if on_control {
        return true;
    }
    let Some([x, y]) = pointer else { return false };
    rects.iter().any(|rect| {
        let width = rect[2].max(140.0) + 28.0;
        x >= rect[0] - 8.0
            && x <= rect[0] + width
            && y >= rect[1] - 4.0
            && y <= rect[1] + rect[3] + 42.0
    })
}

/// The tiny floating control for the versioned passage the caret is in or the pointer is over:
/// ‹ n of m ›, "Keep this one" and a small add button.
pub fn floating_control(s: &State, cx: &mut Cx<State>, p: Paper) -> Option<El> {
    let note = s.notes.get(s.active)?;
    if s.versions.draft.as_deref() != Some(draft_key(note).as_str()) {
        return None;
    }
    if s.versions.items.is_empty() {
        return None;
    }
    let body_key = format!("body-{}", note.id);
    let body_layout = cx.layout(&body_key)?;
    let body_window = cx.window_layout(&body_key);
    let shift = body_window.map_or(0.0, |window| window[1] - body_layout[1]);
    let rect_of = |key: String| cx.layout(&key).map(|rect| [rect[0], rect[1] + shift, rect[2], rect[3]]);
    let pair_of = |id: Uuid| -> Option<([f32; 4], [f32; 4])> {
        let start = rect_of(anchor_key(id))?;
        let tail = rect_of(tail_key(id)).unwrap_or(start);
        Some((start, tail))
    };
    let caret = caret_record(s, note);
    let pointer = s.versions.pointer;
    let hovered = s
        .versions
        .items
        .iter()
        .filter(|record| record.versions.len() >= 2 && record.anchor.length > 0)
        .filter_map(|record| {
            let (start, tail) = pair_of(record.id)?;
            hover_hit(&[start, tail], pointer, s.versions.control_hover == Some(record.id)).then_some(record.id)
        })
        .next();
    let id = caret
        .or(hovered)
        .or_else(|| s.versions.control_hover.filter(|id| s.versions.items.iter().any(|record| record.id == *id)))?;
    let record = s.versions.items.iter().find(|record| record.id == id)?;
    if record.versions.len() < 2 || record.anchor.length == 0 {
        return None;
    }
    let (start, tail) = pair_of(id)?;
    if let Some(window) = body_window {
        let visible = tail[1] + tail[3] > window[1] + 2.0 && start[1] < window[1] + window[3] - 2.0;
        if !visible && s.versions.control_hover != Some(id) {
            return None;
        }
    }
    // Below the passage's last line, lined up with the start of the sentence.
    let rect = [start[0], tail[1], start[2].max(64.0), tail[3]];
    let count = record.versions.len();
    let position = record.index.min(count - 1) + 1;
    let previous = mini_button(&icons::CHEVRON_LEFT, "Previous version", 15.0, p, move |s, tx| {
        flip(s, tx, id, -1);
    });
    let next = mini_button(&icons::CHEVRON_RIGHT, "Next version", 15.0, p, move |s, tx| {
        flip(s, tx, id, 1);
    });
    let keep = mini_button(&icons::CHECK, "Keep this one", 14.0, p, move |s, _tx| {
        keep_this_one(s, id);
    });
    let add = mini_button(&icons::PLUS, "Add a version", 14.0, p, move |s, tx| {
        add_version(s, tx, id);
    });
    let control = row()
        .key("versions-control")
        // Pressing the control must not take focus away, or the writing and the control
        // would both vanish before the click lands.
        .preserve_focus_on_press(true)
        .h(28.0)
        .px(3.0)
        .gap(1.0)
        .center_y()
        .radius(ui::RADIUS_PILL)
        .fill(p.card)
        .border(1.0, p.ink.alpha(0.11))
        .shadow(2.0, 8.0, p.shadow.alpha(0.09))
        .on_hover_change(move |s: &mut State, inside, _tx| {
            if inside {
                s.versions.control_hover = Some(id);
            } else if s.versions.control_hover == Some(id) {
                s.versions.control_hover = None;
            }
        })
        .child(previous)
        .child(
            el()
                .w(46.0)
                .center()
                .child(text(format!("{position} of {count}")).font(ui_font(11.0, 500.0)).color(p.muted)),
        )
        .child(next)
        .child(el().w(1.0).h(14.0).mx(2.0).fill(p.hairline))
        .child(keep)
        .child(add);
    Some(
        ui::floating(control)
            .anchored_rect(rect, Side::Bottom, Align::Start, 5.0)
            .anchored_in(format!("paper-stage-{}", note.id))
            .anchored_margin(8.0),
    )
}

/// A versioned passage for headless scenes and tests: `range` is where the shown wording
/// (`versions[index]`) sits in `text`.
pub fn seed(
    text: &str,
    draft_id: &str,
    range: Range<usize>,
    versions: &[&str],
    index: usize,
) -> SentenceVersion {
    let now = now_seconds();
    let shown = text.get(range.clone()).map_or(String::new(), str::to_string);
    let mut version_list: Vec<String> = versions.iter().map(|word| word.to_string()).collect();
    if version_list.is_empty() {
        version_list.push(shown.clone());
    }
    let index = index.min(version_list.len() - 1);
    version_list[index] = shown.clone();
    let mut record = SentenceVersion {
        id: Uuid::new_v4(),
        draft_id: draft_id.to_string(),
        anchor: CommentAnchor::default(),
        versions: version_list,
        index,
        created: now,
        modified: now,
    };
    record.apply_range(range, text);
    record
}

/// The last pointer position, kept by the root view so the control can appear on hover.
pub fn pointer_moved(state: &mut State, x: f32, y: f32) {
    if state.versions.items.is_empty() {
        // Nothing to hover: forget the pointer so plain mouse moves stay cheap.
        if state.versions.pointer.is_some() {
            state.versions.pointer = None;
        }
        return;
    }
    if state.versions.pointer == Some([x, y]) {
        return;
    }
    state.versions.pointer = Some([x, y]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Screen;
    use tempfile::tempdir;

    fn state_with(text: &str, caret: usize) -> State {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.active = 0;
        state.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
        state.notes[0].body.set_caret(caret);
        state.notes[0].body.focused = true;
        state.version_note_prepare();
        state
    }

    impl State {
        fn version_note_prepare(&mut self) {
            self.versions_bind_active();
        }
    }

    #[test]
    fn picking_a_sentence_uses_the_selection_or_the_sentence_at_the_caret() {
        let text = "First one. Second one here! Third? Done";
        assert_eq!(&text[crate::keep_going::sentence_range_at(text, 3).unwrap()], "First one.");
        assert_eq!(&text[crate::keep_going::sentence_range_at(text, 12).unwrap()], "Second one here!");
        assert_eq!(&text[crate::keep_going::sentence_range_at(text, 30).unwrap()], "Third?");
        assert_eq!(&text[crate::keep_going::sentence_range_at(text, text.len()).unwrap()], "Done");
        assert_eq!(crate::keep_going::sentence_range_at("", 0), None);
    }

    #[test]
    fn another_version_selects_the_sentence_and_the_first_edit_becomes_the_new_wording() {
        let text = "First one. Second one here! Third?";
        let mut state = state_with(text, 13);
        let mut tx = Tx::default();
        assert!(try_another_version(&mut state, &mut tx, None));
        assert_eq!(state.versions.items.len(), 1);
        let record = state.versions.items[0].clone();
        assert_eq!(record.versions.len(), 2);
        assert_eq!(record.index, 1);
        let (a, b) = state.notes[0].body.range();
        assert_eq!(&text[a..b], "Second one here!");
        assert!(state.versions.fresh.is_some());
        // The unwritten duplicate is never saved; editing turns it into the new wording.
        let new_body = state.notes[0].body.text.replacen("Second one here!", "A quieter second sentence.", 1);
        state.notes[0].body.replace_text_recorded(new_body.clone());
        state.notes[0].body.set_caret(a + "A quieter second sentence.".len());
        state.track_note_anchors(0, text, &new_body);
        let record = state.versions.items[0].clone();
        assert_eq!(record.versions, vec!["Second one here!".to_string(), "A quieter second sentence.".to_string()]);
        assert_eq!(record.index, 1);
        assert!(state.versions.fresh.is_none());
        assert_eq!(record.anchor.quote, "A quieter second sentence.");
    }

    #[test]
    fn an_unwritten_version_disappears_when_the_selection_leaves_it() {
        let text = "One sentence.";
        let mut state = state_with(text, 3);
        let mut tx = Tx::default();
        assert!(try_another_version(&mut state, &mut tx, None));
        assert!(state.versions.fresh.is_some());
        // Still selected: it waits.
        settle(&mut state);
        assert_eq!(state.versions.fresh.is_some(), true);
        // The writer clicks elsewhere: the empty duplicate goes quietly and the record with it.
        state.notes[0].body.set_caret(0);
        settle(&mut state);
        assert!(state.versions.fresh.is_none());
        assert!(state.versions.items.is_empty());
        assert_eq!(state.notes[0].body.text, text);
    }

    #[test]
    fn the_document_holds_the_shown_wording_and_flipping_swaps_it_in_place() {
        let text = "First one. Second one here! Third?";
        let mut state = state_with(text, 13);
        let range = 11..27;
        let record = seed(text, "", range.clone(), &["Second one here!", "Another wording.", "One more."], 0);
        state.versions.items = vec![record.clone()];
        state.versions.draft = Some(draft_key(&state.notes[0]));
        state.versions.fresh = None;
        let mut tx = Tx::default();
        assert!(flip(&mut state, &mut tx, record.id, 1));
        assert_eq!(state.notes[0].body.text, "First one. Another wording. Third?");
        assert_eq!(state.versions.items[0].index, 1);
        assert_eq!(state.versions.items[0].anchor.quote, "Another wording.");
        // Back the other way wraps around.
        assert!(flip(&mut state, &mut tx, record.id, -1));
        assert_eq!(state.notes[0].body.text, text);
        assert_eq!(state.versions.items[0].index, 0);
        // One undoable step per flip: undo brings the previous wording back.
        let before_undo = state.notes[0].body.text.clone();
        state.notes[0].body.undo();
        let reverted = state.notes[0].body.text.clone();
        assert_eq!(reverted, "First one. Another wording. Third?");
        // Observed, the document now shows another existing version; no wording is lost.
        state.track_note_anchors(0, &before_undo, &reverted);
        assert_eq!(state.versions.items[0].versions.len(), 3);
        assert_eq!(state.versions.items[0].index, 1);
        assert_eq!(state.versions.items[0].anchor.quote, "Another wording.");
    }

    #[test]
    fn edits_inside_the_shown_wording_update_it_and_edits_before_shift_the_passage() {
        let text = "First one. Second one here! Third?";
        let mut state = state_with(text, 13);
        let record = seed(text, "", 11..27, &["Second one here!", "Another wording."], 0);
        let id = record.id;
        state.versions.items = vec![record];
        state.versions.draft = Some(draft_key(&state.notes[0]));
        // Shift the passage by typing at the start.
        let shifted = format!("A {text}");
        state.track_note_anchors(0, text, &shifted);
        assert_eq!(state.versions.items[0].anchor.location, 13);
        // Edit the shown wording.
        let edited = shifted.replacen("Second one here!", "Second one, changed!", 1);
        state.track_note_anchors(0, &shifted, &edited);
        assert_eq!(state.versions.items[0].versions[0], "Second one, changed!");
        assert_eq!(state.versions.items[0].versions[1], "Another wording.");
        assert_eq!(state.versions.items[0].id, id);
    }

    #[test]
    fn deleting_the_whole_passage_moves_the_other_wordings_to_the_stash() {
        let text = "First one. Second one here! Third?";
        let mut state = state_with(text, 13);
        state.stash.family = Some(draft_key(&state.notes[0]));
        state.stash.text = TextEdit::new("- an old note\n").with_return_inserts_newline(true);
        let record = seed(text, "", 11..27, &["Second one here!", "Another wording.", "One more."], 0);
        state.versions.items = vec![record];
        state.versions.draft = Some(draft_key(&state.notes[0]));
        let deleted = "First one.  Third?";
        state.track_note_anchors(0, text, deleted);
        assert!(state.versions.items.is_empty());
        let stash = state.stash.text.text.clone();
        assert!(stash.contains("- Another wording."), "{stash}");
        assert!(stash.contains("- One more."), "{stash}");
        assert!(!stash.contains("- Second one here!"));
    }

    #[test]
    fn keep_this_one_stashes_the_others_and_leaves_the_wording_alone() {
        let text = "First one. Another wording. Third?";
        let mut state = state_with(text, 13);
        state.stash.family = Some(draft_key(&state.notes[0]));
        let record = seed(text, "", 11..28, &["Second one here!", "Another wording.", "One more."], 1);
        let id = record.id;
        state.versions.items = vec![record];
        state.versions.draft = Some(draft_key(&state.notes[0]));
        keep_this_one(&mut state, id);
        assert!(state.versions.items.is_empty());
        assert_eq!(state.notes[0].body.text, text);
        let stash = state.stash.text.text.clone();
        assert!(stash.contains("- Second one here!"));
        assert!(stash.contains("- One more."));
        assert!(!stash.contains("- Another wording."));
    }

    #[test]
    fn versions_round_trip_through_the_workspace_database_and_follow_external_edits() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let body = "Opening line. The light goes at four and the trams glow. Closing line.";
        let draft = workspace.create("Draft", "", "", body).unwrap();
        let start = body.find("The light").unwrap();
        let end = start + "The light goes at four and the trams glow.".len();
        let record = seed(body, &draft.id, start..end, &[&body[start..end], "At four the light drains out."], 0);
        workspace.save_sentence_version(&record).unwrap();
        // It never touches the Markdown or the sync ledger.
        assert_eq!(std::fs::read_to_string(root.path().join("Draft.md")).unwrap(), body);
        assert!(workspace.sync_ledger_entries(None).unwrap_or_default().is_empty());
        // Reopen and read it back.
        let loaded = workspace.sentence_versions(&draft.id, body).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].versions, record.versions);
        assert_eq!(loaded[0].anchor.range(), start..end);
        // An external edit that adds words before the passage relocates it, and the wording shown
        // follows the document.
        let moved = format!("A new first line.\n\n{body}");
        std::fs::write(root.path().join("Draft.md"), &moved).unwrap();
        let loaded = workspace.sentence_versions(&draft.id, &moved).unwrap();
        assert_eq!(loaded.len(), 1);
        let range = loaded[0].anchor.range();
        assert_eq!(&moved[range], "The light goes at four and the trams glow.");
        // Delete the passage outside Matilde: it comes back detached so the caller stashes it.
        let gone = "A new first line.";
        let loaded = workspace.sentence_versions(&draft.id, gone).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].anchor.length, 0);
    }

    #[test]
    fn versions_survive_a_relaunch_and_flip_the_markdown_file() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let body = "Opening line. The light goes at four and the trams glow. Closing line.";
        workspace.create("Draft", "", "", body).unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.open_note(0);
        let start = state.notes[0].body.text.find("The light").unwrap();
        let end = start + "The light goes at four and the trams glow.".len();
        state.notes[0].body.set_selection(start, end);
        state.notes[0].body.focused = true;
        let mut tx = Tx::default();
        assert!(try_another_version(&mut state, &mut tx, None));
        assert_eq!(state.versions.items.len(), 1);
        // Type the new wording over the selected sentence, as the field does.
        state.notes[0].body.insert("The light leaves at four.");
        let new_body = state.notes[0].body.text.clone();
        state.observe_edits_at(1.0);
        let record = state.versions.items[0].clone();
        assert_eq!(
            record.versions,
            vec!["The light goes at four and the trams glow.".to_string(), "The light leaves at four.".to_string()]
        );
        assert_eq!(record.index, 1);
        state.flush_active();
        assert_eq!(std::fs::read_to_string(root.path().join("Draft.md")).unwrap(), new_body);

        // Relaunch: the versions load from the workspace database; flipping rewrites the file.
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.open_note(0);
        assert_eq!(state.versions.items.len(), 1);
        let record = state.versions.items[0].clone();
        assert_eq!(record.versions.len(), 2);
        assert_eq!(record.index, 1);
        assert_eq!(&state.notes[0].body.text[record.anchor.range()], "The light leaves at four.");
        let mut tx = Tx::default();
        assert!(flip(&mut state, &mut tx, record.id, -1));
        assert!(state.notes[0].body.text.contains("The light goes at four and the trams glow."));
        state.flush_active();
        assert_eq!(std::fs::read_to_string(root.path().join("Draft.md")).unwrap(), body);
    }

    #[test]
    fn a_versioned_passage_round_trips_through_the_editor_tracking() {
        let text = "First one. Second one here! Third?";
        let mut state = state_with(text, 13);
        let record = seed(text, "", 11..27, &["Second one here!", "Another wording."], 0);
        state.versions.items = vec![record.clone()];
        state.versions.draft = Some(draft_key(&state.notes[0]));
        let mut tx = Tx::default();
        // The floating control flips and the document text is undoable.
        assert!(flip_at_caret(&mut state, &mut tx, 1));
        assert_eq!(state.notes[0].body.text, "First one. Another wording. Third?");
        assert_eq!(state.versions.items[0].versions.len(), 2);
        assert_eq!(state.versions.items[0].index, 1);
    }
}
