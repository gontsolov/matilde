//! Anchored passages (`CommentAnchor`, shared by private comments and Ask Matilde
//! threads) and the unified right-margin comment column.
//!
//! Private comments live only in SQLite (`user_comments`); the Markdown body is never
//! changed to hold them. Anchors follow edits in UTF-8 bytes on character boundaries:
//! edits before shift a passage, edits inside grow or shrink it, partial deletion
//! shrinks to what remains, full deletion detaches it (undo restores it).

use std::ops::Range;

use rusqlite::params;
use rune::{
    Cursor, Curve, Cx, Easing, El, Key, Span, TextEdit, TextHighlight, Transition, Tx, col, el, icon,
    row, text, text_input,
};
use uuid::Uuid;

use crate::assist::{ReviewComment, ReviewInput, ReviewSuggestion, WritingReview};
use crate::icons;
use crate::markdown::StyledMarkdown;
use crate::model::{Note, State};
use crate::theme::{Paper, ui_font};
use crate::ui;
use crate::workspace::{Result, Workspace, message, now_seconds};

pub const CONTEXT_LENGTH: usize = 40;

/// UTF-8 byte range plus the quote and surrounding context used to find it again.
/// A zero length means the passage was deleted; the quote stays so undo restores it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommentAnchor {
    pub location: usize,
    pub length: usize,
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
}

impl CommentAnchor {
    pub fn range(&self) -> Range<usize> {
        self.location..(self.location + self.length)
    }
}

pub trait AnchoredPassage: Clone {
    fn anchor(&self) -> CommentAnchor;
    fn set_anchor(&mut self, anchor: CommentAnchor);

    fn apply_range(&mut self, range: Range<usize>, text: &str) {
        let (quote, prefix, suffix) = context_of(range.clone(), text);
        self.set_anchor(CommentAnchor {
            location: range.start,
            length: range.len(),
            quote,
            prefix,
            suffix,
        });
    }
}

impl AnchoredPassage for CommentAnchor {
    fn anchor(&self) -> CommentAnchor {
        self.clone()
    }
    fn set_anchor(&mut self, anchor: CommentAnchor) {
        *self = anchor;
    }
}

/// Clamp a byte range to character boundaries inside `text`.
pub fn clamp_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut start = range.start.min(text.len());
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = range.end.clamp(start, text.len());
    while end > start && !text.is_char_boundary(end) {
        end -= 1;
    }
    start..end
}

/// Up to `CONTEXT_LENGTH` characters before and after `range`, plus the exact quote.
pub fn context_of(
    range: Range<usize>,
    text: &str,
) -> (String, String, String) {
    let range = clamp_range(text, range);
    let mut start = range.start;
    for _ in 0..CONTEXT_LENGTH {
        let Some(character) = text[..start].chars().next_back() else {
            break;
        };
        start -= character.len_utf8();
    }
    let mut end = range.end;
    let mut taken = 0usize;
    for character in text[range.end..].chars() {
        if taken >= CONTEXT_LENGTH {
            break;
        }
        end += character.len_utf8();
        taken += 1;
    }
    (
        text[range.clone()].to_string(),
        text[start..range.start].to_string(),
        text[range.end..end].to_string(),
    )
}

/// One native replacement edit: `range` was removed from the old text and
/// `inserted_len` bytes were inserted in its place. All offsets are UTF-8 bytes
/// on character boundaries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEditDelta {
    pub range: Range<usize>,
    pub inserted_len: usize,
}

impl TextEditDelta {
    pub fn delta(&self) -> isize {
        self.inserted_len as isize - self.range.len() as isize
    }

    /// The single changed span between two texts, compared by Unicode scalar values
    /// so an edit never splits a character.
    pub fn between(old: &str, new: &str) -> Self {
        let mut prefix = 0usize;
        let mut old_chars = old.char_indices();
        let mut new_chars = new.char_indices();
        loop {
            match (old_chars.next(), new_chars.next()) {
                (Some((old_at, old_ch)), Some((new_at, new_ch)))
                    if old_at == new_at && old_ch == new_ch =>
                {
                    prefix = old_at + old_ch.len_utf8();
                }
                _ => break,
            }
        }
        let old_rest = &old[prefix..];
        let new_rest = &new[prefix..];
        let mut suffix_old = 0usize;
        let mut suffix_new = 0usize;
        let mut old_rev = old_rest.char_indices().rev();
        let mut new_rev = new_rest.char_indices().rev();
        loop {
            match (old_rev.next(), new_rev.next()) {
                (Some((old_at, old_ch)), Some((new_at, new_ch)))
                    if old_ch == new_ch
                        && old_at + old_ch.len_utf8() == old_rest.len() - suffix_old
                        && new_at + new_ch.len_utf8() == new_rest.len() - suffix_new =>
                {
                    suffix_old += old_ch.len_utf8();
                    suffix_new += new_ch.len_utf8();
                }
                _ => break,
            }
        }
        Self {
            range: prefix..(old.len() - suffix_old),
            inserted_len: new.len() - prefix - suffix_new,
        }
    }
}

fn occurrences(needle: &str, source: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut from = 0usize;
    while from <= source.len() && found.len() < 500 {
        let Some(relative) = source[from..].find(needle) else {
            break;
        };
        let start = from + relative;
        let end = start + needle.len();
        found.push(start..end);
        let step = source[start..]
            .chars()
            .next()
            .map(|character| character.len_utf8())
            .unwrap_or(1);
        from = start + step;
    }
    found
}

/// Context score for a quote occurrence: 2 when both context sides match.
fn context_score(found: &Range<usize>, passage: &impl AnchoredPassage, source: &str) -> u8 {
    let anchor = passage.anchor();
    let before = if anchor.prefix.is_empty() {
        found.start == 0
    } else {
        found.start >= anchor.prefix.len()
            && source[..found.start].ends_with(anchor.prefix.as_str())
    };
    let after = if anchor.suffix.is_empty() {
        found.end == source.len()
    } else {
        found.end + anchor.suffix.len() <= source.len()
            && source[found.end..].starts_with(anchor.suffix.as_str())
    };
    u8::from(before) + u8::from(after)
}

fn nearest(ranges: Vec<Range<usize>>, location: usize) -> Option<Range<usize>> {
    ranges.into_iter().min_by_key(|range| {
        let distance = if range.start > location {
            range.start - location
        } else {
            location - range.start
        };
        (distance, range.start)
    })
}

/// Exact quote with both context sides intact. Safe to apply on every keystroke.
pub fn strict_match(passage: &impl AnchoredPassage, text: &str) -> Option<Range<usize>> {
    let anchor = passage.anchor();
    let matches: Vec<Range<usize>> = occurrences(&anchor.quote, text)
        .into_iter()
        .filter(|range| context_score(range, passage, text) == 2)
        .collect();
    nearest(matches, anchor.location)
}

/// Full re-anchoring for reopened drafts and external changes: the saved range if it
/// still holds the quote, then the best context match, a unique quote, or the text
/// between a unique prefix and suffix when the passage itself was edited.
pub fn relocate(passage: &impl AnchoredPassage, text: &str) -> Option<Range<usize>> {
    let anchor = passage.anchor();
    let saved = anchor.range();
    if anchor.length > 0
        && saved.end <= text.len()
        && text.is_char_boundary(saved.start)
        && text.is_char_boundary(saved.end)
        && &text[saved.clone()] == anchor.quote
    {
        return Some(saved);
    }
    let found = occurrences(&anchor.quote, text);
    let scored: Vec<(Range<usize>, u8)> = found
        .iter()
        .map(|range| (range.clone(), context_score(range, passage, text)))
        .collect();
    if let Some(best) = scored.iter().map(|(_, score)| *score).max()
        && best > 0
    {
        return nearest(
            scored
                .into_iter()
                .filter(|(_, score)| *score == best)
                .map(|(range, _)| range)
                .collect(),
            anchor.location,
        );
    }
    if found.len() == 1 {
        return found.into_iter().next();
    }
    if anchor.prefix.chars().count() < 8 || anchor.suffix.chars().count() < 8 {
        return None;
    }
    let quote_chars = anchor.quote.chars().count();
    let max_window = (quote_chars.saturating_mul(3)).max(400);
    let mut matches = Vec::new();
    for start in occurrences(&anchor.prefix, text) {
        let after = start.end;
        if after >= text.len() {
            continue;
        }
        let window_end = after
            + text[after..]
                .char_indices()
                .take(max_window)
                .last()
                .map(|(at, character)| at + character.len_utf8())
                .unwrap_or(0);
        if let Some(relative) = text[after..window_end].find(&anchor.suffix)
            && relative > 0
        {
            matches.push(after..(after + relative));
            if matches.len() > 1 {
                return None;
            }
        }
    }
    matches.into_iter().next()
}

/// Apply one replacement edit. Edits before a passage shift it; text typed inside
/// extends it; deleting part of it shrinks it to what remains; replacing exactly the
/// passage keeps the passage comment on the new text. Only deleting all of it
/// detaches the passage (length 0), keeping its quote so undo reattaches it.
pub fn track<T: AnchoredPassage>(passage: &T, edit: &TextEditDelta, text: &str) -> T {
    let mut result = passage.clone();
    let anchor = result.anchor();
    if anchor.length == 0 {
        if let Some(range) = strict_match(passage, text) {
            result.apply_range(range, text);
        }
        return result;
    }
    let edit_start = edit.range.start;
    let edit_end = edit.range.end;
    let start = anchor.location;
    let end = anchor.location + anchor.length;
    if edit_end <= start {
        let moved = (start as isize + edit.delta()).max(0) as usize;
        result.apply_range(moved..(moved + anchor.length), text);
        return result;
    }
    if edit_start >= end {
        result.apply_range(start..end, text);
        return result;
    }
    if let Some(range) = strict_match(passage, text) {
        result.apply_range(range, text);
        return result;
    }
    let (new_start, new_end) = if edit_start >= start && edit_end <= end {
        (start, (end as isize + edit.delta()).max(0) as usize)
    } else if edit_start < start && edit_end < end {
        let moved = edit_start + edit.inserted_len;
        (moved, moved + (end - edit_end))
    } else if edit_start > start && edit_end >= end {
        (start, edit_start)
    } else {
        (start, start)
    };
    if new_end <= new_start || new_end > text.len() {
        result.set_anchor(CommentAnchor {
            location: edit_start.min(text.len()),
            length: 0,
            ..anchor
        });
        return result;
    }
    result.apply_range(new_start..new_end, text);
    result
}

