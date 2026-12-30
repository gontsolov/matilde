//! Links between notes. Typing [[ offers the other notes; choosing one writes its title as an
//! ordinary relative Markdown link, [Title](Folder/Title.md), so the file stays readable in any
//! other app. The page shows only the words, underlined in the paper's brown.
//!
//! Links follow a note when it is renamed or moved. Those that cannot be rewritten (a note changed
//! elsewhere) still find it through the old path, which is remembered on this device. A note in the
//! Trash leaves its words behind, faded.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

use rune::{
    Align, Color, Cursor, Cx, El, Key, KeyEvent, PointerEvent, Side, Span, TextEdit, TextHighlight, Tx, WakeKey, col,
    el, row, text,
};

use crate::exchange::percent_decode;
use crate::finished;
use crate::links::{self, LinkSpan};
use crate::markdown::StyledMarkdown;
use crate::model::{Note, Screen, State, note_title_label};
use crate::pane::Pane;
use crate::theme::{Paper, serif, ui_font};
use crate::ui;
use crate::workspace::Workspace;

pub const MENU_TITLE: &str = "Link to Note\u{2026}";
pub const BACK: &str = "Back to Previous Note";
pub const GONE: &str = "That note isn\u{2019}t here anymore.";
const OPEN_HINT: &str = if cfg!(target_os = "macos") { "⌘ click to open" } else { "Ctrl click to open" };
const STORED: &str = "was:";
const WAKE: WakeKey = WakeKey::new(29);
/// The pointer rests on a link this long before its card shows.
const REST: f64 = 0.35;
const SHOWN: usize = 7;
const RECENT: usize = 6;
const MENU_WIDTH: f32 = 292.0;
const CARD_WIDTH: f32 = 292.0;
const BACK_LIMIT: usize = 20;

// MARK: Addresses

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The name a note's file gives it.
fn stem(path: &str) -> &str {
    let name = file_name(path);
    name.len().checked_sub(3).and_then(|at| name.get(..at)).unwrap_or(name)
}

