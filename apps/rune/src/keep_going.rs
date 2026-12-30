//! "Keep going": during a focus session the writing already on the page steps back and
//! stays put, so a draft keeps moving forward instead of circling the first paragraph.
//!
//! The rule is one number per draft: a **writing point**, a byte offset. Everything before
//! it is earlier writing: it is drawn softer (in three quiet steps, further back = softer)
//! and cannot be changed. Everything from it onward is live.
//!
//! Where the point starts: at the start of the sentence the caret is in when the session
//! begins (at the end of a draft, the sentence being written; 0 in an empty draft). Writing
//! that already sat after the caret stays live, so starting in the middle of a note keeps
//! working and only what came before is set aside.
//!
//! How it advances: while the caret is at the end of the draft, finishing a sentence (its
//! full stop, question or exclamation mark, any closing quote, and the space or line break
//! after it — or simply a new line) moves the point to the start of the next sentence. It
//! never moves back. So Backspace stops softly at the start of the current sentence, and
//! after a few sentences only the one in hand stays bright.
//!
//! Typing, pasting or pressing Return with the caret (or selection) in earlier writing
//! moves the caret to the end of the draft and continues there. Backspace and Delete stop
//! at the point; a selection that crosses it can delete only its live part. Copy works
//! anywhere; Cut copies the whole selection and cuts only the live part. Undo and Redo run
//! on a copy of the earlier text and are reverted (no-op) when they would change a byte
//! before the point. Input methods compose as usual in the live sentence, and the title
//! and goal fields are untouched.
//!
//! Turning the option off in the session menu or ending the session lifts everything at
//! once. The rule itself never changes the writing.

use std::ops::Range;

use rune::{Key, KeyEvent, TextEdit, Tx};

use crate::markdown::{parse_blockquote, parse_bullet_list, parse_checklist, parse_heading, parse_numbered_list};
use crate::model::{Note, State};

/// How much of its strength earlier writing keeps, newest sentence first, then the one
/// before it, then everything older.
pub const FADE_STEPS: [f32; 3] = [0.62, 0.42, 0.26];

/// The writing points of a focus session, one per draft it has touched.
#[derive(Default)]
pub struct KeepGoing {
    frontiers: std::collections::HashMap<String, usize>,
}

impl KeepGoing {
    pub fn clear(&mut self) {
        self.frontiers.clear();
    }

    /// Whether the passage is on and has a point for this draft.
    pub fn point(&self, key: &str) -> Option<usize> {
        self.frontiers.get(key).copied()
    }
}

/// The session's id for a note (sample notes have no draft id).
pub fn draft_key(note: &Note) -> String {
    if note.draft_id.is_empty() { format!("note-{}", note.id) } else { note.draft_id.clone() }
}

/// Whether the writing point is currently in force.
pub fn is_active(s: &State) -> bool {
    s.session.is_active() && s.session.keep_going
}

fn clamp(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn is_terminator(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '\u{2026}' | '\u{3002}' | '\u{FF01}' | '\u{FF1F}')
}

fn is_closer(c: char) -> bool {
    matches!(c, '"' | '\'' | '\u{2019}' | '\u{201D}' | ')' | ']' | '\u{00BB}' | '\u{300D}')
}

/// Offset of the first word of a line after its Markdown block prefix (`# `, `- `, `> `,
/// `- [ ] `, `1. `), so a sentence never includes its list marker or heading hashes.
fn content_offset(line: &str) -> usize {
    if let Some((_, prefix)) = parse_heading(line) {
        return prefix;
    }
    if let Some(prefix) = parse_blockquote(line) {
        return prefix;
    }
    if let Some((_, end, _)) = parse_checklist(line) {
        return end;
    }
    if let Some((_, end)) = parse_bullet_list(line) {
        return end;
    }
    if let Some((_, end)) = parse_numbered_list(line) {
        return end;
    }
    0
}

/// The byte where the line holding `at` begins its words (after any block prefix).
pub fn line_content_start(text: &str, at: usize) -> usize {
    let line_start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let line_end = text[at..].find('\n').map_or(text.len(), |index| at + index);
    (line_start + content_offset(&text[line_start..line_end])).min(at)
}