/// The trimmed paragraph around a byte offset, or `None` on an empty line.
pub fn paragraph_range(body: &str, caret: usize) -> Option<Range<usize>> {
    let caret = caret.min(body.len());
    let mut offset = 0usize;
    for part in body.split("\n\n") {
        let start = offset;
        let end = start + part.len();
        if caret >= start && caret <= end {
            let leading = part.len() - part.trim_start().len();
            let trailing = part.trim_end().len();
            if trailing <= leading {
                return None;
            }
            return Some((start + leading)..(start + trailing));
        }
        offset = end + 2;
    }
    None
}

/// The active selection, else the trimmed paragraph at the caret.
pub fn selection_or_paragraph(body: &str, anchor: usize, focus: usize) -> Option<Range<usize>> {
    let start = anchor.min(focus).min(body.len());
    let end = anchor.max(focus).min(body.len());
    if end > start {
        let range = clamp_range(body, start..end);
        return (range.end > range.start).then_some(range);
    }
    paragraph_range(body, start)
}

/// A private note on a passage. Stored only in workspace SQLite; Markdown is never touched.
#[derive(Clone)]
pub struct UserComment {
    pub id: Uuid,
    pub draft_id: String,
    pub text: String,
    pub anchor: CommentAnchor,
    pub created: f64,
    pub modified: f64,
    pub author: Option<String>,
    pub archived: bool,
    pub editor: TextEdit,
}

impl AnchoredPassage for UserComment {
    fn anchor(&self) -> CommentAnchor {
        self.anchor.clone()
    }
    fn set_anchor(&mut self, anchor: CommentAnchor) {
        self.anchor = anchor;
    }
}

impl UserComment {
    #[cfg(test)]
    pub fn new(draft_id: &str, anchor: CommentAnchor) -> Self {
        let now = now_seconds();
        Self {
            id: Uuid::new_v4(),
            draft_id: draft_id.to_string(),
            text: String::new(),
            anchor,
            created: now,
            modified: now,
            author: None,
            archived: false,
            editor: TextEdit::new("").with_return_inserts_newline(true),
        }
    }

    pub fn attached(&self) -> bool {
        self.anchor.length > 0
    }

    pub fn trim_text(&self) -> &str {
        self.text.trim()
    }
}

/// The Mac and iPhone apps, the database and synced records count passages in UTF-16 units;
/// this app's text is UTF-8. Everything crossing the storage boundary is converted.
pub fn utf16_offset(text: &str, byte: usize) -> usize {
    let mut end = byte.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].encode_utf16().count()
}

pub fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (at, character) in text.char_indices() {
        if units >= utf16 {
            return at;
        }
        units += character.len_utf16();
    }
    text.len()
}

fn to_storage<T: AnchoredPassage>(passage: &mut T, text: &str) {
    let mut anchor = passage.anchor();
    let start = utf16_offset(text, anchor.location);
    let end = utf16_offset(text, anchor.location + anchor.length);
    anchor.location = start;
    anchor.length = end - start;
    passage.set_anchor(anchor);
}

fn from_storage<T: AnchoredPassage>(passage: &mut T, text: &str) {
    let mut anchor = passage.anchor();
    let start = byte_offset(text, anchor.location);
    let end = byte_offset(text, anchor.location + anchor.length);
    // Early builds of this app stored byte offsets.
    let saved_as_bytes = text[start..end] != anchor.quote
        && anchor.length > 0
        && text.get(anchor.range()) == Some(anchor.quote.as_str());
    if !saved_as_bytes {
        anchor.location = start;
        anchor.length = end - start;
        passage.set_anchor(anchor);
    }
}