/// The workspace path a link's destination points at, seen from folder. None for anything that is
/// not a note of this workspace.
pub fn target(url: &str, folder: &str) -> Option<String> {
    let url = url.split('#').next().unwrap_or("");
    if url.is_empty() || url.starts_with('/') || url.contains(':') {
        return None;
    }
    let decoded = percent_decode(url)?;
    if !decoded.to_ascii_lowercase().ends_with(".md") {
        return None;
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// How a note in from_folder writes the way to path.
pub fn address(from_folder: &str, path: &str) -> String {
    let from: Vec<&str> = from_folder.split('/').filter(|part| !part.is_empty()).collect();
    let to: Vec<&str> = path.split('/').collect();
    let shared = from.iter().zip(&to[..to.len() - 1]).take_while(|(a, b)| a == b).count();
    let mut plain = "../".repeat(from.len() - shared);
    plain.push_str(&to[shared..].join("/"));
    let mut out = String::with_capacity(plain.len());
    for c in plain.chars() {
        // Letters of every language stay readable in the file.
        if c.is_ascii_control() || " %()<>\"#?\\[]*|:".contains(c) || c == '\u{60}' {
            out.push_str(&format!("%{:02X}", c as u32));
        } else if c.is_whitespace() {
            let mut bytes = [0u8; 4];
            for byte in c.encode_utf8(&mut bytes).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn note_links_in(text: &str) -> Vec<LinkSpan> {
    // Nearly every note has none, and the view asks each frame.
    if !text.contains("](") || !contains_md(text) {
        return Vec::new();
    }
    links::links_in(text).into_iter().filter(|link| !link.bare && target(&link.url, "a/a/a/a/a/a/a/a").is_some()).collect()
}

fn contains_md(text: &str) -> bool {
    text.contains(".md") || text.contains(".MD") || text.contains(".Md")
}

/// The writing with each link to a note reduced to its words, and where every kept piece came
/// from: (start in the result, start in the original).
pub fn words_only(text: &str) -> (String, Vec<(usize, usize)>) {
    let mut out = String::with_capacity(text.len());
    let mut pieces = Vec::new();
    let mut at = 0;
    for link in note_links_in(text) {
        pieces.push((out.len(), at));
        out.push_str(&text[at..link.range.start]);
        pieces.push((out.len(), link.clickable.start));
        out.push_str(&text[link.clickable]);
        at = link.range.end;
    }
    pieces.push((out.len(), at));
    out.push_str(&text[at..]);
    (out, pieces)
}

/// Where a passage of the words-only writing stands in the original.
pub fn original_range(pieces: &[(usize, usize)], range: Range<usize>) -> Range<usize> {
    let from = |at: usize| {
        pieces.iter().rev().find(|(start, _)| *start <= at).map_or(at, |(start, origin)| origin + at - start)
    };
    // The end belongs to the last character inside.
    from(range.start)..from(range.end.saturating_sub(1)) + 1
}

// MARK: State

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    pub old: String,
    pub new: String,
}

struct Hover {
    note: usize,
    link: usize,
    label: usize,
    y: f32,
    since: f64,
    shown: bool,
}

/// Words that were selected when the menu was opened: they become the link.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Words {
    note: usize,
    start: usize,
    text: String,
}

#[derive(Default)]
struct Known {
    revision: u64,
    len: usize,
    folder: String,
    targets: Vec<String>,
}

#[derive(Default)]
pub struct NoteLinks {
    selection: usize,
    last: Option<Range<usize>>,
    dismissed_at: Option<usize>,
    words: Option<Words>,
    /// Paths notes had before, by lowercase, and the draft that had it.
    was: HashMap<String, String>,
    back: Vec<usize>,
    moved: Vec<Moved>,
    hover: Option<Hover>,
    known: RefCell<HashMap<usize, Known>>,
    /// The note whose whole list of mentions is open.
    all_mentions: Option<usize>,
}

impl NoteLinks {
    pub fn load(&mut self, workspace: &Workspace) {
        if let Ok(stored) = workspace.states_starting_with(STORED) {
            self.was = stored.into_iter().filter(|(_, draft)| !draft.is_empty()).collect();
        }
    }
}

/// A note's path; the notes of a scene have none of their own.
fn path_of(note: &Note) -> Cow<'_, str> {
    if !note.path.is_empty() {
        return Cow::Borrowed(&note.path);
    }
    let name = note_title_label(&note.title.text);
    Cow::Owned(if note.folder.is_empty() { format!("{name}.md") } else { format!("{}/{name}.md", note.folder) })
}

impl State {
    /// The note a workspace path means now.
    pub fn note_at_path(&self, path: &str) -> Option<usize> {
        if let Some(index) = self.notes.iter().position(|note| path_of(note) == path) {
            return Some(index);
        }
        if let Some(index) = self.notes.iter().position(|note| path_of(note).eq_ignore_ascii_case(path)) {
            return Some(index);
        }
        if let Some(draft) = self.note_links.was.get(&path.to_lowercase()) {
            return self.notes.iter().position(|note| &note.draft_id == draft);
        }
        // Moved by hand: the only note of that name.
        let mut same = (0..self.notes.len())
            .filter(|&index| file_name(&path_of(&self.notes[index])).eq_ignore_ascii_case(file_name(path)));
        same.next().filter(|_| same.next().is_none())
    }

    fn linked_note(&self, url: &str, folder: &str) -> Option<usize> {
        self.note_at_path(&target(url, folder)?)
    }

    fn links_to_path(&self, path: &str) -> bool {
        self.notes.iter().any(|note| {
            note_links_in(&note.body.text)
                .iter()
                .any(|link| target(&link.url, &note.folder).is_some_and(|target| target.eq_ignore_ascii_case(path)))
        })
    }

    /// Remember which note a path belonged to, for links that still say it.
    pub fn remember_path(&mut self, path: &str, draft_id: &str) {
        if path.is_empty() || draft_id.is_empty() {
            return;
        }
        let key = path.to_lowercase();
        if self.note_links.was.get(&key).is_some_and(|draft| draft == draft_id) {
            return;
        }
        self.note_links.was.insert(key.clone(), draft_id.to_string());
        if self.links_to_path(path)
            && let Some(workspace) = &self.workspace
        {
            let _ = workspace.set_state(&format!("{STORED}{key}"), draft_id);
        }
    }

    /// Where every note is, before something may move them.
    pub fn note_paths(&self) -> HashMap<String, String> {
        self.notes
            .iter()
            .filter(|note| !note.draft_id.is_empty())
            .map(|note| (note.draft_id.clone(), note.path.clone()))
            .collect()
    }

    /// Notes that are somewhere else than before. With follow, the links to them are rewritten
    /// once the writer is done with the title; without, the change came from elsewhere and only
    /// the old path is remembered.
    pub fn notes_moved(&mut self, before: &HashMap<String, String>, follow: bool) {
        let moved: Vec<(String, Moved)> = self
            .notes
            .iter()
            .filter_map(|note| {
                let old = before.get(&note.draft_id)?;
                (old != &note.path).then(|| {
                    (note.draft_id.clone(), Moved { old: old.clone(), new: note.path.clone() })
                })
            })
            .collect();
        for (draft, change) in moved {
            self.remember_path(&change.old, &draft);
            if !follow {
                continue;
            }
            let pending = &mut self.note_links.moved;
            match pending.iter_mut().find(|earlier| earlier.new == change.old) {
                Some(earlier) => earlier.new = change.new,
                None => pending.push(change),
            }
            pending.retain(|change| change.old != change.new);
        }
    }

    /// Point the links of every note at the notes that were renamed or moved. While a title is
    /// being written it waits, unless forced.
    pub fn settle_links(&mut self, force: bool) -> bool {
        if self.note_links.moved.is_empty() {
            return false;
        }
        let naming = self.screen == Screen::Editor
            && self.notes.get(self.active).is_some_and(|note| note.title.focused);
        if naming && !force {
            return false;
        }
        let moved = std::mem::take(&mut self.note_links.moved);
        let drafts: Vec<usize> = self.notes.iter().map(|note| note.id).collect();
        let mut changed = false;
        for id in drafts {
            if let Some(index) = self.notes.iter().position(|note| note.id == id) {
                changed |= self.relink_note(index, &moved);
            }
        }
        changed
    }

    pub fn relink_note(&mut self, index: usize, moved: &[Moved]) -> bool {
        let note = &self.notes[index];
        let old_folder = moved
            .iter()
            .find(|change| change.new == note.path)
            .map_or(note.folder.clone(), |change| folder_of(&change.old).to_string());
        let folder = note.folder.clone();
        let draft_id = note.draft_id.clone();
        if self.comparison.as_ref().is_some_and(|comparison| !draft_id.is_empty() && comparison.draft_id == draft_id) {
            let Some(comparison) = self.comparison.as_ref() else { return false };
            let edits = self.relinks(&comparison.body.text, &old_folder, &folder, moved);
            if edits.is_empty() || comparison.body.is_composing() {
                return false;
            }
            if let Some(comparison) = self.comparison.as_mut() {
                comparison.folder = folder;
                replace_all(&mut comparison.body, &edits);
            }
            self.flush_comparison();
            return true;
        }
        let edits = self.relinks(&note.body.text, &old_folder, &folder, moved);
        if edits.is_empty() || note.body.is_composing() {
            return false;
        }
        if self.relink_elsewhere(&draft_id, moved) {
            return false;
        }
        self.write_relinked(index, &edits);
        true
    }

    /// What has to change in a text whose note was in old_folder and is in folder now.
    fn relinks(&self, text: &str, old_folder: &str, folder: &str, moved: &[Moved]) -> Vec<(Range<usize>, String)> {
        let mut edits = Vec::new();
        for link in note_links_in(text) {
            let Some(path) = target(&link.url, old_folder) else { continue };
            let label = links::unescape_label(&text[link.clickable.clone()]);
            let change = moved.iter().find(|change| change.old.eq_ignore_ascii_case(&path));
            let (to, label) = match change {
                // The words follow only when they were the note's name.
                Some(change) if label == stem(&change.old) => (change.new.clone(), stem(&change.new).to_string()),
                Some(change) => (change.new.clone(), label),
                None => {
                    let Some(to) = self.note_at_path(&path).map(|index| path_of(&self.notes[index]).into_owned()) else {
                        continue;
                    };
                    if old_folder == folder && !moved.iter().any(|change| change.new == to) {
                        continue;
                    }
                    (to, label)
                }
            };
            let fresh = links::markdown(&label, &address(folder, &to));
            if text[link.range.clone()] != fresh {
                edits.push((link.range, fresh));
            }
        }
        edits
    }

    /// The note this one was opened from, if it is still here.
    fn back_index(&self) -> Option<usize> {
        let here = (self.screen == Screen::Editor).then(|| self.notes.get(self.active).map(|note| note.id)).flatten();
        self.note_links
            .back
            .iter()
            .rev()
            .filter(|id| Some(**id) != here)
            .find_map(|id| self.notes.iter().position(|note| note.id == *id))
    }

    pub fn can_go_back(&self) -> bool {
        self.back_index().is_some()
    }
}

/// Replace the ranges of a text, keeping the caret or selection on the same words.
pub fn replace_all(edit: &mut TextEdit, edits: &[(Range<usize>, String)]) {
    let (anchor, focus) = edit.range();
    let shift = |at: usize| {
        let mut moved = at as isize;
        for (range, fresh) in edits {
            if at >= range.end {
                moved += fresh.len() as isize - range.len() as isize;
            } else if at > range.start {
                moved += fresh.len().min(at - range.start) as isize - (at - range.start) as isize;
            }
        }
        moved.max(0) as usize
    };
    let (anchor, focus) = (shift(anchor), shift(focus));
    for (range, fresh) in edits.iter().rev() {
        edit.set_selection(range.start, range.end);
        edit.insert(fresh);
    }
    let on_character = |edit: &TextEdit, mut at: usize| {
        at = at.min(edit.text.len());
        while !edit.text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let (anchor, focus) = (on_character(edit, anchor), on_character(edit, focus));
    edit.set_selection(anchor, focus);
}

// MARK: Opening

/// Open the note a link of the page leads to. False when the link leads somewhere else.
pub fn open(s: &mut State, pane: Pane, url: &str, tx: &mut Tx) -> bool {
    let folder = match pane {
        Pane::Main => s.notes.get(s.active).map(|note| note.folder.clone()),
        Pane::Comparison => s.comparison.as_ref().map(|comparison| comparison.folder.clone()),
    }
    .unwrap_or_default();
    let Some(path) = target(url, &folder) else { return false };
    match s.note_at_path(&path) {
        Some(index) => follow(s, index, tx),
        None => s.set_notice(GONE),
    }
    true
}

/// Open a note and remember the one it was opened from.
fn follow(s: &mut State, index: usize, tx: &mut Tx) {
    s.note_links.hover = None;
    let from = s.notes.get(s.active).map(|note| note.id);
    let to = s.notes[index].id;
    if from == Some(to) {
        return;
    }
    s.open_note(index);
    if s.notes.get(s.active).map(|note| note.id) != Some(to) {
        // It is open in another window, which came forward.
        return;
    }
    if let Some(from) = from {
        let back = &mut s.note_links.back;
        back.push(from);
        if back.len() > BACK_LIMIT {
            back.remove(0);
        }
    }
    tx.blur();
    tx.instant();
}

/// Return to the note the last link was followed from, where it was left.
pub fn go_back(s: &mut State, tx: &mut Tx) {
    s.palette_open = false;
    let Some(index) = s.back_index() else { return };
    let id = s.notes[index].id;
    while s.note_links.back.pop().is_some_and(|earlier| earlier != id) {}
    s.note_links.hover = None;
    s.open_note(index);
    tx.instant();
}

// MARK: The [[ menu

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub range: Range<usize>,
    pub name: String,
}

/// The [[name being written before a collapsed caret.
pub fn query(text: &str, selection: (usize, usize)) -> Option<Query> {
    let (anchor, caret) = selection;
    if anchor != caret || caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    let line = text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let start = line + text[line..caret].rfind("[[")?;
    let name = &text[start + 2..caret];
    let name = name.strip_suffix(']').unwrap_or(name);
    if name.contains(['[', ']']) || name.chars().count() > 60 || text[..start].ends_with('!') {
        return None;
    }
    if crate::slash::in_code_context(text, start) {
        return None;
    }
    Some(Query { range: start..caret, name: name.to_string() })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Note(usize),
    /// Make a note of this name.
    New(String),
}

impl State {
    /// The words a [[ was put behind, while they are still there.
    fn linking_words(&self, query: &Query) -> Option<&Words> {
        let note = self.notes.get(self.active)?;
        self.note_links.words.as_ref().filter(|words| {
            words.note == note.id
                && words.start + words.text.len() == query.range.start
                && note.body.text.get(words.start..query.range.start) == Some(words.text.as_str())
        })
    }

    fn choices(&self, query: &Query) -> Vec<Choice> {
        let own = self.notes.get(self.active).map(Note::family_key).unwrap_or_default();
        let mut seen = std::collections::HashSet::from([own]);
        let mut others = Vec::new();
        for note in &self.notes {
            let family = note.family_key();
            if seen.insert(family.clone())
                && let Some(main) = self.family_main_index(&family)
                && !self.notes[main].title.text.trim().is_empty()
            {
                others.push(main);
            }
        }
        let name = query.name.trim().to_string();
        let wanted = name.to_lowercase();
        let title = |index: usize| self.notes[index].title.text.trim().to_lowercase();
        if wanted.is_empty() {
            // Selected words that name a note bring it to the top.
            let words = self.linking_words(query).map(|words| words.text.trim().to_lowercase()).unwrap_or_default();
            if !words.is_empty() {
                others.sort_by_key(|&index| !title(index).contains(&words));
            }
            others.truncate(RECENT);
            return others.into_iter().map(Choice::Note).collect();
        }
        let rank = |index: usize| {
            let title = title(index);
            if title == wanted {
                Some(0)
            } else if title.starts_with(&wanted) {
                Some(1)
            } else if title.contains(&wanted) {
                Some(2)
            } else {
                None
            }
        };
        let mut found: Vec<(i32, usize)> = others.into_iter().filter_map(|index| Some((rank(index)?, index))).collect();
        found.sort_by_key(|(rank, _)| *rank);
        let exact = found.first().is_some_and(|(rank, _)| *rank == 0);
        let mut choices: Vec<Choice> = found.into_iter().take(SHOWN).map(|(_, index)| Choice::Note(index)).collect();
        if !exact {
            choices.push(Choice::New(name));
        }
        choices
    }

    /// The menu's query and rows, while it is open.
    pub fn link_menu(&self) -> Option<(Query, Vec<Choice>)> {
        let note = self.notes.get(self.active)?;
        if self.screen != Screen::Editor || !note.body.focused {
            return None;
        }
        let query = query(&note.body.text, note.body.range())?;
        if self.note_links.dismissed_at == Some(query.range.start) {
            return None;
        }
        let choices = self.choices(&query);
        (!choices.is_empty()).then_some((query, choices))
    }

    pub fn sync_link_menu(&mut self) {
        let Some(note) = self.notes.get(self.active) else { return };
        let found = if note.body.focused { query(&note.body.text, note.body.range()) } else { None };
        // The brackets behind selected words go when the writer turns to something else.
        if let Some(words) = self.note_links.words.clone() {
            let open = found.as_ref().is_some_and(|query| self.linking_words(query).is_some());
            if !open && !note.body.is_composing() {
                if note.id == words.note {
                    self.drop_brackets(&words);
                }
                self.note_links.words = None;
            }
        }
        match found {
            Some(query) => {
                if self.note_links.dismissed_at.is_some_and(|at| at != query.range.start) {
                    self.note_links.dismissed_at = None;
                }
                if self.note_links.last.as_ref() != Some(&query.range) {
                    self.note_links.last = Some(query.range);
                    self.note_links.selection = 0;
                }
            }
            None => {
                self.note_links.last = None;
                self.note_links.dismissed_at = None;
                self.note_links.selection = 0;
            }
        }
    }

    /// Before the page is left: no unfinished brackets stay behind selected words.
    pub fn leave_link_menu(&mut self) {
        if let Some(words) = self.note_links.words.take()
            && self.notes.get(self.active).is_some_and(|note| note.id == words.note)
        {
            self.drop_brackets(&words);
        }
    }

    /// Take the unfinished [[ away from behind the words it was put at.
    fn drop_brackets(&mut self, words: &Words) -> bool {
        let last = self.note_links.last.clone();
        let Some(body) = self.notes.get_mut(self.active).map(|note| &mut note.body) else { return false };
        let end = words.start + words.text.len();
        let Some(range) = last.filter(|range| range.start == end && range.end <= body.text.len()) else { return false };
        let kept = body.text.get(words.start..end) == Some(words.text.as_str())
            && body.text.get(range.clone()).is_some_and(|piece| piece.starts_with("[[") && !piece.contains('\n'));
        if kept {
            replace_all(body, &[(range, String::new())]);
        }
        kept
    }
}

/// Open the menu at the caret, or for the selected words.
pub fn begin(s: &mut State, tx: &mut Tx) {
    s.palette_open = false;
    s.more_menu_open = false;
    if s.screen != Screen::Editor {
        return;
    }
    let Some(note) = s.notes.get_mut(s.active) else { return };
    if note.body.is_composing() {
        return;
    }
    let id = note.id;
    let (a, b) = note.body.range();
    let (start, end) = (a.min(b), a.max(b));
    if start < end {
        // A link is one line, and never inside another.
        let selected = note.body.text[start..end].to_string();
        let words = selected.trim();
        if words.is_empty() || words.contains('\n') || links::links_in(&note.body.text).iter().any(|link| {
            link.range.start < end && start < link.range.end
        }) {
            return;
        }
        let start = start + (selected.len() - selected.trim_start().len());
        let words = Words { note: id, start, text: words.to_string() };
        let end = start + words.text.len();
        note.body.set_selection(end, end);
        note.body.insert("[[");
        s.note_links.words = Some(words);
    } else {
        note.body.insert("[[");
    }
    s.note_links.dismissed_at = None;
    // Not yet focused after the palette, so the menu reads the caret once it is.
    let at = s.notes[s.active].body.range().0;
    s.note_links.last = Some(at - 2..at);
    s.notes[s.active].body.focused = true;
    tx.focus(format!("body-{id}"), false);
}

/// Keys of the page while the menu is open, and the two brackets typed over selected words.
pub fn handle_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !ev.mods.cmd && !ev.mods.ctrl && matches!(&ev.key, Key::Text(typed) if typed == "[") && bracket(s, tx) {
        return true;
    }
    let Some((query, choices)) = s.link_menu() else { return false };
    if ev.mods.cmd || ev.mods.alt || ev.mods.ctrl || ev.mods.shift {
        return false;
    }
    let count = choices.len();
    let at = s.note_links.selection.min(count - 1);
    match ev.key {
        Key::Escape => {
            match s.note_links.words.take() {
                Some(words) if s.drop_brackets(&words) => {
                    let end = words.start + words.text.len();
                    s.notes[s.active].body.set_selection(words.start, end);
                }
                _ => s.note_links.dismissed_at = Some(query.range.start),
            }
            true
        }
        Key::Up | Key::Down => {
            s.note_links.selection = if ev.key == Key::Up { (at + count - 1) % count } else { (at + 1) % count };
            true
        }
        Key::Enter | Key::Tab => {
            accept(s, at, tx);
            true
        }
        _ => false,
    }
}

/// [ over selected words puts them in brackets; a second one links them.
fn bracket(s: &mut State, tx: &mut Tx) -> bool {
    let Some(body) = s.notes.get_mut(s.active).map(|note| &mut note.body) else { return false };
    let (a, b) = body.range();
    let (start, end) = (a.min(b), a.max(b));
    if start == end || body.is_composing() || body.text[start..end].contains('\n') {
        return false;
    }
    if body.text[..start].ends_with('[') && body.text[end..].starts_with(']') {
        let words = body.text[start..end].to_string();
        body.set_selection(start - 1, end + 1);
        body.insert(&words);
        body.set_selection(start - 1, start - 1 + words.len());
        begin(s, tx);
    } else {
        let words = format!("[{}]", &body.text[start..end]);
        body.set_selection(start, end);
        body.insert(&words);
        body.set_selection(start + 1, end + 1);
    }
    true
}

/// Put the chosen note in place of the query.
fn accept(s: &mut State, at: usize, tx: &mut Tx) {
    let Some((query, choices)) = s.link_menu() else { return };
    let Some(choice) = choices.get(at).cloned() else { return };
    let words = s.linking_words(&query).cloned();
    let page = s.notes[s.active].id;
    let folder = s.notes[s.active].folder.clone();
    let (path, title) = match choice {
        Choice::Note(index) => {
            let note = &s.notes[index];
            (path_of(note).into_owned(), note.title.text.trim().to_string())
        }
        Choice::New(name) => match s.create_linked_note(&name, &folder) {
            Some(path) => {
                let title = stem(&path).to_string();
                (path, title)
            }
            None => {
                s.set_error_notice("That note could not be made.");
                return;
            }
        },
    };
    let Some(note) = s.notes.iter_mut().find(|note| note.id == page) else { return };
    let start = words.as_ref().map_or(query.range.start, |words| words.start);
    let label = words.map_or(title, |words| words.text);
    let link = links::markdown(&label, &address(&folder, &path));
    note.body.set_selection(start, query.range.end);
    note.body.insert(&link);
    let end = start + link.len();
    note.body.set_selection(end, end);
    s.note_links.words = None;
    s.note_links.last = None;
    s.note_links.selection = 0;
    tx.focus(format!("body-{page}"), false);
}

/// [[Title]] written out by hand becomes a link when a note has that name.
pub fn typed(s: &mut State) {
    let Some(note) = s.notes.get(s.active) else { return };
    let (caret, other) = note.body.range();
    let body = &note.body;
    if caret != other || body.is_composing() || !body.text[..caret.min(body.text.len())].ends_with("]]") {
        return;
    }
    // Only as the bracket is typed, so undoing the link leaves the brackets alone.
    let before = &note.observed_body;
    if body.text.len() != before.len() + 1
        || before.get(..caret - 1) != body.text.get(..caret - 1)
        || before.get(caret - 1..) != body.text.get(caret..)
    {
        return;
    }
    let Some(query) = query(&body.text, (caret - 1, caret - 1)) else { return };
    let choices = s.choices(&query);
    let Some(Choice::Note(index)) = choices.first() else { return };
    let title = s.notes[*index].title.text.trim().to_string();
    if !title.eq_ignore_ascii_case(query.name.trim()) {
        return;
    }
    let link = links::markdown(&title, &address(&note.folder, &path_of(&s.notes[*index])));
    let body = &mut s.notes[s.active].body;
    body.set_selection(query.range.start, caret);
    body.insert(&link);
}

pub fn floating_menu(s: &State, cx: &mut Cx<State>, p: Paper) -> Option<El> {
    let (_, choices) = s.link_menu()?;
    let note = &s.notes[s.active];
    let caret = cx.caret(&format!("body-{}", note.id))?;
    let selected = s.note_links.selection.min(choices.len() - 1);
    let mut list = col().w_full().gap(0.0);
    for (at, choice) in choices.iter().enumerate() {
        let (label, hint) = match choice {
            Choice::Note(index) => (s.notes[*index].title.text.trim().to_string(), s.notes[*index].folder.clone()),
            Choice::New(name) => (format!("New note \u{201c}{name}\u{201d}"), String::new()),
        };
        if at > 0 && matches!(choice, Choice::New(_)) {
            list = list.child(el().w_full().px(10.0).py(4.0).child(el().w_full().h(1.0).fill(p.hairline)));
        }
        list = list.child(
            ui::menu_row_base(None, &label, &hint, false, at == selected, p)
                .key(format!("link-row-{at}"))
                .h(ui::MENU_ROW_HEIGHT)
                .py(0.0)
                .role("button")
                .label(label.clone())
                .hover(Color::TRANSPARENT)
                .on_pointer_move_local(move |s: &mut State, _at, tx| {
                    if s.note_links.selection == at {
                        tx.live_only();
                    }
                    s.note_links.selection = at;
                })
                .on_press(move |s: &mut State, tx: &mut Tx| accept(s, at, tx)),
        );
    }
    Some(
        ui::popover_card(MENU_WIDTH, p)
            .key("link-menu")
            .preserve_focus_on_press(true)
            .gap(0.0)
            .child(list)
            .anchored_rect(caret, Side::Bottom, Align::Start, 4.0)
            .anchored_in(format!("paper-stage-{}", note.id))
            .anchored_margin(8.0),
    )
}

// MARK: On the page

fn mix(a: Color, b: Color, amount: f32) -> Color {
    a.mix(b, amount)
}

/// Links to notes read as words of the page, unlike a web link: in ink, over a quiet
/// brown line. One whose note is gone fades.
pub fn style(s: &State, text: &str, folder: &str, styled: &mut StyledMarkdown, p: Paper) {
    for link in note_links_in(text) {
        let range = link.clickable;
        // The Markdown pass has coloured it as a web link.
        styled.spans.retain(|span| !(span.start as usize == range.start && span.end as usize == range.end && span.underline.is_some()));
        let span = Span::new(range.start, range.end);
        styled.spans.push(if s.linked_note(&link.url, folder).is_some() {
            span.color(p.ink).underline(p.accent.alpha(0.55))
        } else {
            span.color(p.muted.alpha(0.70))
        });
    }
}

/// The unfinished [[name stays quieter than the writing.
pub fn style_query(s: &State, styled: &mut StyledMarkdown, p: Paper) {
    if let Some((query, _)) = s.link_menu() {
        styled.spans.push(Span::new(query.range.start, (query.range.start + 2).min(query.range.end)).color(p.muted.alpha(0.55)));
    }
}

fn link_key(note: usize, at: usize) -> String {
    format!("note-link-{note}-{at}")
}

/// Names each link's place on the page, for the card that opens beside it.
pub fn highlights(s: &State, index: usize) -> Vec<TextHighlight> {
    let Some(hover) = s.note_links.hover.as_ref().filter(|hover| s.notes[index].id == hover.note) else {
        return Vec::new();
    };
    note_links_in(&s.notes[index].body.text)
        .into_iter()
        .enumerate()
        .filter(|(at, _)| *at == hover.link)
        .map(|(at, link)| TextHighlight::new(link.clickable, Color::TRANSPARENT).pad(0.0).key(link_key(hover.note, at)))
        .collect()
}

/// The pointer moved over the page: find the link under it.
pub fn pointer_moved(note: usize, event: PointerEvent, tx: &mut Tx) {
    let y = event.window_y;
    let pressing = event.pressing;
    tx.live_only();
    tx.text_offset_at(format!("body-{note}"), event.window_x, y, move |s: &mut State, at: Option<usize>, tx: &mut Tx| {
        let link = at.filter(|_| !pressing).and_then(|at| {
            let text = &s.notes.iter().find(|candidate| candidate.id == note)?.body.text;
            note_links_in(text)
                .into_iter()
                .enumerate()
                .find(|(_, link)| link.clickable.start <= at && at < link.clickable.end)
                .map(|(index, link)| (index, link.clickable.start))
        });
        match (link, &mut s.note_links.hover) {
            (Some((link, _)), Some(hover)) if hover.link == link && hover.note == note => {
                if (hover.y - y).abs() < 1.0 {
                    tx.live_only();
                }
                hover.y = y;
            }
            (Some((link, label)), hover) => {
                *hover = Some(Hover { note, link, label, y, since: f64::NAN, shown: false });
            }
            (None, hover) => {
                if hover.take().is_none() {
                    tx.live_only();
                }
            }
        }
    });
}

pub fn pointer_left(s: &mut State, tx: &mut Tx) {
    if s.note_links.hover.take().is_none() {
        tx.live_only();
    }
}

/// Writing puts the card away.
pub fn edited(s: &mut State) {
    s.note_links.hover = None;
}

/// Show the card once the pointer has rested. True when it just did.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(hover) = s.note_links.hover.as_mut().filter(|hover| !hover.shown) else { return false };
    if hover.since.is_nan() {
        hover.since = now;
    }
    if now >= hover.since + REST {
        hover.shown = true;
        return true;
    }
    tx.wake_at_key(WAKE, hover.since + REST);
    false
}