/// Starts of every sentence after the first inside `text[from..to]`: just past a finished
/// sentence and the whitespace after it, or just past a line break and the indentation of
/// the next line. A full stop with no space after it is still part of the sentence in hand.
pub fn boundaries(text: &str, from: usize, to: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = from;
    while i < to {
        let ch = text[i..to].chars().next().unwrap();
        let mut end = i + ch.len_utf8();
        if is_terminator(ch) {
            loop {
                let Some(next) = text[end..to].chars().next() else { break };
                if is_terminator(next) || is_closer(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
        }
        let mut j = end;
        let mut saw_space = false;
        let mut saw_newline = ch == '\n';
        while j < to {
            let next = text[j..to].chars().next().unwrap();
            if next.is_whitespace() {
                saw_space = true;
                if next == '\n' {
                    saw_newline = true;
                }
                j += next.len_utf8();
            } else {
                break;
            }
        }
        if (is_terminator(ch) && saw_space) || saw_newline {
            if j > from {
                out.push(j);
            }
            i = j;
        } else {
            i = end;
        }
    }
    out
}

/// Start of the sentence the caret at `at` is in: after the last finished sentence (or line)
/// before `at`, inside the line that holds it. Never after `at`.
pub fn sentence_start(text: &str, at: usize) -> usize {
    let at = clamp(text, at);
    // Spaces or line breaks just before the caret belong to the sentence in hand, not to
    // an empty new one.
    let mut content_end = at;
    while content_end > 0 {
        let ch = text[..content_end].chars().next_back().unwrap();
        if ch.is_whitespace() {
            content_end -= ch.len_utf8();
        } else {
            break;
        }
    }
    if content_end == 0 {
        return 0;
    }
    let base = line_content_start(text, content_end);
    boundaries(text, base, content_end).into_iter().last().unwrap_or(base)
}

fn trim_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut start = clamp(text, range.start.min(range.end));
    let mut end = clamp(text, range.start.max(range.end));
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

/// The sentences of the line's content region (after its block prefix), trimmed of spaces.
fn line_sentences(text: &str, base: usize, line_end: usize) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let mut start = base;
    let mut i = base;
    while i < line_end {
        let ch = text[i..line_end].chars().next().unwrap();
        if is_terminator(ch) {
            let mut end = i + ch.len_utf8();
            loop {
                let Some(next) = text[end..line_end].chars().next() else { break };
                if is_terminator(next) || is_closer(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let mut j = end;
            while j < line_end {
                let next = text[j..line_end].chars().next().unwrap();
                if next.is_whitespace() {
                    j += next.len_utf8();
                } else {
                    break;
                }
            }
            let sentence = trim_range(text, start..end);
            if !sentence.is_empty() {
                spans.push(sentence);
            }
            start = j;
            i = j;
            continue;
        }
        i += ch.len_utf8();
    }
    let sentence = trim_range(text, start..line_end);
    if !sentence.is_empty() {
        spans.push(sentence);
    }
    spans
}

/// The sentence around `at` (for "Try another version"): the sentence holding the caret,
/// or, at the very start of an empty line, the sentence just before it.
pub fn sentence_range_at(text: &str, at: usize) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let at = clamp(text, at);
    let line_start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let line_end = text[at..].find('\n').map_or(text.len(), |index| at + index);
    let base = (line_start + content_offset(&text[line_start..line_end])).min(at);
    let spans = line_sentences(text, base, line_end);
    if let Some(span) = spans.iter().find(|span| span.start <= at && at <= span.end) {
        return Some(span.clone());
    }
    if let Some(span) = spans.iter().find(|span| span.start >= at) {
        return Some(span.clone());
    }
    if let Some(span) = spans.last() {
        return Some(span.clone());
    }
    // An empty line: borrow the sentence just before it, if there is one.
    if at > 0 {
        let before = trim_range(text, 0..at);
        if before.end < at && before.end > 0 {
            let last = clamp(text, before.end - 1);
            let last = clamp(text, text[..=last].char_indices().next_back().map_or(0, |(i, _)| i));
            if last < at {
                return sentence_range_at(text, last);
            }
        }
    }
    None
}

/// The sentences of the earlier writing, newest first, as byte ranges to fade.
fn fade_zones(text: &str, frontier: usize) -> Vec<(Range<usize>, f32)> {
    let frontier = clamp(text, frontier);
    if frontier == 0 {
        return Vec::new();
    }
    let mut points = vec![0usize, frontier];
    points.extend(boundaries(text, 0, frontier));
    points.retain(|&point| point <= frontier);
    points.sort_unstable();
    points.dedup();
    let mut zones = Vec::new();
    let mut end = frontier;
    for factor in FADE_STEPS {
        if end == 0 {
            break;
        }
        let start = points
            .iter()
            .copied()
            .filter(|&point| point < end)
            .max()
            .unwrap_or(0);
        zones.push((start..end, factor));
        end = start;
    }
    // Everything older than the last step fades with it, so nothing stays at full strength.
    if end > 0
        && let Some(oldest) = zones.last_mut()
    {
        oldest.0.start = 0;
    }
    zones.reverse();
    zones
}

/// The fade ranges for the active note, or empty when the writing point is off or nothing
/// is earlier yet. Sorted and disjoint, within the note's text.
pub fn fade_ranges(s: &State, note_index: usize) -> Vec<(Range<usize>, f32)> {
    if !is_active(s) {
        return Vec::new();
    }
    let Some(note) = s.notes.get(note_index) else { return Vec::new() };
    let Some(frontier) = s.session.keep.point(&draft_key(note)) else { return Vec::new() };
    fade_zones(&note.body.text, frontier)
}

/// Start a session's writing point: the start of the sentence the caret is in, in the active
/// note. Called when a session begins; does nothing when the option is off.
pub fn begin(s: &mut State) {
    s.session.keep.clear();
    if !is_active(s) {
        return;
    }
    let Some(note) = s.notes.get(s.active) else { return };
    let key = draft_key(note);
    let caret = note.body.range().0;
    let frontier = sentence_start(&note.body.text, caret);
    s.session.keep.frontiers.insert(key, frontier);
}

/// Give the active note a writing point if the session has none for it yet (another note was
/// opened, or the option was turned on mid-session).
pub fn ensure_for_active(s: &mut State) -> Option<usize> {
    if !is_active(s) {
        return None;
    }
    let note = s.notes.get(s.active)?;
    let key = draft_key(note);
    if let Some(point) = s.session.keep.point(&key) {
        let len = note.body.text.len();
        let clamped = clamp(&note.body.text, point.min(len));
        return Some(clamped);
    }
    let caret = note.body.range().0;
    let frontier = sentence_start(&note.body.text, caret);
    s.session.keep.frontiers.insert(key, frontier);
    Some(frontier)
}

/// Move the writing point forward when a sentence at the end of the draft is finished.
pub fn advance(s: &mut State) {
    let Some(frontier) = ensure_for_active(s) else { return };
    let Some(note) = s.notes.get_mut(s.active) else { return };
    let (anchor, focus) = note.body.range();
    if anchor != focus || focus != note.body.text.len() {
        return;
    }
    let next = sentence_start(&note.body.text, note.body.text.len());
    if next > frontier {
        let key = draft_key(note);
        s.session.keep.frontiers.insert(key, next);
    }
}

fn guarded_history(body: &mut TextEdit, frontier: usize, redo: bool) -> bool {
    let before = body.text.clone();
    let before_prefix = &before[..clamp(&before, frontier)];
    if redo {
        body.redo();
    } else {
        body.undo();
    }
    let after_prefix = &body.text[..clamp(&body.text, frontier)];
    if after_prefix != before_prefix {
        // It would rewrite earlier writing: put it back exactly as it was.
        if redo {
            body.undo();
        } else {
            body.redo();
        }
    }
    true
}

/// Handle a key on the note's body while the writing point is in force. Returns true when the
/// key is used up here; false lets the field handle it at the (possibly moved) caret.
pub fn handle_key(s: &mut State, note_index: usize, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_active(s) || note_index != s.active {
        return false;
    }
    let Some(note) = s.notes.get(note_index) else { return false };
    let key = draft_key(note);
    let Some(raw) = s.session.keep.point(&key) else { return false };
    let text_len = note.body.text.len();
    let frontier = clamp(&note.body.text, raw.min(text_len));
    let (anchor, focus) = note.body.range();
    let start = anchor.min(focus);
    let end = anchor.max(focus);
    let collapsed = start == end;
    if frontier == 0 {
        return false;
    }
    if let Some(command) = ev.edit_command() {
        match command {
            'z' => return guarded_history(&mut s.notes[note_index].body, frontier, ev.mods.shift),
            'x' => {
                if start >= frontier {
                    return false;
                }
                let body = &mut s.notes[note_index].body;
                let selected = body.selected().to_string();
                if !selected.is_empty() {
                    tx.copy(selected);
                }
                if end > frontier {
                    body.set_selection(frontier, end);
                    body.insert("");
                    body.set_caret(frontier);
                }
                return true;
            }
            'v' => {
                if start < frontier {
                    s.notes[note_index].body.set_caret(text_len);
                }
                return false;
            }
            _ => return false,
        }
    }
    match &ev.key {
        Key::Text(_) if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.logo => {
            if start < frontier {
                s.notes[note_index].body.set_caret(text_len);
            }
            false
        }
        Key::Enter => {
            if start < frontier {
                s.notes[note_index].body.set_caret(text_len);
            }
            false
        }
        Key::Backspace => {
            if !collapsed {
                if end <= frontier {
                    return true;
                }
                if start < frontier {
                    s.notes[note_index].body.set_selection(frontier, end);
                }
                return false;
            }
            start <= frontier
        }
        Key::Delete => {
            if !collapsed {
                if end <= frontier {
                    return true;
                }
                if start < frontier {
                    s.notes[note_index].body.set_selection(frontier, end);
                }
                return false;
            }
            start < frontier
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{SessionController, SessionGoal};

    fn note_state(text: &str, caret: usize) -> State {
        let mut state = State::default();
        state.screen = crate::model::Screen::Editor;
        state.active = 0;
        state.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
        state.notes[0].body.set_caret(caret);
        state.notes[0].body.focused = true;
        state.session.keep_going = true;
        state.session.goal = SessionGoal::None;
        state.session.start(100.0, "draft", "Title", 0);
        begin(&mut state);
        state
    }

    fn press(state: &mut State, key: Key, mods: rune::Mods) -> bool {
        let mut tx = Tx::default();
        let ev = KeyEvent { key, mods };
        let used = handle_key(state, 0, &ev, &mut tx);
        if !used {
            // What the field does with the key, simplified for the rules under test.
            match &ev.key {
                Key::Text(text) => state.notes[0].body.insert(text),
                Key::Enter => state.notes[0].body.insert("\n"),
                Key::Backspace => {
                    let (a, b) = state.notes[0].body.range();
                    if a != b {
                        state.notes[0].body.set_selection(a, b);
                        state.notes[0].body.insert("");
                    } else if a > 0 {
                        let prev = state.notes[0].body.text[..a].char_indices().next_back().map_or(0, |(i, _)| i);
                        state.notes[0].body.set_selection(prev, a);
                        state.notes[0].body.insert("");
                        state.notes[0].body.set_caret(prev);
                    }
                }
                Key::Delete => {
                    let (a, b) = state.notes[0].body.range();
                    let len = state.notes[0].body.text.len();
                    if a != b {
                        state.notes[0].body.set_selection(a, b);
                        state.notes[0].body.insert("");
                    } else if a < len {
                        let next = state.notes[0].body.text[a..].chars().next().map_or(a, |c| a + c.len_utf8());
                        state.notes[0].body.set_selection(a, next);
                        state.notes[0].body.insert("");
                        state.notes[0].body.set_caret(a);
                    }
                }
                _ => {}
            }
        }
        used
    }

    fn type_text(state: &mut State, text: &str) {
        press(state, Key::Text(text.to_string()), rune::Mods::NONE);
    }

    #[test]
    fn the_writing_point_starts_at_the_sentence_being_written() {
        assert_eq!(sentence_start("One. Two. Three.", 16), 10);
        assert_eq!(sentence_start("One. Two.", 9), 5);
        // Trailing spaces and line breaks belong to the sentence in hand.
        assert_eq!(sentence_start("One. ", 5), 0);
        assert_eq!(sentence_start("Hello.\n", 7), 0);
        // Starting in the middle of a note: only what came before the caret is earlier.
        assert_eq!(sentence_start("One. Two. Three. Four.", 6), 5);
        // Lines and block prefixes.
        assert_eq!(sentence_start("# Title\n\n- A point. Another one", 30), 20);
        assert_eq!(sentence_start("First line\nSecond line", 20), 11);
        assert_eq!(sentence_start("", 0), 0);
        assert_eq!(sentence_start("No stops here at all", 21), 0);
        assert_eq!(sentence_start("Wait… yes.", 12), 8);
    }

    #[test]
    fn earlier_writing_fades_in_three_steps_furthest_back_softest() {
        let text = "One. Two. Three. Four. Five";
        let zones = fade_zones(text, 19);
        assert_eq!(zones.len(), 3);
        assert_eq!(zones[2].0, 17..19);
        assert!(zones[2].1 > zones[1].1 && zones[1].1 > zones[0].1);
        assert_eq!(zones[0].0.start, 0);
        assert_eq!(zones[2].0.end, 19);
        assert!(zones.iter().all(|(range, _)| text.is_char_boundary(range.start) && text.is_char_boundary(range.end)));
        assert!(fade_zones(text, 0).is_empty());
    }

    #[test]
    fn typing_in_earlier_writing_moves_to_the_end_and_continues() {
        let text = "First sentence. Second sentence. ";
        let mut state = note_state(text, text.len());
        let point = state.session.keep.point(&draft_key(&state.notes[0])).unwrap();
        assert_eq!(point, 16);
        // The caret sits in the earlier sentence when the writer types.
        state.notes[0].body.set_caret(7);
        type_text(&mut state, "X");
        assert_eq!(state.notes[0].body.text, "First sentence. Second sentence. X");
        assert_eq!(state.notes[0].body.range(), (text.len() + 1, text.len() + 1));
    }

    #[test]
    fn return_in_earlier_writing_continues_at_the_end() {
        let mut state = note_state("First. Second", 13);
        state.notes[0].body.set_caret(2);
        press(&mut state, Key::Enter, rune::Mods::NONE);
        assert_eq!(state.notes[0].body.text, "First. Second
");
        assert_eq!(state.notes[0].body.range(), (14, 14));
    }

    #[test]
    fn backspace_and_delete_stop_at_the_start_of_the_current_sentence() {
        let mut state = note_state("First. Second", 13);
        assert_eq!(state.session.keep.point(&draft_key(&state.notes[0])), Some(7));
        state.notes[0].body.set_caret(7);
        assert!(press(&mut state, Key::Backspace, rune::Mods::NONE));
        assert_eq!(state.notes[0].body.text, "First. Second");
        // Delete with the caret in earlier writing does nothing.
        state.notes[0].body.set_caret(2);
        assert!(press(&mut state, Key::Delete, rune::Mods::NONE));
        assert_eq!(state.notes[0].body.text, "First. Second");
        // A selection inside the early sentence cannot be deleted.
        state.notes[0].body.set_selection(0, 5);
        assert!(press(&mut state, Key::Backspace, rune::Mods::NONE));
        assert_eq!(state.notes[0].body.text, "First. Second");
        // A selection that crosses the point deletes only its live part.
        state.notes[0].body.set_selection(3, 12);
        assert!(!press(&mut state, Key::Backspace, rune::Mods::NONE));
        assert_eq!(state.notes[0].body.text, "First. d");
    }

    #[test]
    fn copy_works_earlier_and_cut_leaves_earlier_alone() {
        let mut state = note_state("First. Second", 13);
        state.notes[0].body.set_selection(0, 5);
        // Copy is left to the field.
        assert!(!press(&mut state, Key::Command('c'), rune::Mods::CMD));
        assert_eq!(state.notes[0].body.text, "First. Second");
        // Cutting only earlier writing leaves it in place.
        assert!(press(&mut state, Key::Command('x'), rune::Mods::CMD));
        assert_eq!(state.notes[0].body.text, "First. Second");
        // Cutting across both cuts only the live part.
        state.notes[0].body.set_selection(0, 12);
        assert!(press(&mut state, Key::Command('x'), rune::Mods::CMD));
        assert_eq!(state.notes[0].body.text, "First. d");
    }

    #[test]
    fn undo_inside_the_sentence_runs_but_never_rewrites_earlier_writing() {
        let mut state = note_state("First. Second", 13);
        // A pending undo step that would rewrite earlier writing (not reachable through the
        // keyboard, which moves edits to the end) is refused and the text stands.
        state.notes[0].body.set_selection(3, 4);
        state.notes[0].body.insert("X");
        let after_insert = state.notes[0].body.text.len();
        state.notes[0].body.set_caret(after_insert);
        let before = state.notes[0].body.text.clone();
        let before_len = before.len();
        state.notes[0].body.set_caret(before_len);
        assert!(press(&mut state, Key::Command('z'), rune::Mods::CMD));
        assert_eq!(state.notes[0].body.text, before);
        // A step inside the current sentence runs as usual.
        let len = state.notes[0].body.text.len();
        state.notes[0].body.set_caret(len);
        state.notes[0].body.insert("New");
        assert_eq!(state.notes[0].body.text, format!("{before}New"));
        assert!(press(&mut state, Key::Command('z'), rune::Mods::CMD));
        assert_eq!(state.notes[0].body.text, before);
    }

    #[test]
    fn finishing_a_sentence_advances_the_point_and_the_fade() {
        let mut state = note_state("First. ", 7);
        assert_eq!(state.session.keep.point(&draft_key(&state.notes[0])), Some(0));
        // Finishing the sentence and starting the next one moves the point to its start.
        type_text(&mut state, "New");
        advance(&mut state);
        assert_eq!(state.session.keep.point(&draft_key(&state.notes[0])), Some(7));
        type_text(&mut state, ". A");
        advance(&mut state);
        assert_eq!(state.session.keep.point(&draft_key(&state.notes[0])), Some(12));
        assert_eq!(state.notes[0].body.text, "First. New. A");
        // Backspace inside the new sentence works; at its start it stops.
        assert!(!press(&mut state, Key::Backspace, rune::Mods::NONE));
        assert_eq!(state.notes[0].body.text, "First. New. ");
        assert!(press(&mut state, Key::Backspace, rune::Mods::NONE));
        assert_eq!(state.notes[0].body.text, "First. New. ");
    }

    #[test]
    fn the_option_lifts_when_turned_off_or_the_session_ends() {
        let mut state = note_state("First. Second", 13);
        assert!(is_active(&state));
        state.session.keep_going = false;
        assert!(!is_active(&state));
        assert!(fade_ranges(&state, 0).is_empty());
        state.notes[0].body.set_caret(2);
        press(&mut state, Key::Text("X".into()), rune::Mods::NONE);
        assert_eq!(state.notes[0].body.text, "FiXrst. Second");
        state.session.keep_going = true;
        state.session.finish(200.0);
        assert!(!is_active(&state));
        assert!(fade_ranges(&state, 0).is_empty());
    }

    #[test]
    fn a_caret_in_the_middle_of_a_note_keeps_later_writing_live() {
        let mut state = note_state("One. Two. Three.", 6);
        let point = state.session.keep.point(&draft_key(&state.notes[0])).unwrap();
        assert_eq!(point, 5);
        // Everything from the current sentence onward is live, including what follows.
        state.notes[0].body.set_caret(16);
        type_text(&mut state, "!");
        assert!(state.notes[0].body.text.contains("Three.!"), "{}", state.notes[0].body.text);
        // Backspace works everywhere in the live region and stops at the point.
        for _ in 0..20 {
            press(&mut state, Key::Backspace, rune::Mods::NONE);
        }
        assert_eq!(state.notes[0].body.text, "One. ");
    }

    #[test]
    fn the_setup_and_menu_copy_say_it_in_a_line() {
        assert_eq!(crate::sessions::copy::KEEP_GOING, "Keep going");
        assert!(!crate::sessions::copy::KEEP_GOING_EXPLANATION.contains("we "));
        let _ = SessionController::default();
    }
}