impl Workspace {
    pub fn ensure_user_comments(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS user_comments (id TEXT PRIMARY KEY, draft_id TEXT NOT NULL, body TEXT NOT NULL, location INTEGER NOT NULL, length INTEGER NOT NULL, quote TEXT NOT NULL, prefix TEXT NOT NULL, suffix TEXT NOT NULL, created REAL NOT NULL, modified REAL NOT NULL);
             CREATE INDEX IF NOT EXISTS user_comments_draft ON user_comments (draft_id);",
        )?;
        let columns = self.user_comment_columns()?;
        if !columns.iter().any(|name| name == "archived") {
            self.db
                .execute("ALTER TABLE user_comments ADD COLUMN archived INTEGER NOT NULL DEFAULT 0", [])?;
        }
        if !columns.iter().any(|name| name == "author") {
            self.db
                .execute("ALTER TABLE user_comments ADD COLUMN author TEXT", [])?;
        }
        Ok(())
    }

    fn user_comment_columns(&self) -> Result<Vec<String>> {
        let mut statement = self.db.prepare("PRAGMA table_info(user_comments)")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
        let mut columns = Vec::new();
        for row in rows {
            columns.push(row?);
        }
        Ok(columns)
    }

    /// Active private comments, ordered by passage position.
    pub fn user_comments(&self, draft_id: &str, body: &str) -> Result<Vec<UserComment>> {
        self.user_comments_where(draft_id, body, false)
    }

    /// Archived private comments: hidden from the margin, still visible to Ask Matilde.
    pub fn archived_user_comments(&self, draft_id: &str, body: &str) -> Result<Vec<UserComment>> {
        self.user_comments_where(draft_id, body, true)
    }

    fn user_comments_where(&self, draft_id: &str, text: &str, archived: bool) -> Result<Vec<UserComment>> {
        self.ensure_user_comments()?;
        let mut statement = self.db.prepare(
            "SELECT id, draft_id, body, location, length, quote, prefix, suffix, created, modified, author, archived FROM user_comments WHERE draft_id = ?1 AND archived = ?2 ORDER BY location, created",
        )?;
        let rows = statement.query_map(params![draft_id, i64::from(archived)], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, f64>(8)?,
                row.get::<_, f64>(9)?,
                row.get::<_, Option<String>>(10)?,
                row.get::<_, i64>(11)?,
            ))
        })?;
        let mut comments = Vec::new();
        for row in rows {
            let (
                id,
                draft_id,
                body,
                location,
                length,
                quote,
                prefix,
                suffix,
                created,
                modified,
                author,
                archived,
            ) = row?;
            let Ok(id) = Uuid::parse_str(&id) else {
                continue;
            };
            if location < 0 || length < 0 {
                continue;
            }
            let mut comment = UserComment {
                id,
                draft_id,
                editor: TextEdit::new(body.clone()).with_return_inserts_newline(true),
                text: body,
                anchor: CommentAnchor {
                    location: location as usize,
                    length: length as usize,
                    quote,
                    prefix,
                    suffix,
                },
                created,
                modified,
                author: author.filter(|value| !value.is_empty()),
                archived: archived != 0,
            };
            from_storage(&mut comment, text);
            if comment.attached() && text[comment.anchor.range()] != comment.anchor.quote {
                match relocate(&comment, text) {
                    Some(range) => comment.apply_range(range, text),
                    None => comment.anchor.length = 0,
                }
            }
            comments.push(comment);
        }
        Ok(comments)
    }

    pub fn save_user_comments(&self, comments: &[UserComment], text: &str) -> Result<()> {
        if comments.is_empty() {
            return Ok(());
        }
        self.ensure_user_comments()?;
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let result = (|| -> Result<()> {
            for comment in comments {
                let mut comment = comment.clone();
                to_storage(&mut comment, text);
                let id = stored_id(&comment.id);
                self.db.execute(
                    "DELETE FROM user_comments WHERE id = ?1 AND id <> ?2",
                    params![comment.id.to_string(), id],
                )?;
                // An archive made by another window or app stays.
                self.db.execute(
                    "INSERT INTO user_comments (id, draft_id, body, location, length, quote, prefix, suffix, created, modified, author) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                     ON CONFLICT(id) DO UPDATE SET draft_id = excluded.draft_id, body = excluded.body, location = excluded.location,
                        length = excluded.length, quote = excluded.quote, prefix = excluded.prefix, suffix = excluded.suffix,
                        created = excluded.created, modified = excluded.modified, author = excluded.author",
                    params![
                        id,
                        comment.draft_id,
                        comment.text,
                        comment.anchor.location as i64,
                        comment.anchor.length as i64,
                        comment.anchor.quote,
                        comment.anchor.prefix,
                        comment.anchor.suffix,
                        comment.created,
                        comment.modified,
                        comment.author,
                    ],
                )?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.db.execute_batch("COMMIT")?;
                Ok(())
            }
            Err(error) => {
                let _ = self.db.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    /// Copies a draft's active private comments onto a branch, anchored to the same passages.
    /// Each copy gets its own id, so editing or archiving one draft leaves the other alone.
    pub fn copy_user_comments(&self, from: &str, to: &str, text: &str) -> Result<()> {
        let comments = self.user_comments(from, text)?;
        if comments.is_empty() {
            return Ok(());
        }
        self.ensure_user_comments()?;
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let result = (|| -> Result<()> {
            for comment in comments {
                if comment.trim_text().is_empty() {
                    continue;
                }
                let mut copy = comment.clone();
                copy.id = Uuid::new_v4();
                copy.draft_id = to.to_string();
                copy.archived = false;
                if copy.attached() {
                    if let Some(range) = relocate(&copy, text) {
                        copy.apply_range(range, text);
                    } else {
                        copy.anchor.length = 0;
                    }
                }
                to_storage(&mut copy, text);
                self.db.execute(
                    "INSERT INTO user_comments (id, draft_id, body, location, length, quote, prefix, suffix, created, modified, author) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        stored_id(&copy.id),
                        copy.draft_id,
                        copy.text,
                        copy.anchor.location as i64,
                        copy.anchor.length as i64,
                        copy.anchor.quote,
                        copy.anchor.prefix,
                        copy.anchor.suffix,
                        copy.created,
                        copy.modified,
                        copy.author,
                    ],
                )?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.db.execute_batch("COMMIT")?;
                Ok(())
            }
            Err(error) => {
                let _ = self.db.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    pub fn archive_user_comment(&self, id: &Uuid) -> Result<()> {
        self.ensure_user_comments()?;
        self.db.execute(
            "UPDATE user_comments SET archived = 1 WHERE lower(id) = ?1",
            params![id.to_string()],
        )?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn delete_user_comment(&self, id: &Uuid) -> Result<()> {
        self.ensure_user_comments()?;
        self.db.execute(
            "DELETE FROM user_comments WHERE lower(id) = ?1",
            params![id.to_string()],
        )?;
        Ok(())
    }

    pub fn ensure_reviews(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS writing_reviews (id TEXT PRIMARY KEY, draft_id TEXT NOT NULL, created REAL NOT NULL, payload TEXT NOT NULL);",
        )?;
        Ok(())
    }

    /// A note's reviews. Passages in a review that keeps its own copy of the text are counted in
    /// that copy; the others, which arrived through sync, in the note's body.
    pub fn review_history(&self, draft_id: &str, body: &str) -> Result<Vec<WritingReview>> {
        let mut reviews = self.stored_reviews(Some(draft_id))?;
        for review in &mut reviews {
            let own = review.source.as_ref().map(|source| source.body.clone());
            let text = own.as_deref().unwrap_or(body);
            for comment in &mut review.comments {
                from_storage(comment, text);
                if own.is_none()
                    && comment.status == "open"
                    && !comment.matches(text)
                    && let Some(range) = relocate(comment, text)
                {
                    comment.apply_range(range, text);
                }
            }
        }
        Ok(reviews)
    }

    pub fn save_review(&self, review: &WritingReview, body: &str) -> Result<()> {
        let mut stored = review.clone();
        let own = stored.source.as_ref().map(|source| source.body.clone());
        for comment in &mut stored.comments {
            to_storage(comment, own.as_deref().unwrap_or(body));
        }
        self.save_stored_review(&stored)
    }

    /// Reviews as the database holds them, with passages in UTF-16 units; newest first.
    pub fn stored_reviews(&self, draft_id: Option<&str>) -> Result<Vec<WritingReview>> {
        self.ensure_reviews()?;
        let mut statement = self.db.prepare(
            "SELECT payload FROM writing_reviews WHERE ?1 IS NULL OR draft_id = ?1 ORDER BY created DESC",
        )?;
        let rows = statement.query_map(params![draft_id], |row| row.get::<_, String>(0))?;
        let mut reviews = Vec::new();
        for row in rows {
            // One unreadable review must not hide the others.
            let Ok(mut review) = serde_json::from_str::<WritingReview>(&row?) else {
                continue;
            };
            for comment in &mut review.comments {
                comment.attach_legacy_rewrite();
            }
            reviews.push(review);
        }
        Ok(reviews)
    }

    pub fn has_unreadable_reviews(&self) -> Result<bool> {
        self.ensure_reviews()?;
        let mut statement = self.db.prepare("SELECT payload FROM writing_reviews")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            if serde_json::from_str::<WritingReview>(&row?).is_err() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn save_stored_review(&self, review: &WritingReview) -> Result<()> {
        self.ensure_reviews()?;
        let payload = serde_json::to_string(review).map_err(|error| message(error.to_string()))?;
        let id = stored_id(&review.id);
        self.db.execute(
            "DELETE FROM writing_reviews WHERE id = ?1 AND id <> ?2",
            params![review.id.to_string(), id],
        )?;
        self.db.execute(
            "INSERT OR REPLACE INTO writing_reviews (id, draft_id, created, payload) VALUES (?1, ?2, ?3, ?4)",
            params![id, review.draft_id, review.created, payload],
        )?;
        Ok(())
    }
}

/// The Mac app writes ids in capitals; the same row must be found from either app.
pub fn stored_id(id: &Uuid) -> String {
    id.to_string().to_uppercase()
}

/// Read all persisted comments and review history for a newly loaded note.
pub fn load_note_comments(workspace: &Workspace, draft_id: &str, body: &str) -> (Vec<UserComment>, Vec<UserComment>, Vec<WritingReview>) {
    let active = workspace.user_comments(draft_id, body).unwrap_or_default();
    let archived = workspace.archived_user_comments(draft_id, body).unwrap_or_default();
    let reviews = workspace.review_history(draft_id, body).unwrap_or_default();
    (active, archived, reviews)
}

/// Unified right-margin identity, shared by private comments and Ask Matilde threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarginKey {
    Private(Uuid),
    Ask(Uuid),
}

pub enum MarginItem<'a> {
    /// Every comment on one passage, oldest first.
    Private(Vec<&'a UserComment>),
    Ask(&'a ReviewComment),
}

impl MarginItem<'_> {
    pub fn location(&self) -> usize {
        match self {
            MarginItem::Private(thread) => thread[0].anchor.location,
            MarginItem::Ask(comment) => comment.location,
        }
    }
}

/// The newest non-stale review: its open passages and carried threads are what the margin shows.
pub fn current_review(note: &Note) -> Option<&WritingReview> {
    note.reviews.iter().find(|review| !review.stale)
}

pub fn current_review_index(note: &Note) -> Option<usize> {
    note.reviews.iter().position(|review| !review.stale)
}

/// Comments on exactly the same passage are one conversation, oldest first. A reply is a comment
/// of its own, so it syncs, exports and moves with the text like any other.
fn threads(note: &Note) -> Vec<Vec<&UserComment>> {
    let mut threads: Vec<Vec<&UserComment>> = Vec::new();
    for comment in note.private_comments.iter().filter(|comment| !comment.archived && comment.attached()) {
        match threads.iter_mut().find(|thread| thread[0].anchor.range() == comment.anchor.range()) {
            Some(thread) => thread.push(comment),
            None => threads.push(vec![comment]),
        }
    }
    for thread in &mut threads {
        thread.sort_by(|a, b| a.created.total_cmp(&b.created));
    }
    threads
}

/// Everything the margin shows: comment threads, and Ask Matilde passages that are open,
/// attached and matching the current body.
pub fn margin_items(note: &Note) -> Vec<(MarginKey, MarginItem<'_>)> {
    let mut items: Vec<(MarginKey, MarginItem<'_>)> = threads(note)
        .into_iter()
        .map(|thread| (MarginKey::Private(thread[0].id), MarginItem::Private(thread)))
        .collect();
    if let Some(review) = current_review(note) {
        for comment in &review.comments {
            if comment.status == "open" && comment.length > 0 && comment.matches(&note.body.text) {
                items.push((MarginKey::Ask(comment.id), MarginItem::Ask(comment)));
            }
        }
    }
    items.sort_by_key(|(key, item)| {
        (
            item.location(),
            match key {
                MarginKey::Private(_) => 0u8,
                MarginKey::Ask(_) => 1u8,
            },
        )
    });
    items
}

pub fn has_margin_items(state: &State, note_index: usize) -> bool {
    state
        .notes
        .get(note_index)
        .is_some_and(|note| !margin_items(note).is_empty())
}

impl State {
    fn private_comment_mut(&mut self, id: Uuid) -> Option<&mut UserComment> {
        let note = self.notes.get_mut(self.active)?;
        note.private_comments
            .iter_mut()
            .find(|comment| comment.id == id)
    }

    pub fn private_comment_editor_mut(&mut self, id: Uuid) -> Option<&mut TextEdit> {
        self.private_comment_mut(id).map(|comment| &mut comment.editor)
    }

    pub fn private_comment_by_id(&self, id: Uuid) -> Option<&UserComment> {
        self.notes
            .get(self.active)?
            .private_comments
            .iter()
            .find(|comment| comment.id == id)
    }

    /// The comments sharing a passage with this one, oldest first; just itself once its passage
    /// is gone.
    fn thread_ids(&self, id: Uuid) -> Vec<Uuid> {
        self.notes
            .get(self.active)
            .and_then(|note| {
                threads(note)
                    .into_iter()
                    .find(|thread| thread.iter().any(|comment| comment.id == id))
                    .map(|thread| thread.iter().map(|comment| comment.id).collect())
            })
            .unwrap_or_else(|| vec![id])
    }

    /// The open card. A thread goes by its oldest comment, which can change while it is open.
    pub fn open_margin_key(&self) -> Option<MarginKey> {
        self.assist.open_margin.map(|key| match key {
            MarginKey::Private(id) => MarginKey::Private(self.thread_ids(id)[0]),
            ask => ask,
        })
    }

    /// Persist the inline-edited text of a private comment.
    pub fn persist_private_comment(&mut self, id: Uuid) {
        let Some(body) = self.notes.get(self.active).map(|note| note.body.text.clone()) else {
            return;
        };
        let Some(comment) = self.private_comment_mut(id) else {
            return;
        };
        if comment.text == comment.editor.text {
            return;
        }
        comment.text = comment.editor.text.clone();
        comment.modified = now_seconds();
        let saved = comment.clone();
        if let Some(workspace) = self.workspace.as_ref() {
            if let Err(error) = workspace.save_user_comments(std::slice::from_ref(&saved), &body) {
                eprintln!("Matilde: could not save comment: {error}");
            }
        }
    }

    /// Put the caret in the comment being written, or in its thread's reply field.
    pub fn focus_comment_entry(&self, tx: &mut Tx, id: Uuid) {
        if self.assist.editing_comment == Some(id) {
            tx.focus(format!("comment-text-{id}"), false);
        } else if self.private_comment_by_id(id).is_some() {
            tx.focus(format!("comment-reply-{}", self.thread_ids(id)[0]), false);
        } else if self.comment_by_id(id).is_some() {
            tx.focus(format!("ask-composer-{id}"), false);
        }
    }

    /// Add a private comment on the current selection, else the trimmed paragraph at the caret.
    pub fn add_private_comment_at_cursor(&mut self) -> Option<Uuid> {
        let (body, (anchor, focus)) = {
            let note = self.notes.get(self.active)?;
            (note.body.text.clone(), note.body.range())
        };
        let range = selection_or_paragraph(&body, anchor, focus)?;
        self.add_private_comment_range(range)
    }

    pub fn add_private_comment_range(&mut self, range: Range<usize>) -> Option<Uuid> {
        let now = now_seconds();
        let (body, draft_id) = {
            let note = self.notes.get(self.active)?;
            (note.body.text.clone(), note.draft_id.clone())
        };
        let range = clamp_range(&body, range);
        if range.is_empty() {
            return None;
        }
        self.close_margin();
        // A passage that already has comments opens them, ready for a reply.
        if let Some(note) = self.notes.get(self.active) {
            if let Some(existing) = note
                .private_comments
                .iter()
                .find(|comment| comment.attached() && comment.anchor.range() == range)
            {
                let id = self.thread_ids(existing.id)[0];
                self.assist.open_margin = Some(MarginKey::Private(id));
                return Some(id);
            }
            if let Some(comment) = current_review(note).and_then(|review| {
                review
                    .comments
                    .iter()
                    .find(|comment| comment.status == "open" && comment.range() == range)
            }) {
                let id = comment.id;
                self.assist.open_margin = Some(MarginKey::Ask(id));
                self.assist.open_thread = Some(id);
                return Some(id);
            }
        }
        let (quote, prefix, suffix) = context_of(range.clone(), &body);
        let comment = UserComment {
            id: Uuid::new_v4(),
            draft_id: draft_id.clone(),
            text: String::new(),
            anchor: CommentAnchor {
                location: range.start,
                length: range.len(),
                quote,
                prefix,
                suffix,
            },
            created: now,
            modified: now,
            author: None,
            archived: false,
            editor: TextEdit::new("").with_return_inserts_newline(true),
        };
        let id = comment.id;
        if let Some(note) = self.notes.get_mut(self.active) {
            note.private_comments.push(comment.clone());
        }
        if let Some(workspace) = self.workspace.as_ref() {
            if let Err(error) = workspace.save_user_comments(std::slice::from_ref(&comment), &body) {
                eprintln!("Matilde: could not save comment: {error}");
            }
        }
        self.assist.editing_comment = Some(id);
        self.assist.open_margin = Some(MarginKey::Private(id));
        self.assist.hovered_margin = Some(MarginKey::Private(id));
        Some(id)
    }

    /// Add what is in the reply field to the thread. Returns the new comment.
    pub fn send_comment_reply(&mut self, id: Uuid) -> Option<Uuid> {
        let thread = self.thread_ids(id);
        let words = thread.iter().find_map(|id| {
            let text = self.assist.composer_text(*id).text.trim();
            (!text.is_empty()).then(|| text.to_string())
        })?;
        let newest = thread
            .iter()
            .filter_map(|id| self.private_comment_by_id(*id))
            .map(|comment| comment.created)
            .fold(0.0, f64::max);
        let body = self.notes.get(self.active)?.body.text.clone();
        let mut reply = self.private_comment_by_id(thread[0])?.clone();
        // Another device's clock may be ahead; a reply still comes last.
        let now = now_seconds().max(newest + 0.001);
        reply.id = Uuid::new_v4();
        reply.author = None;
        reply.created = now;
        reply.modified = now;
        reply.editor = TextEdit::new(words.clone()).with_return_inserts_newline(true);
        reply.text = words;
        if let Some(workspace) = self.workspace.as_ref()
            && let Err(error) = workspace.save_user_comments(std::slice::from_ref(&reply), &body)
        {
            eprintln!("Matilde: could not save reply: {error}");
        }
        let id = reply.id;
        self.notes.get_mut(self.active)?.private_comments.push(reply);
        for id in thread {
            self.assist.composers.remove(&id);
        }
        Some(id)
    }

    /// Change one of your own comments where it stands in the thread.
    pub fn edit_comment(&mut self, id: Uuid, tx: &mut Tx) {
        self.finish_editing();
        self.assist.editing_comment = Some(id);
        self.focus_comment_entry(tx, id);
    }

    /// Keep the comment being written. One left without words is taken out.
    fn finish_editing(&mut self) {
        let Some(id) = self.assist.editing_comment.take() else { return };
        self.persist_private_comment(id);
        if self
            .private_comment_by_id(id)
            .is_none_or(|comment| !comment.text.trim().is_empty())
        {
            return;
        }
        let rest = self.thread_ids(id).into_iter().find(|other| *other != id);
        let open = self.assist.open_margin == Some(MarginKey::Private(id));
        self.delete_private_comment(id);
        // The rest of the thread stays open under its next comment.
        if open && let Some(rest) = rest {
            self.assist.open_margin = Some(MarginKey::Private(rest));
            self.assist.hovered_margin = self.assist.open_margin;
            if let Some(draft) = self.assist.composers.remove(&id) {
                self.assist.composers.insert(rest, draft);
            }
        }
    }

    /// Archive a card: a comment with all its replies, or an Ask Matilde thread.
    pub fn archive_margin_item(&mut self, key: MarginKey) {
        let was_open = self.open_margin_key() == Some(key);
        match key {
            MarginKey::Private(id) => {
                self.finish_editing();
                // Finishing can take out an emptied first comment and leave the next in its place.
                let id = match self.assist.open_margin {
                    Some(MarginKey::Private(open)) if was_open => open,
                    _ => id,
                };
                self.send_comment_reply(id);
                for id in self.thread_ids(id) {
                    let Some(note) = self.notes.get_mut(self.active) else { break };
                    let Some(index) = note.private_comments.iter().position(|comment| comment.id == id) else {
                        continue;
                    };
                    let mut comment = note.private_comments.remove(index);
                    comment.archived = true;
                    note.archived_comments.push(comment);
                    if let Some(workspace) = self.workspace.as_ref()
                        && let Err(error) = workspace.archive_user_comment(&id)
                    {
                        eprintln!("Matilde: could not archive comment: {error}");
                    }
                }
            }
            MarginKey::Ask(id) => {
                self.set_ask_status(id, "dismissed");
            }
        }
        if was_open {
            self.assist.open_margin = None;
        }
        if self.assist.hovered_margin == Some(key) {
            self.assist.hovered_margin = None;
        }
    }

    pub fn delete_private_comment(&mut self, id: Uuid) {
        if self.assist.open_margin == Some(MarginKey::Private(id)) {
            self.assist.open_margin = None;
        }
        if let Some(note) = self.notes.get_mut(self.active) {
            note.private_comments.retain(|comment| comment.id != id);
            note.archived_comments.retain(|comment| comment.id != id);
        }
        if let Some(workspace) = self.workspace.as_ref() {
            if let Err(error) = workspace.delete_user_comment(&id) {
                eprintln!("Matilde: could not delete comment: {error}");
            }
        }
    }

    /// Track private comments and Ask Matilde passages across one body edit.
    pub fn track_note_anchors(&mut self, note_index: usize, old_body: &str, new_body: &str) {
        if old_body == new_body {
            return;
        }
        let edit = TextEditDelta::between(old_body, new_body);
        if let Some(note) = self.notes.get(note_index) {
            self.ribbons.follow(note, &edit, new_body, self.workspace.as_ref());
        }
        let (title, goal) = {
            let Some(note) = self.notes.get(note_index) else {
                return;
            };
            (note.title.text.clone(), note.goal.text.clone())
        };
        let input = ReviewInput {
            title,
            goal,
            body: new_body.to_string(),
        };
        let mut changed_comments = Vec::new();
        let mut changed_reviews = Vec::new();
        {
            let Some(note) = self.notes.get_mut(note_index) else {
                return;
            };
            for comment in &mut note.private_comments {
                let before = comment.anchor.clone();
                let updated = track(comment, &edit, new_body);
                comment.anchor = updated.anchor();
                if comment.anchor != before {
                    changed_comments.push(comment.clone());
                }
            }
            for run in &mut note.reviews {
                if run.stale {
                    continue;
                }
                if run.track_with_edit(&input, &edit) {
                    changed_reviews.push(run.clone());
                }
            }
        }
        if let Some(workspace) = self.workspace.as_ref() {
            if !changed_comments.is_empty() {
                if let Err(error) = workspace.save_user_comments(&changed_comments, new_body) {
                    eprintln!("Matilde: could not save tracked comments: {error}");
                }
            }
            for review in &changed_reviews {
                if let Err(error) = workspace.save_review(review, new_body) {
                    eprintln!("Matilde: could not save tracked review: {error}");
                }
            }
        }
        crate::versions::after_body_change(self, note_index, old_body, new_body);
    }
}

impl State {
    /// Close the open margin card, keeping what was typed. A comment or thread left without any
    /// words was never really started, so it goes with it.
    pub fn close_margin(&mut self) {
        self.assist.open_thread = None;
        self.finish_editing();
        let was_open = self.open_margin_key();
        match self.assist.open_margin.take() {
            Some(MarginKey::Private(id)) => {
                self.send_comment_reply(id);
            }
            Some(MarginKey::Ask(id)) => self.discard_empty_thread(id),
            None => {}
        }
        self.assist.hovered_margin = None;
        // Using a comment during a focus session brings the margin back until the session ends.
        if let Some(key) = was_open
            && self.session.is_active()
            && self
                .notes
                .get(self.active)
                .is_some_and(|note| margin_items(note).iter().any(|(item, _)| *item == key))
        {
            self.session.margin_revealed = true;
        }
    }

    /// Open a card from the margin and put the caret in its composer.
    pub fn open_margin_item(&mut self, key: MarginKey, tx: &mut Tx) {
        if self.open_margin_key() == Some(key) {
            return;
        }
        self.close_margin();
        match key {
            MarginKey::Private(id) => {
                self.assist.open_margin = Some(key);
                self.focus_comment_entry(tx, id);
            }
            MarginKey::Ask(id) => {
                self.open_ask_thread(id);
                self.focus_comment_entry(tx, id);
            }
        }
    }
}

/// A plain click on commented text opens its card, as in the margin.
pub fn open_passage_at_caret(s: &mut State, tx: &mut Tx) {
    let Some(note) = s.notes.get(s.active) else { return };
    let (caret, end) = note.body.range();
    if caret != end {
        return;
    }
    let hit = passages(s, s.active)
        .into_iter()
        .filter(|(_, range, _)| range.contains(&caret))
        .min_by_key(|(_, range, _)| range.len())
        .map(|(key, ..)| key);
    if let Some(key) = hit {
        s.open_margin_item(key, tx);
    }
}

/// Every visible passage with its range in the body and whether its card is hovered or open.
fn passages(state: &State, note_index: usize) -> Vec<(MarginKey, Range<usize>, bool)> {
    let Some(note) = state.notes.get(note_index) else {
        return Vec::new();
    };
    let open = state.open_margin_key();
    margin_items(note)
        .into_iter()
        .filter_map(|(key, item)| {
            let range = match item {
                MarginItem::Private(thread) => thread[0].anchor.range(),
                MarginItem::Ask(comment) => comment.range(),
            };
            let range = clamp_range(&note.body.text, range);
            let strong = state.assist.hovered_margin == Some(key)
                || open == Some(key);
            (!range.is_empty()).then_some((key, range, strong))
        })
        .collect()
}

fn passage_color(key: MarginKey, paper: Paper) -> rune::Color {
    match key {
        MarginKey::Private(_) => paper.yellow_rule,
        MarginKey::Ask(_) => paper.accent,
    }
}

/// Underline the anchored passages in the live Markdown, stronger while hovered or open.
pub fn apply_highlights(
    styled: &mut StyledMarkdown,
    state: &State,
    note_index: usize,
    paper: Paper,
) {
    for (key, range, strong) in passages(state, note_index) {
        let color = passage_color(key, paper).alpha(if strong { 0.80 } else { 0.45 });
        styled
            .spans
            .push(Span::new(range.start, range.end).underline(color));
    }
}

/// The faint tint behind each passage: highlighter yellow for a private comment, the accent for
/// Ask Matilde. Each one is keyed, which is also how the margin finds the line its card belongs to.
///
/// With keep, the tint fades along with the softened text outside it.
pub fn passage_highlights(
    state: &State,
    note_index: usize,
    keep: Option<&Range<usize>>,
    paper: Paper,
) -> Vec<TextHighlight> {
    passages(state, note_index)
        .into_iter()
        .map(|(key, range, strong)| {
            let alpha = match key {
                MarginKey::Private(_) => if strong { 0.24 } else { 0.13 },
                MarginKey::Ask(_) => if strong { 0.14 } else { 0.05 },
            };
            let soft = keep.is_some_and(|keep| range.end <= keep.start || range.start >= keep.end);
            let alpha = if soft { alpha * crate::markdown::SOFTENED } else { alpha };
            TextHighlight::new(range, passage_color(key, paper).alpha(alpha))
                .radius(2.0)
                .key(passage_key(key))
        })
        .collect()
}

fn margin_key_label(key: MarginKey) -> String {
    match key {
        MarginKey::Private(id) => format!("private-{id}"),
        MarginKey::Ask(id) => format!("ask-{id}"),
    }
}

fn passage_key(key: MarginKey) -> String {
    format!("passage-{}", margin_key_label(key))
}

fn card_key(key: MarginKey) -> String {
    format!("margin-{}", margin_key_label(key))
}

// ---------------------------------------------------------------------------
// Cards
// ---------------------------------------------------------------------------

const CARD_PADDING: f32 = 14.0;
const CARD_GAP: f32 = 12.0;
/// Lifts a card so the first line of its quote sits on the line of the passage it quotes.
const CARD_LIFT: f32 = 11.0;
/// Cards never rise into the floating toolbar.
const CARD_MIN_TOP: f32 = 56.0;
const CARD_WIDTH: f32 = 280.0;
const CARD_WIDTH_WIDE: f32 = 340.0;
/// Page width from which the wider cards fit beside the writing.
const WIDE_PAGE: f32 = 1130.0;

fn card_font() -> rune::TextStyle {
    ui_font(13.0, 400.0).lh(19.0)
}

/// The quoted passage, set off by a thin rule in the colour of its highlight.
pub fn passage_quote(quote: &str, lines: usize, key: MarginKey, paper: Paper) -> El {
    let rule = match key {
        MarginKey::Private(_) => paper.yellow_rule,
        MarginKey::Ask(_) => paper.accent.alpha(0.55),
    };
    row()
        .w_full()
        .gap(8.0)
        // Leaves room for the archive button that appears on hover.
        .pr(24.0)
        .child(el().w(2.5).my(2.0).radius(ui::RADIUS_PILL).fill(rule))
        .child(
            text(quote.lines().map(crate::plain_line).collect::<Vec<_>>().join(" "))
                .font(card_font())
                .color(paper.muted)
                .min_w(0.0)
                .grow(1.0)
                .wrap()
                .max_lines(lines),
        )
}

pub fn card_copy(copy: &str, paper: Paper) -> El {
    text(copy.to_string())
        .font(card_font())
        .color(paper.ink)
        .w_full()
        .wrap()
}

struct Card {
    key: MarginKey,
    open: bool,
    unread: bool,
    archivable: bool,
    inner: El,
}

/// The paper every card in the margin is made of.
pub fn card_surface(key: impl Into<String>, width: f32, border: rune::Color, shade: f32, paper: Paper) -> El {
    col()
        .key(key.into())
        .w(width)
        .padding(CARD_PADDING)
        .radius(ui::RADIUS_LG)
        .fill(paper.card)
        .border(1.0, border)
        .shadow(1.0, 4.0, paper.shadow.alpha(shade))
        .instant_entrances()
        .transition(Transition::opacity())
        .transition_motion(
            // Arrives as the page finishes moving aside, not on top of the text.
            Curve::tween(0.18, Easing::EASE_IN_OUT),
            Curve::tween(0.07, Easing::EASE_OUT),
        )
}

pub fn card_width(cx: &Cx<State>) -> f32 {
    let wide = cx.layout_with("page-group", |rect| rect[2] >= WIDE_PAGE).unwrap_or(false);
    if wide { CARD_WIDTH_WIDE } else { CARD_WIDTH }
}

/// How far down the page a card stands whose passage was drawn under this key.
pub fn card_top(cx: &Cx<State>, passage: &str, scale: f32) -> Option<f32> {
    let page = cx.layout_with("page-group", |rect| rect[1])?;
    Some((cx.layout(passage)?[1] - page - CARD_LIFT * scale).max(CARD_MIN_TOP))
}

fn card_shell(state: &State, card: Card, top: f32, width: f32, paper: Paper) -> El {
    let Card { key, open, unread, archivable, inner } = card;
    let hovered = state.assist.hovered_margin == Some(key);
    let border = if open && matches!(key, MarginKey::Ask(_)) {
        paper.accent.alpha(0.45)
    } else if open || hovered {
        paper.ink.alpha(0.16)
    } else {
        paper.ink.alpha(0.09)
    };
    let mut shell = card_surface(card_key(key), width, border, if open { 0.08 } else { 0.04 }, paper)
        .on_hover_change(move |s: &mut State, inside, _tx| {
            if inside {
                s.assist.hovered_margin = Some(key);
            } else if s.assist.hovered_margin == Some(key) {
                s.assist.hovered_margin = None;
            }
        })
        .child(inner);
    if !open {
        shell = shell
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_margin_item(key, tx));
    }
    // Both sit over the corner, so hovering never moves the text.
    if archivable && (hovered || open) {
        shell = shell.child(
            el()
                .key("archive")
                .size(24.0, 24.0)
                .center()
                .radius(ui::RADIUS_SM)
                .hover(paper.ink.alpha(0.07))
                .cursor(Cursor::Pointer)
                .label("Archive")
                .help("Archive")
                .on_press(move |s: &mut State, _tx: &mut Tx| s.archive_margin_item(key))
                .child(icon(&icons::ARCHIVE, 15.0).color(paper.muted))
                .absolute(width - 34.0, 9.0),
        );
    } else if unread && !open {
        shell = shell.child(
            el()
                .key("unread")
                .size(7.0, 7.0)
                .radius(ui::RADIUS_PILL)
                .fill(paper.accent)
                .label("Unread")
                .absolute(width - 25.0, 18.0),
        );
    }
    shell.absolute(0.0, top)
}

fn private_card(state: &State, thread: &[&UserComment], paper: Paper, open: bool) -> Card {
    let first = thread[0];
    let key = MarginKey::Private(first.id);
    let quote = passage_quote(&first.anchor.quote, if open { 3 } else { 2 }, key, paper);
    let mut inner = col().w_full().gap(if open { 12.0 } else { 8.0 }).child(quote);
    if !open {
        if let Some(author) = author(first) {
            inner = inner.child(quiet(author.to_string(), paper));
        }
        inner = inner.child(card_copy(&first.editor.text, paper).max_lines(4));
        if thread.len() > 1 {
            inner = inner.child(quiet(replies_label(thread), paper));
        }
        return Card { key, open, unread: false, archivable: true, inner };
    }

    // A comment that is only just being written: nothing to show but its field.
    let new = thread.len() == 1
        && state.assist.editing_comment == Some(first.id)
        && first.text.trim().is_empty();
    for comment in thread {
        inner = inner.child(if state.assist.editing_comment == Some(comment.id) {
            comment_field(comment, paper, state.spellcheck)
        } else {
            comment_in_thread(comment, paper)
        });
    }
    if state.assist.editing_comment.is_none() {
        inner = inner.child(reply_field(state, first.id, paper));
    }
    Card { key, open, unread: false, archivable: !new, inner }
}

fn author(comment: &UserComment) -> Option<&str> {
    comment.author.as_deref().map(str::trim).filter(|author| !author.is_empty())
}

fn quiet(copy: String, paper: Paper) -> El {
    text(copy).font(ui_font(11.5, 400.0)).color(paper.muted)
}

/// Under a closed card: how much follows, and from whom when only one person replied.
fn replies_label(thread: &[&UserComment]) -> String {
    let replies = &thread[1..];
    let count = if replies.len() == 1 { "1 reply".to_string() } else { format!("{} replies", replies.len()) };
    match author(replies[0]) {
        Some(name) if replies.iter().all(|reply| author(reply) == Some(name)) => format!("{count} from {name}"),
        _ => count,
    }
}

/// One comment in an open thread. Yours can be changed; a reader's words stay as they were.
fn comment_in_thread(comment: &UserComment, paper: Paper) -> El {
    let id = comment.id;
    let mut heading = row()
        .w_full()
        .h(18.0)
        .gap(6.0)
        .center_y()
        .child(
            text(author(comment).unwrap_or("You").to_string())
                .font(ui_font(13.0, 500.0))
                .color(paper.ink)
                .min_w(0.0)
                .truncate(),
        )
        .child(quiet(crate::model::relative_time(Some(comment.created), now_seconds()), paper).grow(1.0));
    if author(comment).is_none() {
        heading = heading.child(
            el()
                .size(22.0, 22.0)
                // Under the archive button.
                .mr(-3.0)
                .center()
                .radius(ui::RADIUS_SM)
                .hover(paper.ink.alpha(0.07))
                .cursor(Cursor::Pointer)
                .label("Edit comment")
                .help("Edit")
                .on_press(move |s: &mut State, tx: &mut Tx| s.edit_comment(id, tx))
                .child(icon(&icons::EDIT, 13.0).color(paper.muted.alpha(0.7))),
        );
    }
    col()
        .key(format!("comment-{id}"))
        .w_full()
        .gap(3.0)
        .child(heading)
        .child(card_copy(&comment.editor.text, paper))
}

fn comment_input(edit: &TextEdit, key: String, label: &str, placeholder: &str, spellcheck: bool, paper: Paper) -> El {
    text_input(edit, card_font())
        .key(key)
        .label(label)
        .placeholder(placeholder, paper.muted.alpha(0.75))
        .return_inserts_newline(true)
        .spellcheck(spellcheck)
        .w_full()
        .color(paper.ink)
        .caret(paper.accent, paper.accent.alpha(0.2))
        .on_focus_change(move |s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
}

/// A comment while it is being written or changed.
fn comment_field(comment: &UserComment, paper: Paper, spellcheck: bool) -> El {
    let id = comment.id;
    let empty = comment.editor.text.trim().is_empty();
    let field = comment_input(&comment.editor, format!("comment-text-{id}"), "Comment", "Add a note…", spellcheck, paper)
        .on_edit_opt(move |s: &mut State| s.private_comment_editor_mut(id))
        .on_input_change(move |s: &mut State, _tx: &mut Tx| s.persist_private_comment(id))
        .on_input_key(move |s: &mut State, ev, tx| {
            if ev.key == Key::Enter && !ev.mods.shift {
                finish_comment(s, tx);
                return true;
            }
            false
        });
    ui::composer_box(field, ui::composer_action(&icons::DONE, "Done", !empty, paper, finish_comment), paper)
}

/// Where the next comment on the passage is written.
fn reply_field(state: &State, id: Uuid, paper: Paper) -> El {
    let reply = state.assist.composer_text(id);
    let send = move |s: &mut State, tx: &mut Tx| {
        s.send_comment_reply(id);
        s.focus_comment_entry(tx, id);
    };
    let field = comment_input(reply, format!("comment-reply-{id}"), "Reply", "Reply…", state.spellcheck, paper)
        .on_edit_opt(move |s: &mut State| Some(s.assist.composer_mut(id)))
        .on_input_key(move |s: &mut State, ev, tx| {
            if ev.key == Key::Enter && !ev.mods.shift && !ev.mods.cmd {
                send(s, tx);
                return true;
            }
            false
        });
    let ready = !reply.text.trim().is_empty();
    ui::composer_box(field, ui::composer_action(&icons::SEND, "Send", ready, paper, send), paper)
}

/// Done with a new comment: close the card and hand the caret back to the writing. Done with a
/// change inside a longer thread: go back to the thread.
fn finish_comment(s: &mut State, tx: &mut Tx) {
    if let Some(id) = s.assist.editing_comment
        && s.thread_ids(id).len() > 1
    {
        s.finish_editing();
        if let Some(MarginKey::Private(open)) = s.open_margin_key() {
            s.focus_comment_entry(tx, open);
        }
        return;
    }
    s.close_margin();
    if let Some(note) = s.notes.get(s.active) {
        tx.focus(format!("body-{}", note.id), false);
    }
}

/// What a closed thread shows: Matilde's latest reply, else her suggestion, else the question.
fn thread_preview(comment: &ReviewComment) -> Option<&str> {
    let messages = comment.messages.as_deref().unwrap_or_default();
    if let Some(reply) = messages.iter().rev().find(|message| message.role == "assistant") {
        return Some(&reply.text);
    }
    if !comment.suggestion.explanation.trim().is_empty() {
        return Some(&comment.suggestion.explanation);
    }
    messages.last().map(|message| message.text.as_str())
}

pub fn matilde_label(paper: Paper) -> El {
    text("Matilde").font(ui_font(13.0, 500.0)).color(paper.ink)
}

fn ask_card(state: &State, comment: &ReviewComment, paper: Paper, open: bool) -> Card {
    let key = MarginKey::Ask(comment.id);
    let inner = if open {
        thread(state, comment, paper)
    } else {
        col()
            .w_full()
            .gap(8.0)
            .child(passage_quote(comment.quote(), 2, key, paper))
            .child(
                card_copy(
                    thread_preview(comment).unwrap_or("Ask about this passage…"),
                    paper,
                )
                .color(if comment.is_unread() { paper.ink } else { paper.muted })
                .max_lines(3),
            )
    };
    Card { key, open, unread: comment.is_unread(), archivable: true, inner }
}

fn thread(state: &State, comment: &ReviewComment, paper: Paper) -> El {
    let key = MarginKey::Ask(comment.id);
    let id = comment.id;
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(passage_quote(comment.quote(), 3, key, paper));
    if !comment.suggestion.explanation.trim().is_empty() {
        body = body.child(card_copy(&comment.suggestion.explanation, paper));
    }
    if comment.rewrite_message_id.is_none()
        && let Some(replacement) = comment.suggestion.replacement.as_deref()
    {
        body = body.child(rewrite_box(replacement, comment.rewrite_applies(), id, paper));
    }

    let messages = comment.messages.as_deref().unwrap_or_default();
    let mut previous_role = "";
    for message in messages {
        if message.role == "assistant" {
            let mut reply = col().w_full().gap(4.0);
            if previous_role != "assistant" {
                reply = reply.child(matilde_label(paper));
            }
            body = body.child(reply.child(card_copy(&message.text, paper)));
            if comment.rewrite_message_id == Some(message.id)
                && let Some(replacement) = message.replacement.as_deref()
            {
                body = body.child(rewrite_box(replacement, comment.rewrite_applies(), id, paper));
            }
        } else {
            body = body.child(
                row().w_full().justify_end().pl(28.0).child(
                    text(message.text.clone())
                        .font(card_font())
                        .color(paper.ink)
                        .min_w(0.0)
                        .wrap()
                        .px(11.0)
                        .py(7.0)
                        .radius(12.0)
                        .fill(paper.accent.alpha(0.09)),
                ),
            );
        }
        previous_role = &message.role;
    }

    let delivery = messages.last().and_then(|message| message.delivery.as_deref());
    let pending = delivery == Some("pending");
    if pending {
        body = body.child(
            col().w_full().gap(4.0).child(matilde_label(paper)).child(
                text("Thinking…").font(card_font()).color(paper.muted),
            ),
        );
    } else if delivery == Some("failed") || comment.reply_error.is_some() {
        body = body.child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .child(
                    text(
                        comment
                            .reply_error
                            .clone()
                            .unwrap_or_else(|| "No reply yet.".to_string()),
                    )
                    .font(ui_font(12.0, 400.0))
                    .color(paper.muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
                )
                .child(ui::link_button("Retry", paper, move |s: &mut State, _tx| {
                    s.retry_reply(id);
                })),
        );
    }

    let composer = state.assist.composer_text(id);
    let field = text_input(composer, card_font())
        .key(format!("ask-composer-{id}"))
        .label("Reply to Matilde")
        .placeholder(
            if messages.is_empty() { "How can I help with this passage?" } else { "Reply…" },
            paper.muted.alpha(0.75),
        )
        .spellcheck(state.spellcheck)
        .w_full()
        .color(paper.ink)
        .caret(paper.accent, paper.accent.alpha(0.2))
        .on_focus_change(move |s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit_opt(move |s: &mut State| Some(s.assist.composer_mut(id)))
        .on_input_key(move |s: &mut State, ev, tx| {
            if ev.key == Key::Enter && !ev.mods.shift && !ev.mods.cmd {
                s.send_reply(id, tx);
                return true;
            }
            false
        });
    let action = if pending {
        ui::composer_action(&icons::STOP_REPLY, "Cancel", true, paper, move |s, _tx| {
            s.cancel_reply(id);
        })
    } else {
        ui::composer_action(
            &icons::SEND,
            "Send",
            !composer.text.trim().is_empty(),
            paper,
            move |s, tx| {
                s.send_reply(id, tx);
            },
        )
    };
    body.child(ui::composer_box(field, action, paper))
}

/// A suggested rewrite where it was offered in the thread, with Accept inside it.
fn rewrite_box(replacement: &str, applies: bool, comment_id: Uuid, paper: Paper) -> El {
    let mut heading = row().w_full().min_h(24.0).center_y().gap(8.0).child(
        text("Suggested rewrite")
            .font(ui_font(12.0, 500.0))
            .color(paper.muted)
            .grow(1.0),
    );
    heading = heading.child(if applies {
        row()
            .h(24.0)
            .px(9.0)
            .gap(4.0)
            .center_y()
            .radius(ui::RADIUS_PILL)
            .fill(paper.bg)
            .border(1.0, paper.ink.alpha(0.12))
            .hover(paper.ink.alpha(0.06))
            .cursor(Cursor::Pointer)
            .label("Accept rewrite")
            .on_press(move |s: &mut State, _tx: &mut Tx| {
                s.accept_rewrite(comment_id);
            })
            .child(icon(&icons::CHECK, 13.0).color(paper.accent))
            .child(text("Accept").font(ui_font(12.0, 500.0)).color(paper.accent))
    } else {
        text("Passage changed")
            .font(ui_font(11.0, 400.0))
            .color(paper.muted)
    });
    let copy = if replacement.is_empty() { "Remove this passage" } else { replacement };
    col()
        .w_full()
        .gap(6.0)
        .px(12.0)
        .py(10.0)
        .radius(ui::RADIUS_MD)
        .fill(paper.ink.alpha(0.045))
        .child(heading)
        .child(card_copy(copy, paper))
}

// ---------------------------------------------------------------------------
// Margin
// ---------------------------------------------------------------------------

/// Where each card goes, given the y of its passage and its height, in passage order. A card sits
/// level with its passage unless the one above is in the way; the open card keeps its place and
/// the ones above it make room instead.
fn stack_cards(anchors: &[f32], heights: &[f32], open: Option<usize>) -> Vec<f32> {
    let mut tops = Vec::with_capacity(anchors.len());
    let mut edge = CARD_MIN_TOP;
    for (anchor, height) in anchors.iter().zip(heights) {
        let top = anchor.max(edge);
        tops.push(top);
        edge = top + height + CARD_GAP;
    }
    let Some(open) = open.filter(|index| *index < tops.len()) else {
        return tops;
    };
    let room_above: f32 = heights[..open].iter().map(|height| height + CARD_GAP).sum();
    tops[open] = anchors[open].max(CARD_MIN_TOP + room_above);
    for index in (0..open).rev() {
        tops[index] = tops[index].min(tops[index + 1] - CARD_GAP - heights[index]);
    }
    for index in open + 1..tops.len() {
        tops[index] = anchors[index].max(tops[index - 1] + heights[index - 1] + CARD_GAP);
    }
    tops
}

/// The right-margin column: private comments and Ask Matilde threads, each beside its passage.
/// Everything is read from the page's own layout, so the cards follow edits, wrapping and window
/// size in the same frame and scroll with the text.
pub fn margin_column(state: &State, cx: &Cx<State>, note_index: usize, paper: Paper) -> El {
    let Some(note) = state.notes.get(note_index) else {
        return el();
    };
    let width = card_width(cx);
    let page_top = cx.layout_with("page-group", |rect| rect[1]).unwrap_or(0.0);

    let items = margin_items(note);
    let lift = CARD_LIFT * state.prefs.scale();
    let mut anchors = Vec::with_capacity(items.len());
    let mut heights = Vec::with_capacity(items.len());
    let mut last_anchor = CARD_MIN_TOP;
    for (key, _) in &items {
        if let Some(rect) = cx.layout(&passage_key(*key)) {
            last_anchor = rect[1] - page_top - lift;
        }
        anchors.push(last_anchor);
        heights.push(cx.layout_size(&card_key(*key)).map_or(110.0, |size| size[1]));
    }
    let open_key = state.open_margin_key();
    let open = items
        .iter()
        .position(|(key, _)| open_key == Some(*key));
    let tops = stack_cards(&anchors, &heights, open);
    let bottom = tops
        .iter()
        .zip(&heights)
        .map(|(top, height)| top + height)
        .fold(0.0, f32::max);

    // The column itself never fades, otherwise the cards inside inherit a slow half-opacity.
    let mut column = ui::floating(el())
        .key("margin-column")
        .w(width)
        .min_w(width)
        .h(bottom + 96.0);
    for ((key, item), top) in items.into_iter().zip(tops) {
        let is_open = open_key == Some(key);
        let card = match item {
            MarginItem::Private(thread) => private_card(state, &thread, paper, is_open),
            MarginItem::Ask(comment) => ask_card(state, comment, paper, is_open),
        };
        column = column.child(card_shell(state, card, top, width, paper));
    }
    column
}

/// Deterministic sample comments for headless scenes: one Ask Matilde thread and one
/// private note where the legacy sample notes carry comments.
pub fn seed_sample_comments(notes: &mut [Note]) {
    let mut next = 1u128;
    for note in notes.iter_mut() {
        let body = note.body.text.clone();
        let mut review_comments = Vec::new();
        let legacy_comments = note.comments.clone();
        for legacy in &legacy_comments {
            let located = body.find(&legacy.quote).map(|position| {
                (position, legacy.quote.len())
            }).or_else(|| {
                body.find("yellow U-Bahn trains")
                    .map(|position| (position, "yellow U-Bahn trains".len()))
            });
            let Some((position, length)) = located else {
                continue;
            };
            let range = position..(position + length);
            let (quote, prefix, suffix) = context_of(range.clone(), &body);
            let text = legacy
                .messages
                .last()
                .map(|(_, text)| text.clone())
                .unwrap_or_default();
            let created = 1_780_000_000.0;
            if legacy.is_matilde {
                let suggestion = ReviewSuggestion {
                    quote,
                    prefix,
                    suffix,
                    explanation: text,
                    replacement: None,
                };
                let mut comment = ReviewComment::new(suggestion, range.start, range.len());
                comment.apply_range(range, &body);
                comment.reviewed_quote = Some(comment.quote().to_string());
                comment.id = Uuid::from_u128(next);
                next += 1;
                review_comments.push(comment);
            } else {
                note.private_comments.push(UserComment {
                    id: Uuid::from_u128(next),
                    draft_id: String::new(),
                    text: text.clone(),
                    anchor: CommentAnchor {
                        location: range.start,
                        length: range.len(),
                        quote,
                        prefix,
                        suffix,
                    },
                    created,
                    modified: created,
                    author: None,
                    archived: false,
                    editor: TextEdit::new(text).with_return_inserts_newline(true),
                });
                next += 1;
            }
        }
        if !review_comments.is_empty() {
            let input = ReviewInput {
                title: note.title.text.clone(),
                goal: note.goal.text.clone(),
                body: body.clone(),
            };
            note.reviews.push(WritingReview {
                id: Uuid::from_u128(next),
                draft_id: String::new(),
                created: 1_780_000_000.0,
                model: "claude-sonnet-4".to_string(),
                revision: WritingReview::revision(&input),
                stale: false,
                comments: review_comments,
                source: Some(input),
            });
            next += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assist::{ReviewComment, ReviewSuggestion, WritingReview};
    use crate::model::State;
    use crate::workspace::Workspace;
    use rune::TextEdit;
    use tempfile::tempdir;

    fn anchor_for(body: &str, needle: &str) -> CommentAnchor {
        let start = body.find(needle).expect("needle in body");
        let range = start..(start + needle.len());
        let (quote, prefix, suffix) = context_of(range.clone(), body);
        CommentAnchor {
            location: start,
            length: needle.len(),
            quote,
            prefix,
            suffix,
        }
    }

    fn anchor_text(anchor: &CommentAnchor, body: &str) -> String {
        body[anchor.range()].to_string()
    }

    #[test]
    fn anchor_tracks_edits_before_inside_partial_and_full_delete_and_undo() {
        let original = "The quick brown fox jumps over the lazy dog.";
        let anchor = anchor_for(original, "brown fox");
        let at = original.find("brown fox").unwrap();

        // Edit before shifts the passage.
        let inserted_before = format!("Very {original}");
        let edit = TextEditDelta::between(original, &inserted_before);
        let moved = track(&anchor, &edit, &inserted_before);
        assert_eq!(anchor_text(&moved, &inserted_before), "brown fox");
        assert_eq!(moved.location, at + 5);

        // Typing inside grows the passage.
        let grown_text = original.replace("brown fox", "brown sleepy fox");
        let edit = TextEditDelta::between(original, &grown_text);
        let grown = track(&anchor, &edit, &grown_text);
        assert_eq!(anchor_text(&grown, &grown_text), "brown sleepy fox");

        // Deleting part of the passage shrinks it to what remains.
        let shrunken_text = original.replace("brown fox", "brown");
        let edit = TextEditDelta::between(original, &shrunken_text);
        let shrunken = track(&anchor, &edit, &shrunken_text);
        assert_eq!(anchor_text(&shrunken, &shrunken_text).trim(), "brown");
        let prefix_deleted = original.replace("brown fox", "fox");
        let edit = TextEditDelta::between(original, &prefix_deleted);
        let shrunk = track(&anchor, &edit, &prefix_deleted);
        assert_eq!(anchor_text(&shrunk, &prefix_deleted), "fox");

        // Replacing exactly the passage keeps the comment on the new text.
        let replaced_text = original.replace("brown fox", "red fox");
        let edit = TextEditDelta::between(original, &replaced_text);
        let replaced = track(&anchor, &edit, &replaced_text);
        assert_eq!(anchor_text(&replaced, &replaced_text), "red fox");

        // Deleting the whole passage detaches it, keeping the quote.
        let deleted_text = original.replace("brown fox", "");
        let edit = TextEditDelta::between(original, &deleted_text);
        let detached = track(&anchor, &edit, &deleted_text);
        assert_eq!(detached.length, 0);
        assert_eq!(detached.quote, "brown fox");

        // Undo restores the passage and the anchor.
        let undo = TextEditDelta::between(&deleted_text, original);
        let restored = track(&detached, &undo, original);
        assert_eq!(anchor_text(&restored, original), "brown fox");
        assert_eq!(restored.location, at);
    }

    #[test]
    fn unicode_and_emoji_anchors_never_split_characters() {
        let body = "Café ☕ naïve 🎉 closing words";
        let anchor = anchor_for(body, "naïve 🎉");
        let inserted = format!("🌟 {body}");
        let edit = TextEditDelta::between(body, &inserted);
        let moved = track(&anchor, &edit, &inserted);
        assert_eq!(anchor_text(&moved, &inserted), "naïve 🎉");
        assert!(inserted.is_char_boundary(moved.location));
        assert!(inserted.is_char_boundary(moved.location + moved.length));

        let changed = body.replace("naïve 🎉", "naïve ✨");
        let edit = TextEditDelta::between(body, &changed);
        let updated = track(&anchor, &edit, &changed);
        assert_eq!(anchor_text(&updated, &changed), "naïve ✨");
    }

    #[test]
    fn relocate_uses_context_quote_and_prefix_suffix_fallbacks() {
        let body = "One marker here. Two marker here. Three marker here.";
        let second = body.match_indices("marker").nth(1).unwrap().0;
        let range = second..(second + "marker".len());
        let (quote, prefix, suffix) = context_of(range.clone(), body);
        let anchor = CommentAnchor {
            location: 0,
            length: 6,
            quote,
            prefix,
            suffix,
        };
        assert_eq!(relocate(&anchor, body), Some(range.clone()));
        assert_eq!(strict_match(&anchor, body), Some(range));

        // A unique quote finds its new position even when the saved range is stale.
        let unique_body = "Alpha needle omega";
        let mut unique = anchor_for(unique_body, "needle");
        unique.location = 0;
        let shifted = "Prefix Alpha needle omega";
        assert_eq!(relocate(&unique, shifted), Some(13..19));

        // Edited passage between unique prefix and suffix still re-anchors.
        let mut edited = anchor_for("aaa START HERE middle words END HERE bbb", "middle words");
        edited.prefix = "START HERE ".to_string();
        edited.suffix = " END HERE".to_string();
        let target = "aaa START HERE changed words END HERE bbb";
        assert_eq!(relocate(&edited, target), Some(15..28));

        // Strict match needs both context sides intact.
        let broken = "aaa START HERE middle words changed END HERE bbb";
        assert_eq!(strict_match(&edited, broken), None);
    }

    #[test]
    fn text_delta_between_respects_character_boundaries() {
        let old = "a😀b";
        let new = "a😁b";
        let edit = TextEditDelta::between(old, new);
        assert_eq!(edit.range, 1..5);
        assert_eq!(edit.inserted_len, 4);
        assert_eq!(edit.delta(), 0);
        assert!(old.is_char_boundary(edit.range.start));
        assert!(old.is_char_boundary(edit.range.end));
        assert!(new.is_char_boundary(edit.range.start));
        let same = TextEditDelta::between(old, old);
        assert_eq!(same.range, 6..6);
        assert_eq!(same.inserted_len, 0);
    }

    #[test]
    fn paragraph_and_selection_helpers_trim_and_handle_empty_lines() {
        let body = "First paragraph line\ncontinues here\n\n  Second paragraph  \n\nThird";
        let first = selection_or_paragraph(body, 3, 3).unwrap();
        assert_eq!(&body[first], "First paragraph line\ncontinues here");
        let blank = body.find("\n\n").unwrap() + 1;
        assert_eq!(selection_or_paragraph(body, blank, blank), None);
        let second = selection_or_paragraph(body, body.find("Second").unwrap(), body.find("Second").unwrap()).unwrap();
        assert_eq!(&body[second], "Second paragraph");
        let selected = selection_or_paragraph(body, 2, 8).unwrap();
        assert_eq!(&body[selected], "rst pa");
    }

    #[test]
    fn sqlite_user_comments_round_trip_archive_delete_and_copy() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let source = workspace.create("Source", "", "", "Hello brave world").unwrap();
        let anchor = anchor_for("Hello brave world", "brave world");
        let mut comment = UserComment::new(&source.id, anchor);
        comment.text = "A note on the brave world 🎉".into();
        comment.author = Some("Claude".into());
        let empty = {
            let mut c = UserComment::new(&source.id, anchor_for("Hello brave world", "Hello"));
            c.text = "   ".into();
            c
        };
        workspace
            .save_user_comments(&[comment.clone(), empty.clone()], "Hello brave world")
            .unwrap();
        let loaded = workspace.user_comments(&source.id, "Hello brave world").unwrap();
        assert_eq!(loaded.len(), 2);
        let loaded_comment = loaded.iter().find(|c| c.id == comment.id).unwrap();
        assert_eq!(loaded_comment.text, comment.text);
        assert_eq!(loaded_comment.anchor.quote, "brave world");
        assert_eq!(loaded_comment.author.as_deref(), Some("Claude"));

        workspace.archive_user_comment(&comment.id).unwrap();
        assert!(workspace.user_comments(&source.id, "Hello brave world").unwrap().iter().all(|c| c.id != comment.id));
        let archived = workspace.archived_user_comments(&source.id, "Hello brave world").unwrap();
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].id, comment.id);

        // Branch copies skip empty and archived notes, keep author, and get fresh ids.
        let branch = workspace.branch(&source, "Hello brave world").unwrap();
        let copies = workspace.user_comments(&branch.id, "Hello brave world").unwrap();
        assert!(copies.is_empty());

        // With an active non-empty comment, copying relocates it to the branch text.
        workspace.delete_user_comment(&empty.id).unwrap();
        let mut active = comment.clone();
        active.id = Uuid::new_v4();
        active.draft_id = source.id.clone();
        active.text = "Keep this passage".into();
        workspace.save_user_comments(&[active.clone()], "Hello brave world").unwrap();
        let branch2 = workspace.branch(&source, "Hello brave world").unwrap();
        let copies = workspace.user_comments(&branch2.id, "Hello brave world").unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].text, "Keep this passage");
        assert_eq!(copies[0].anchor.quote, "brave world");
        assert_ne!(copies[0].id, active.id);

        workspace.delete_user_comment(&active.id).unwrap();
        assert!(workspace.user_comments(&source.id, "Hello brave world").unwrap().is_empty());
    }

    #[test]
    fn state_adds_edits_tracks_and_persists_private_comments() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let draft = workspace
            .create("Draft", "", "", "Alpha beta gamma")
            .unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.open_note(0);
        assert_eq!(state.notes[0].draft_id, draft.id);
        state.notes[0].body.set_selection(6, 10); // "beta"
        let id = state.add_private_comment_at_cursor().unwrap();
        assert_eq!(state.notes[0].private_comments.len(), 1);
        state.notes[0].private_comments[0].editor =
            TextEdit::new("keep beta").with_return_inserts_newline(true);
        state.persist_private_comment(id);

        // Editing before the passage shifts its anchor and persists it.
        state.notes[0].body = TextEdit::new("Very Alpha beta gamma").with_return_inserts_newline(true);
        state.observe_edits_at(1.0);
        let comment = state.notes[0].private_comments[0].clone();
        assert_eq!(&state.notes[0].body.text[comment.anchor.range()], "beta");
        assert_eq!(comment.anchor.location, 11);

        // Reopening the workspace loads the comment from SQLite, never from Markdown.
        assert!(state.flush_active());
        let workspace = state.workspace.take().unwrap();
        drop(state);
        assert_eq!(workspace.read(&workspace.draft(&draft.id).unwrap().unwrap()).unwrap(), "Very Alpha beta gamma");
        let reloaded = State::loaded(workspace).unwrap();
        assert_eq!(reloaded.notes[0].private_comments.len(), 1);
        assert_eq!(reloaded.notes[0].private_comments[0].text, "keep beta");
        assert_eq!(reloaded.notes[0].private_comments[0].anchor.quote, "beta");
    }

    #[test]
    fn comments_on_one_passage_are_a_thread_you_can_add_to() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let body = "Alpha beta gamma";
        let draft = workspace.create("Draft", "", "", body).unwrap();
        let mut from_reader = UserComment::new(&draft.id, anchor_for(body, "beta"));
        from_reader.text = "Is this the right word?".into();
        from_reader.author = Some("Anna".into());
        // Written on a device whose clock runs ahead.
        from_reader.created += 60.0;
        workspace.save_user_comments(&[from_reader.clone()], body).unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.open_note(0);

        // Commenting on the passage again opens the thread instead of the reader's text.
        let id = state.add_private_comment_range(6..10).unwrap();
        assert_eq!(id, from_reader.id);
        assert_eq!(state.assist.editing_comment, None);
        assert!(state.send_comment_reply(id).is_none(), "an empty reply is not sent");
        *state.assist.composer_mut(id) = TextEdit::new(" It is for now. ");
        state.send_comment_reply(id).unwrap();
        // What is typed when the card closes is kept too.
        *state.assist.composer_mut(id) = TextEdit::new("Changed my mind.");
        state.close_margin();

        let items = margin_items(&state.notes[0]);
        assert_eq!(items.len(), 1, "one card for the passage");
        let MarginItem::Private(thread) = &items[0].1 else { panic!("a private thread") };
        let words: Vec<_> = thread.iter().map(|comment| (author(comment), comment.text.as_str())).collect();
        assert_eq!(
            words,
            [(Some("Anna"), "Is this the right word?"), (None, "It is for now."), (None, "Changed my mind.")]
        );
        assert_eq!(replies_label(thread), "2 replies");

        // The thread moves with its passage and is there again after a restart.
        state.notes[0].body = TextEdit::new("Very Alpha beta gamma").with_return_inserts_newline(true);
        state.observe_edits_at(1.0);
        assert_eq!(margin_items(&state.notes[0]).len(), 1);
        assert!(state.flush_active());
        let workspace = state.workspace.take().unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.open_note(0);
        assert_eq!(margin_items(&state.notes[0]).len(), 1);

        // Archiving puts the whole conversation away.
        state.archive_margin_item(MarginKey::Private(id));
        assert!(margin_items(&state.notes[0]).is_empty());
        assert_eq!(state.notes[0].archived_comments.len(), 3);
        let workspace = state.workspace.as_ref().unwrap();
        assert_eq!(workspace.archived_user_comments(&draft.id, "Very Alpha beta gamma").unwrap().len(), 3);
    }

    #[test]
    fn emptying_your_own_comment_takes_it_out_of_the_thread() {
        let mut state = State::default();
        let first = state.notes[0].private_comments[0].id;
        let mut tx = Tx::default();
        state.open_margin_item(MarginKey::Private(first), &mut tx);
        *state.assist.composer_mut(first) = TextEdit::new("And one more thing");
        let second = state.send_comment_reply(first).unwrap();
        state.edit_comment(first, &mut tx);
        *state.private_comment_editor_mut(first).unwrap() = TextEdit::new("  ");
        finish_comment(&mut state, &mut tx);
        assert_eq!(state.open_margin_key(), Some(MarginKey::Private(second)));
        assert_eq!(state.notes[0].private_comments.len(), 1);

        state.edit_comment(second, &mut tx);
        *state.private_comment_editor_mut(second).unwrap() = TextEdit::new("");
        finish_comment(&mut state, &mut tx);
        assert!(state.notes[0].private_comments.is_empty());
        assert_eq!(state.open_margin_key(), None);
    }

    #[test]
    fn margin_items_unify_private_and_ask_threads_in_passage_order() {
        let mut state = State::default();
        let note = &state.notes[0];
        let items = margin_items(note);
        assert_eq!(items.len(), 2);
        assert!(items.iter().any(|(key, _)| matches!(key, MarginKey::Private(_))));
        assert!(items.iter().any(|(key, _)| matches!(key, MarginKey::Ask(_))));
        assert!(items.windows(2).all(|pair| pair[0].1.location() <= pair[1].1.location()));
        assert!(has_margin_items(&state, 0));
        // Archiving removes a card from the margin but keeps the row in SQLite-compatible history.
        let private_id = note.private_comments[0].id;
        state.archive_margin_item(MarginKey::Private(private_id));
        assert_eq!(state.notes[0].private_comments.len(), 0);
        assert_eq!(state.notes[0].archived_comments.len(), 1);
    }

    #[test]
    fn review_anchor_tracking_marks_removed_and_restores_on_undo() {
        let input = ReviewInput {
            title: "T".into(),
            goal: "G".into(),
            body: "Keep this sentence intact.".into(),
        };
        let suggestion = ReviewSuggestion {
            quote: "this sentence".into(),
            prefix: "Keep ".into(),
            suffix: " intact.".into(),
            explanation: "Tighten".into(),
            replacement: Some("that phrase".into()),
        };
        let mut review = WritingReview::make("d", &input, "m", &[suggestion]).unwrap();
        let deleted = "Keep  intact.";
        let edit = TextEditDelta::between(&input.body, deleted);
        let next = ReviewInput { body: deleted.into(), ..input.clone() };
        assert!(review.track_with_edit(&next, &edit));
        assert_eq!(review.comments[0].status, "removed");
        assert_eq!(review.comments[0].length, 0);
        let undo = TextEditDelta::between(deleted, &input.body);
        assert!(review.track_with_edit(&input, &undo));
        assert_eq!(review.comments[0].status, "open");
        assert_eq!(review.comments[0].quote(), "this sentence");
    }

    #[test]
    fn comments_anchor_stays_bound_to_its_own_draft() {
        let mut default_state = State::default();
        let note = default_state.notes.remove(0);
        let review = current_review(&note).unwrap().clone();
        assert_eq!(review.comments.len(), 1);
        assert!(review.comments[0].matches(&note.body.text));
        let comment = ReviewComment::new(
            ReviewSuggestion {
                quote: "lanterns".into(),
                prefix: "warm ".into(),
                suffix: " cutting".into(),
                explanation: "Image".into(),
                replacement: None,
            },
            note.body.text.find("lanterns").unwrap(),
            "lanterns".len(),
        );
        assert!(!comment.matches("unrelated body"));
        assert!(note.private_comments.iter().all(|c| c.draft_id.is_empty()));
    }
    #[test]
    fn external_edits_re_anchor_comments_from_saved_source() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let draft = workspace.create("Draft", "", "", "Alpha beta gamma").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.open_note(0);
        let beta = state.notes[0].body.text.find("beta").unwrap();
        let id = state.add_private_comment_range(beta..(beta + 4)).unwrap();
        state.notes[0].private_comments[0].editor =
            TextEdit::new("note").with_return_inserts_newline(true);
        state.persist_private_comment(id);
        state.flush_active();
        // An external edit shifts the passage; the clean note reloads and re-anchors.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(root.path().join("Draft.md"), "Very Alpha beta gamma").unwrap();
        assert!(state.check_external_changes());
        let comment = &state.notes[0].private_comments[0];
        assert_eq!(&state.notes[0].body.text[comment.anchor.range()], "beta");
        assert_eq!(comment.anchor.location, 11);
        let workspace = state.workspace.as_ref().unwrap();
        assert_eq!(workspace.user_comments(&draft.id, "Very Alpha beta gamma").unwrap()[0].anchor.location, 11);
    }

    #[test]
    fn cards_sit_at_their_passage_and_make_room_for_the_open_one() {
        // Far apart: each card is level with its passage.
        assert_eq!(stack_cards(&[100.0, 400.0], &[80.0, 80.0], None), [100.0, 400.0]);
        // Close together: the second moves down.
        assert_eq!(stack_cards(&[100.0, 120.0], &[80.0, 80.0], None), [100.0, 192.0]);
        // Opening the second keeps it level and lifts the first.
        assert_eq!(stack_cards(&[300.0, 320.0], &[80.0, 80.0], Some(1)), [228.0, 320.0]);
        // Near the top there is no room above, so nothing overlaps or leaves the page.
        assert_eq!(stack_cards(&[60.0, 70.0], &[80.0, 80.0], Some(1)), [56.0, 148.0]);
    }
}