/// The start of the note a link leads to, on a small sheet beside it.
pub fn card(s: &State, cx: &Cx<State>, p: Paper) -> Option<El> {
    let hover = s.note_links.hover.as_ref().filter(|hover| hover.shown)?;
    let page = s.notes.get(s.active).filter(|note| note.id == hover.note)?;
    if s.link_menu().is_some() {
        return None;
    }
    let link = note_links_in(&page.body.text)
        .into_iter()
        .nth(hover.link)
        .filter(|link| link.clickable.start == hover.label)?;
    let rect = cx.layout(&link_key(page.id, hover.link))?;
    // The page answers for the empty space below its last line too.
    if hover.y < rect[1] - 3.0 || hover.y > rect[1] + rect[3] + 3.0 {
        return None;
    }
    let mut sheet = ui::popover_card(CARD_WIDTH, p).key("note-link-card").padding(16.0).gap(6.0).inert();
    match s.linked_note(&link.url, &page.folder) {
        Some(index) => {
            let note = &s.notes[index];
            sheet = sheet
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(note_title_label(&note.title.text))
                                .font(serif(17.0, 600.0, 21.0))
                                .color(p.ink)
                                .truncate(),
                        )
                        .children(s.finished.is_sealed(note).then(|| finished::mark(p))),
                )
                .child(
                    text(beginning(&note.body.text))
                        .font(serif(14.0, 400.0, 20.0))
                        .color(p.muted)
                        .w_full()
                        .wrap(),
                )
                .child(
                    el().pt(4.0).child(text(OPEN_HINT).font(ui_font(11.0, 400.0)).color(p.muted.alpha(0.65))),
                );
        }
        None => sheet = sheet.child(text(GONE).font(serif(14.0, 400.0, 20.0).italic()).color(p.muted)),
    }
    Some(
        sheet
            .anchored_rect(rect, Side::Bottom, Align::Start, 6.0)
            .anchored_in(format!("paper-stage-{}", page.id))
            .anchored_margin(12.0),
    )
}

fn beginning(body: &str) -> String {
    const ENOUGH: usize = 170;
    let mut out = String::new();
    for line in body.lines() {
        // A heading is a name, not how the writing sounds.
        if line.trim_start().starts_with('#') {
            continue;
        }
        let plain = crate::sidebar_excerpt(line);
        if line.trim().is_empty() || plain == "No text yet" {
            continue;
        }
        let whole = crate::plain_line(line);
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(whole.trim());
        if out.chars().count() > ENOUGH {
            break;
        }
    }
    if out.is_empty() {
        return "No text yet".into();
    }
    if out.chars().count() > ENOUGH {
        let cut: String = out.chars().take(ENOUGH).collect();
        let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words);
        return format!("{}\u{2026}", cut.trim_end_matches([',', '.', ';', ':']));
    }
    out
}

// MARK: Mentioned in

/// The notes whose writing links to this one, latest first.
pub fn mentions(s: &State, index: usize) -> Vec<usize> {
    let path = path_of(&s.notes[index]).into_owned();
    let mut known = s.note_links.known.borrow_mut();
    let mut found = Vec::new();
    for (other, note) in s.notes.iter().enumerate() {
        if other == index {
            continue;
        }
        let entry = known.entry(note.id).or_default();
        let (revision, len) = (note.body.content_revision(), note.body.text.len());
        if entry.revision != revision || entry.len != len || entry.folder != note.folder {
            *entry = Known {
                revision,
                len,
                folder: note.folder.clone(),
                targets: note_links_in(&note.body.text)
                    .iter()
                    .filter_map(|link| target(&link.url, &note.folder))
                    .collect(),
            };
        }
        let mentions = entry.targets.iter().any(|to| {
            let near = file_name(to).eq_ignore_ascii_case(file_name(&path))
                || s.note_links.was.contains_key(&to.to_lowercase());
            near && s.note_at_path(to) == Some(index)
        });
        if mentions {
            found.push(other);
        }
    }
    found
}

/// One quiet line under the writing, only when other notes link here.
pub fn mentioned_in(s: &State, note: &Note, p: Paper) -> Option<El> {
    let found = mentions(s, s.active);
    if found.is_empty() {
        return None;
    }
    let id = note.id;
    let all = s.note_links.all_mentions == Some(id);
    let shown = if all || found.len() <= 3 { found.len() } else { 2 };
    let font = || serif(15.0, 400.0, 22.0);
    let quiet = |words: String| text(words).font(font()).color(p.muted);
    let mut line = row().key(format!("mentioned-{id}")).w_full().flex_wrap().pt(18.0).child(quiet("Mentioned in\u{a0}".into()));
    let rest = found.len() - shown;
    for (at, &other) in found.iter().take(shown).enumerate() {
        let title = note_title_label(&s.notes[other].title.text);
        let from = s.notes[other].id;
        line = line.child(
            row()
                .key(format!("mention-{from}"))
                .cursor(Cursor::Pointer)
                .role("button")
                .label(title.clone())
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if let Some(index) = s.notes.iter().position(|note| note.id == from) {
                        follow(s, index, tx);
                    }
                })
                .child(text(title).font(font().italic()).color(mix(p.muted, p.accent, 0.7))),
        );
        let left = shown - at - 1;
        let joint = if left == 0 && rest == 0 {
            ""
        } else if left == 1 && rest == 0 {
            "\u{a0}and\u{a0}"
        } else if left == 0 {
            "\u{a0}and\u{a0}"
        } else {
            ",\u{a0}"
        };
        if !joint.is_empty() {
            line = line.child(quiet(joint.into()));
        }
    }
    if rest > 0 {
        line = line.child(
            row()
                .key("mentions-more")
                .cursor(Cursor::Pointer)
                .role("button")
                .on_press(move |s: &mut State, _tx: &mut Tx| s.note_links.all_mentions = Some(id))
                .child(quiet(format!("{rest} more"))),
        );
    }
    Some(line)
}

/// For pictures: a page with links to other notes.
pub fn scene(dark: bool, show: &str) -> State {
    let mut s = finished::scene(dark, finished::Filter::All);
    s.notes[1].title = TextEdit::new("The second year");
    s.notes[1].folder = String::new();
    s.notes[1].body = crate::model::body_edit(
        "The first winter is a story you tell other people. The second is yours: you know which bakery opens early, and which bridge to cross for the light.\n\nI kept a list, as in [Winter in Berlin](Winter%20in%20Berlin.md).",
    );
    s.notes[2].title = TextEdit::new("Letter to Mira");
    s.notes[2].folder = String::new();
    s.notes[2].body = crate::model::body_edit("Dear Mira, you asked about [the winter](Winter%20in%20Berlin.md).");
    s.notes[6].title = TextEdit::new("Postcards home");
    let mut body = "Nobody moves to Berlin for the winter. You arrive in June, when the canals are full of swimmers and the light refuses to leave.\n\nThen the first cold morning comes, and the city shows you its other face. What happens after that belongs to [The second year](The%20second%20year.md), and to the friends who stayed; I told Mira most of it in [a long letter](Letter%20to%20Mira.md). Only [the old list of cafés](Caf%C3%A9s.md) is gone, and [the map](https://example.com) is out of date.\n\nI know how this one ends.".to_string();
    let note = s.notes[0].id;
    match show {
        "menu" => body.push_str(" See also [["),
        "new" => body.push_str(" See also [[Spring on"),
        "card" => {
            let label = body.find("The second year]").unwrap_or(0);
            s.note_links.hover = Some(Hover { note, link: 0, label, y: f32::NAN, since: 0.0, shown: true });
        }
        _ => {}
    }
    let end = body.len();
    s.notes[0].body = crate::model::body_edit(&body);
    if matches!(show, "menu" | "new") {
        s.notes[0].body.focused = true;
        s.notes[0].body.set_selection(end, end);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn frames(runtime: &mut Runtime<State>, count: usize) {
        for _ in 0..count {
            runtime.frame(1.0 / 60.0);
        }
    }

    fn folder(files: &[(&str, &str)]) -> (tempfile::TempDir, tempfile::TempDir) {
        let (root, store) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for (path, text) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        (root, store)
    }

    fn opened(dirs: &(tempfile::TempDir, tempfile::TempDir), title: &str) -> Runtime<State> {
        let mut state = State::loaded(Workspace::open(dirs.0.path(), dirs.1.path()).unwrap()).unwrap();
        state.active = named(&state, title);
        state.screen = Screen::Editor;
        let mut runtime = Runtime::new(state, crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.poll = Some(crate::model::poll_state);
        frames(&mut runtime, 10);
        runtime
    }

    fn named(s: &State, title: &str) -> usize {
        s.notes.iter().position(|note| note.title.text == title).unwrap_or_else(|| panic!("no note {title}"))
    }

    fn focus(runtime: &mut Runtime<State>, from: usize, to: usize) {
        runtime.update(move |s, tx| {
            let note = &mut s.notes[s.active];
            note.body.set_selection(from, to);
            tx.focus(format!("body-{}", note.id), false);
        });
        frames(runtime, 4);
    }

    fn write(runtime: &mut Runtime<State>, text: &str) {
        for c in text.chars() {
            runtime.key(Key::Text(c.to_string().into()).into());
        }
    }

    fn read(dirs: &(tempfile::TempDir, tempfile::TempDir), path: &str) -> String {
        std::fs::read_to_string(dirs.0.path().join(path)).unwrap()
    }

    fn body(runtime: &Runtime<State>) -> String {
        runtime.state.notes[runtime.state.active].body.text.to_string()
    }

    #[test]
    fn addresses_are_relative_encoded_and_lead_back() {
        for (from, path) in [
            ("", "My note.md"),
            ("", "Letters/Mira (draft) #2.md"),
            ("Letters", "Letters/Mira.md"),
            ("Letters/Old", "Essays/Über Café.md"),
            ("Essays", "Top 100%.md"),
        ] {
            let address = address(from, path);
            assert!(!address.contains([' ', '(', ')', '#']), "{address}");
            assert_eq!(target(&address, from).as_deref(), Some(path));
        }
        assert_eq!(address("Letters", "Letters/Mira.md"), "Mira.md");
        assert_eq!(address("Letters", "Essay.md"), "../Essay.md");
        for elsewhere in ["https://example.com/a.md", "mailto:a@b.md", "/etc/a.md", "../../a.md", "#top", "photo.png"] {
            assert_eq!(target(elsewhere, "Letters"), None, "{elsewhere}");
        }
        assert_eq!(target("Mira.md#Summer", "Letters").as_deref(), Some("Letters/Mira.md"));
    }

    #[test]
    fn only_the_words_leave_and_their_places_are_known() {
        let text = "See [the letter](Mira.md) and [a page](https://a.b), then [Essay](../Essay.md).";
        let (words, pieces) = words_only(text);
        assert_eq!(words, "See the letter and [a page](https://a.b), then Essay.");
        for piece in ["the letter", "and [a", "Essay", "letter and"] {
            let at = words.find(piece).unwrap();
            let range = original_range(&pieces, at..at + piece.len());
            let found = &text[range];
            assert!(found.starts_with(piece.split(' ').next().unwrap()), "{piece}: {found}");
            assert!(found.ends_with(piece.rsplit(' ').next().unwrap()), "{piece}: {found}");
        }
        assert_eq!(words_only("Nothing here"), ("Nothing here".to_string(), vec![(0, 0)]));
    }

    #[test]
    fn the_menu_opens_only_where_a_link_can_be() {
        let at = |text: &str| query(text, (text.len(), text.len())).map(|query| query.name);
        assert_eq!(at("See [["), Some(String::new()));
        assert_eq!(at("See [[Mira's let"), Some("Mira's let".into()));
        assert_eq!(at("See [Mira"), None);
        assert_eq!(at("See [[a]] and"), None);
        assert_eq!(at("See [[a\nb"), None);
        let fence = "\u{60}".repeat(3);
        assert_eq!(at(&format!("{fence}\nx[[")), None);
    }

    #[test]
    fn choosing_a_note_writes_a_link_and_undo_takes_it_back() {
        let dirs = folder(&[("Essay.md", "See "), ("Letters/To Mira.md", "Dear Mira"), ("Other.md", "x")]);
        let mut runtime = opened(&dirs, "Essay");
        focus(&mut runtime, 4, 4);
        write(&mut runtime, "[");
        write(&mut runtime, "[");
        frames(&mut runtime, 3);
        assert!(runtime.presented("link-menu").is_some(), "the menu is at the caret");
        assert_eq!(runtime.state.link_menu().unwrap().1.len(), 2);
        write(&mut runtime, "mir");
        frames(&mut runtime, 3);
        let (_, choices) = runtime.state.link_menu().unwrap();
        assert_eq!(choices.len(), 2, "the match and a new note");
        runtime.key(Key::Enter.into());
        frames(&mut runtime, 60);
        assert_eq!(body(&runtime), "See [To Mira](Letters/To%20Mira.md)");
        assert!(runtime.presented("link-menu").is_none());
        assert_eq!(read(&dirs, "Essay.md"), "See [To Mira](Letters/To%20Mira.md)");
        runtime.update(|s, _tx| {
            let active = s.active;
            s.notes[active].body.undo();
        });
        assert!(body(&runtime).starts_with("See [["), "{}", body(&runtime));
    }

    #[test]
    fn a_name_no_note_has_makes_one_without_leaving() {
        let dirs = folder(&[("Letters/Essay.md", "See [[Spring")]);
        let mut runtime = opened(&dirs, "Essay");
        focus(&mut runtime, 12, 12);
        runtime.key(Key::Enter.into());
        frames(&mut runtime, 60);
        assert_eq!(body(&runtime), "See [Spring](Spring.md)");
        assert_eq!(read(&dirs, "Letters/Spring.md"), "");
        assert_eq!(runtime.state.notes[runtime.state.active].title.text, "Essay");
    }

    #[test]
    fn selected_words_become_the_link_and_escape_leaves_them_alone() {
        let dirs = folder(&[("Essay.md", "I told her in a letter."), ("Mira.md", "Dear Mira")]);
        let mut runtime = opened(&dirs, "Essay");
        focus(&mut runtime, 14, 22);
        runtime.update(begin);
        frames(&mut runtime, 4);
        assert!(runtime.state.link_menu().is_some());
        runtime.key(Key::Escape.into());
        frames(&mut runtime, 4);
        assert_eq!(body(&runtime), "I told her in a letter.");
        assert_eq!(runtime.state.notes[runtime.state.active].body.range(), (14, 22));
        // Typing the brackets over the words does the same.
        write(&mut runtime, "[");
        write(&mut runtime, "[");
        frames(&mut runtime, 4);
        runtime.key(Key::Enter.into());
        frames(&mut runtime, 4);
        assert_eq!(body(&runtime), "I told her in [a letter](Mira.md).");
        // Leaving in the middle takes the brackets away again.
        focus(&mut runtime, 2, 6);
        runtime.update(begin);
        frames(&mut runtime, 4);
        focus(&mut runtime, 0, 0);
        assert_eq!(body(&runtime), "I told her in [a letter](Mira.md).");
        focus(&mut runtime, 2, 6);
        runtime.update(begin);
        frames(&mut runtime, 4);
        runtime.update(|s, _tx| s.go_home());
        assert_eq!(read(&dirs, "Essay.md"), "I told her in [a letter](Mira.md).");
    }

    #[test]
    fn brackets_closed_by_hand_become_a_link() {
        let dirs = folder(&[("Essay.md", ""), ("Mira.md", "Dear Mira")]);
        let mut runtime = opened(&dirs, "Essay");
        focus(&mut runtime, 0, 0);
        for c in "[[mira]]".chars() {
            write(&mut runtime, &c.to_string());
            frames(&mut runtime, 1);
        }
        frames(&mut runtime, 2);
        assert_eq!(body(&runtime), "[Mira](Mira.md)");
    }

    #[test]
    fn links_open_the_note_and_back_returns() {
        let dirs = folder(&[("Essay.md", "See [Mira](Letters/Mira.md)."), ("Letters/Mira.md", "Dear Mira")]);
        let mut runtime = opened(&dirs, "Essay");
        assert!(!runtime.state.can_go_back());
        runtime.update(|s, tx| assert!(open(s, Pane::Main, "Letters/Mira.md", tx)));
        frames(&mut runtime, 10);
        assert_eq!(runtime.state.notes[runtime.state.active].title.text, "Mira");
        assert_eq!(mentions(&runtime.state, runtime.state.active), vec![named(&runtime.state, "Essay")]);
        assert!(runtime.presented(&format!("mentioned-{}", runtime.state.notes[runtime.state.active].id)).is_some());
        runtime.update(go_back);
        frames(&mut runtime, 10);
        assert_eq!(runtime.state.notes[runtime.state.active].title.text, "Essay");
        assert!(!runtime.state.can_go_back());
        runtime.update(|s, tx| {
            assert!(open(s, Pane::Main, "Nobody.md", tx));
            assert!(!open(s, Pane::Main, "https://example.com", tx));
        });
        assert_eq!(runtime.state.notes[runtime.state.active].title.text, "Essay");
    }

    #[test]
    fn links_follow_a_renamed_note_without_touching_dates_or_own_words() {
        let dirs = folder(&[
            ("Essay.md", "[Mira](Letters/Mira.md) and [her letter](Letters/Mira.md)"),
            ("Letters/Mira.md", "Back to [Essay](../Essay.md)"),
        ]);
        let mut runtime = opened(&dirs, "Mira");
        let edited = runtime.state.notes[named(&runtime.state, "Essay")].edited_at;
        let draft = runtime.state.notes[runtime.state.active].draft_id.clone();
        runtime.state.rename_note(&draft, "To Mira").unwrap();
        assert_eq!(read(&dirs, "Essay.md"), "[To Mira](Letters/To%20Mira.md) and [her letter](Letters/To%20Mira.md)");
        assert_eq!(runtime.state.notes[named(&runtime.state, "Essay")].edited_at, edited);
        let modified = std::fs::metadata(dirs.0.path().join("Essay.md")).unwrap().modified().unwrap();
        assert!((crate::workspace::unix_seconds(modified) - edited.unwrap()).abs() < 0.1);

        runtime.state.rename_folder("Letters", "Post").unwrap();
        assert_eq!(read(&dirs, "Essay.md"), "[To Mira](Post/To%20Mira.md) and [her letter](Post/To%20Mira.md)");
        assert_eq!(read(&dirs, "Post/To Mira.md"), "Back to [Essay](../Essay.md)");
        let index = named(&runtime.state, "To Mira");
        assert!(runtime.state.move_note_to_folder(index, ""));
        assert_eq!(read(&dirs, "Essay.md"), "[To Mira](To%20Mira.md) and [her letter](To%20Mira.md)");
        assert_eq!(read(&dirs, "To Mira.md"), "Back to [Essay](Essay.md)");
    }

    #[test]
    fn a_title_written_on_the_page_reaches_the_links_once_it_is_done() {
        let dirs = folder(&[("Essay.md", "[Mira](Mira.md)"), ("Mira.md", "Dear Mira")]);
        let mut runtime = opened(&dirs, "Mira");
        runtime.update(|s, tx| {
            let note = &mut s.notes[s.active];
            note.title.set_selection(4, 4);
            tx.focus(format!("title-{}", note.id), false);
        });
        frames(&mut runtime, 3);
        write(&mut runtime, "nda");
        frames(&mut runtime, 90);
        assert!(dirs.0.path().join("Miranda.md").exists());
        assert_eq!(read(&dirs, "Essay.md"), "[Mira](Mira.md)", "not while it is being written");
        let essay = &runtime.state.notes[named(&runtime.state, "Essay")];
        assert_eq!(runtime.state.linked_note("Mira.md", &essay.folder), Some(named(&runtime.state, "Miranda")));
        runtime.update(|s, _tx| s.go_home());
        assert_eq!(read(&dirs, "Essay.md"), "[Miranda](Miranda.md)");
    }

    #[test]
    fn a_note_that_is_gone_leaves_its_words_faded() {
        let dirs = folder(&[("Essay.md", "See [Mira](Mira.md)."), ("Mira.md", "Dear Mira")]);
        let mut runtime = opened(&dirs, "Essay");
        let p = Paper::of(false);
        let colors = |s: &State| {
            let text = s.notes[named(s, "Essay")].body.text.to_string();
            let mut styled = crate::markdown::style_markdown_with(&text, None, p, 1.0);
            style(s, &text, "", &mut styled, p);
            styled.spans.iter().filter(|span| span.start == 5 && span.end == 9).map(|span| span.underline.is_some()).collect::<Vec<_>>()
        };
        assert_eq!(colors(&runtime.state), vec![true]);
        let index = named(&runtime.state, "Mira");
        let (path, draft) = (runtime.state.notes[index].path.clone(), runtime.state.notes[index].draft_id.clone());
        runtime.state.remember_path(&path, &draft);
        runtime.state.notes.remove(index);
        runtime.state.active = named(&runtime.state, "Essay");
        assert_eq!(colors(&runtime.state), vec![false]);
        assert_eq!(body(&runtime), "See [Mira](Mira.md).");
        frames(&mut runtime, 2);
    }

    #[test]
    fn resting_on_a_link_shows_the_note() {
        let dirs = folder(&[("Essay.md", "[Mira](Mira.md) knows."), ("Mira.md", "Dear Mira, it rained.")]);
        let mut runtime = opened(&dirs, "Essay");
        let id = runtime.state.notes[runtime.state.active].id;
        let page = runtime.presented(&format!("body-{id}")).unwrap().0;
        runtime.pointer_move(page[0] + 14.0, page[1] + 12.0);
        frames(&mut runtime, 6);
        assert!(runtime.state.note_links.hover.is_some());
        assert!(runtime.presented("note-link-card").is_none(), "not in passing");
        frames(&mut runtime, 40);
        assert!(runtime.presented("note-link-card").is_some());
        runtime.pointer_move(page[0] + 200.0, page[1] + 12.0);
        frames(&mut runtime, 40);
        assert!(runtime.presented("note-link-card").is_none());
        assert_eq!(beginning("# Title\n\nDear **Mira**, see [this](a.md)."), "Dear Mira, see this.");
    }
}
