//! Placeholders: a spot in the writing to come back to.
//!
//! "I don't know yet what goes here, but I know what comes after." A placeholder is plain text in
//! the Markdown, [TK the bit about the storm], with TK being the old newsroom mark for "to come".
//! On the page the brackets are gone: only the words show, in pencil, with a line drawn under
//! them. Typing TK and a space starts one, Return steps out of it, and a click takes the whole of
//! it so the next key writes in its place.

use std::ops::Range;

use rune::{Color, Cx, El, Key, KeyEvent, LineCap, Shape, Span, TextEdit, TextHighlight, Tx, canvas, el};

use crate::markdown::StyledMarkdown;
use crate::model::{Screen, State};
use crate::theme::Paper;

const OPEN: &str = "[TK";
/// Shown in pencil while a placeholder has no words of its own.
pub const EMPTY: &str = "to\u{a0}come";

/// One placeholder, in bytes of the note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    /// All of it, brackets included.
    pub range: Range<usize>,
    /// The words that say what belongs there.
    pub hint: Range<usize>,
}

impl Gap {
    fn moved(self, by: usize) -> Gap {
        Gap {
            range: self.range.start + by..self.range.end + by,
            hint: self.hint.start + by..self.hint.end + by,
        }
    }

    fn holds(&self, at: usize) -> bool {
        at > self.range.start && at < self.range.end
    }
}

#[derive(Default)]
pub struct GapState {
    /// A placeholder the last click took whole; clicking it again puts the caret in its words.
    taken: Option<Range<usize>>,
    /// Where TK last became a placeholder, so undoing that and pressing space again leaves TK be.
    started: Option<usize>,
}

/// The placeholder opening at byte "at" of a line.
pub fn gap_at(line: &str, at: usize) -> Option<Gap> {
    let rest = line.get(at..)?.strip_prefix(OPEN)?;
    let words = at + OPEN.len();
    let close = words + rest.find(']')?;
    let hint = match line.as_bytes()[words] {
        b']' => words,
        b' ' => words + 1,
        _ => return None,
    };
    // [TK words](address) is an ordinary link.
    if line[close + 1..].starts_with('(') {
        return None;
    }
    Some(Gap { range: at..close + 1, hint: hint..close })
}

/// Every placeholder in the note, leaving code alone.
pub fn gaps_in(text: &str) -> Vec<Gap> {
    let mut found = Vec::new();
    if !text.contains(OPEN) {
        return found;
    }
    let (mut fenced, mut start) = (false, 0);
    for line in text.split('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            let mut at = 0;
            while let Some(next) = line[at..].find(['[', '`']) {
                at += next;
                if line.as_bytes()[at] == b'`' {
                    at = line[at + 1..].find('`').map_or(at + 1, |end| at + end + 2);
                } else if let Some(gap) = gap_at(line, at) {
                    at = gap.range.end;
                    found.push(gap.moved(start));
                } else {
                    at += 1;
                }
            }
        }
        start += line.len() + 1;
    }
    found
}

/// A line of the note with its placeholders reduced to their words.
pub fn without_brackets(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut from = 0;
    for gap in gaps_in(line) {
        out.push_str(&line[from..gap.range.start]);
        let hint = line[gap.hint].trim();
        out.push_str(if hint.is_empty() { "…" } else { hint });
        from = gap.range.end;
    }
    out.push_str(&line[from..]);
    out
}

/// "1 placeholder still open", for the moments a note leaves Matilde.
pub fn reminder(text: &str) -> Option<String> {
    match gaps_in(text).len() {
        0 => None,
        1 => Some("1 placeholder still open".into()),
        count => Some(format!("{count} placeholders still open")),
    }
}

/// How a placeholder reads on the page. "line_start" is where the line begins in the note.
pub fn style(line: &str, line_start: usize, gap: &Gap, p: Paper, out: &mut StyledMarkdown) {
    let gap = gap.clone().moved(line_start);
    let empty = line[gap.hint.start - line_start..gap.hint.end - line_start].trim().is_empty();
    // A little room inside the pencilled patch, and a ghost of a word while there is none.
    crate::markdown::replace_marker(out, gap.range.start..gap.hint.start, "\u{202f}");
    out.replacements.push((
        gap.hint.end..gap.range.end,
        if empty { format!("{EMPTY}\u{202f}") } else { "\u{202f}".into() },
    ));
    let pencil = Span::new(gap.range.start, gap.range.end).italic();
    if empty {
        out.spans.push(pencil.color(p.muted.alpha(0.55)));
    } else {
        out.spans.push(pencil.color(p.accent.alpha(0.86)));
    }
    out.gaps.push(gap);
}

pub fn mark_key(field: &str, index: usize) -> String {
    format!("gap-{field}-{index}")
}

/// The pencilled patch behind each placeholder. Its key also says where it is on the page.
pub fn highlights<'a>(field: &'a str, gaps: &'a [Gap], p: Paper) -> impl Iterator<Item = TextHighlight> + 'a {
    gaps.iter().enumerate().map(move |(index, gap)| {
        TextHighlight::new(gap.range.clone(), p.accent.alpha(0.07))
            .pad(1.0)
            .radius(5.0)
            .key(mark_key(field, index))
    })
}

/// A line drawn by hand: never quite straight, and a little different every time.
fn pencil_line(width: f32, seed: usize, color: Color) -> El {
    let wobble = |step: usize| {
        let turn = (step * 7 + seed * 13) as f32;
        (turn * 0.9).sin() * 0.7 + (turn * 0.37).cos() * 0.5
    };
    let steps = (width / 16.0).ceil().max(2.0) as usize;
    let along = |lift: f32, from: f32, to: f32, offset: usize| -> Vec<[f32; 2]> {
        (0..=steps)
            .map(|step| {
                let t = step as f32 / steps as f32;
                [from + (to - from) * t, 3.0 + lift - t * 0.8 + wobble(step + offset)]
            })
            .collect()
    };
    canvas(
        Shape::new()
            .stroke_with(along(0.0, 1.0, width - 1.0, 0), false, 1.3, LineCap::Round, color.alpha(color.a * 0.75))
            .stroke_with(along(0.9, width * 0.12, width * 0.94, 5), false, 0.8, LineCap::Round, color.alpha(color.a * 0.4)),
    )
    .size(width, 7.0)
}

/// "input" with a pencil line under each placeholder that fits on one line.
pub fn with_pencil(input: El, field: &str, gaps: &[Gap], line_height: f32, cx: &Cx<State>, p: Paper) -> El {
    if gaps.is_empty() {
        return input;
    }
    let stack_key = format!("{field}-pencil");
    let origin = cx.layout(&stack_key);
    let mut stack = el().key(stack_key).w_full();
    for (index, gap) in gaps.iter().enumerate() {
        let (Some(origin), Some(rect)) = (origin, cx.layout(&mark_key(field, index))) else { continue };
        if rect[3] > line_height * 1.6 || rect[2] < 8.0 {
            continue;
        }
        stack = stack.child(
            pencil_line(rect[2], gap.range.len() + index, p.accent.alpha(0.6))
                .key(format!("{field}-pencil-{index}"))
                .instant_entrances()
                .absolute(rect[0] - origin[0], rect[1] - origin[1] + rect[3] - 4.0),
        );
    }
    stack.child(input)
}

fn in_code(text: &str, at: usize) -> bool {
    let start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let fences = text[..start].lines().filter(|line| line.trim_start().starts_with("```")).count();
    fences % 2 == 1 || text[start..at].matches('`').count() % 2 == 1
}

/// Turn "range" into a placeholder: selected words become its words, and with none the caret
/// waits inside. One step to undo.
pub fn insert(edit: &mut TextEdit, range: Range<usize>) {
    let words = edit.text[range.clone()].trim().to_string();
    let words = if words.contains(['\n', ']']) { None } else { Some(words) };
    let Some(words) = words else { return };
    edit.set_selection(range.start, range.end);
    edit.insert(&format!("{OPEN} {words}]"));
    let inside = range.start + OPEN.len() + 1;
    let caret = if words.is_empty() { inside } else { inside + words.len() + 1 };
    edit.set_selection(caret, caret);
}

/// Keys that belong to placeholders. True when the key was used.
pub fn handle_key(state: &mut GapState, edit: &mut TextEdit, ev: &KeyEvent) -> bool {
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }
    let (from, to) = edit.range();
    if from != to {
        state.started = None;
        return false;
    }
    match &ev.key {
        Key::Text(typed) if typed == " " => {
            let Some(start) = edit.text[..from].strip_suffix("TK").map(str::len) else { return false };
            let before = edit.text[..start].chars().next_back();
            let opens = before.is_none_or(|c| c.is_whitespace() || "([{\u{201c}\u{2018}\u{201e}\"'—–".contains(c));
            if !opens || in_code(&edit.text, start) || state.started.take() == Some(start) {
                return false;
            }
            // [TK typed by hand gets its other bracket.
            let start = if edit.text[..start].ends_with('[') { start - 1 } else { start };
            edit.set_selection(start, from);
            edit.insert(&format!("{OPEN} ]"));
            let inside = start + OPEN.len() + 1;
            edit.set_selection(inside, inside);
            state.started = Some(start);
            true
        }
        Key::Enter | Key::Tab if !ev.mods.shift => {
            let Some(gap) = gaps_in(&edit.text).into_iter().find(|gap| gap.holds(from)) else { return false };
            edit.set_selection(gap.range.end, gap.range.end);
            true
        }
        Key::Text(typed) if typed == "]" => {
            let Some(gap) = gaps_in(&edit.text).into_iter().find(|gap| gap.hint.end == from) else { return false };
            edit.set_selection(gap.range.end, gap.range.end);
            true
        }
        Key::Backspace => {
            let gaps = gaps_in(&edit.text);
            let start_of = gaps.iter().find(|gap| gap.hint.start == from);
            let after = gaps.iter().find(|gap| gap.range.end == from);
            if let Some(gap) = start_of {
                // Nothing left to erase inside, so the placeholder itself goes; its words stay.
                let words = edit.text[gap.hint.clone()].to_string();
                edit.set_selection(gap.range.start, gap.range.end);
                edit.insert(&words);
                edit.set_selection(gap.range.start, gap.range.start);
                true
            } else if let Some(gap) = after {
                // From outside it is one thing: the first press takes it, the second removes it.
                edit.set_selection(gap.range.start, gap.range.end);
                true
            } else {
                false
            }
        }
        _ => false,
    }
}

/// After a click: the first one on a placeholder takes all of it, ready to be written over.
pub fn clicked(s: &mut State) -> bool {
    let taken = s.gaps.taken.take();
    let Some(note) = s.notes.get_mut(s.active) else { return false };
    let (from, to) = note.body.range();
    if from != to {
        return false;
    }
    let Some(gap) = gaps_in(&note.body.text).into_iter().find(|gap| gap.holds(from)) else { return false };
    if taken.as_ref() == Some(&gap.range) {
        return true;
    }
    note.body.set_selection(gap.range.start, gap.range.end);
    s.gaps.taken = Some(gap.range);
    true
}

/// Whether exactly one placeholder is selected, which is about writing and not about comments.
pub fn selected(edit: &TextEdit) -> bool {
    let (from, to) = edit.range();
    from < to && gap_at(&edit.text, from).is_some_and(|gap| gap.range == (from..to))
}

fn note_open(s: &State) -> bool {
    s.screen == Screen::Editor && !s.notes.is_empty()
}

/// Leave a placeholder at the caret, or make one of the selected words.
pub fn insert_at_caret(s: &mut State, tx: &mut Tx) {
    s.palette_open = false;
    s.more_menu_open = false;
    if !note_open(s) {
        return;
    }
    let note = &mut s.notes[s.active];
    let (from, to) = note.body.range();
    let inside = gaps_in(&note.body.text).into_iter().any(|gap| gap.holds(from) || gap.holds(to));
    if !inside && !in_code(&note.body.text, from) {
        insert(&mut note.body, from..to);
    }
    tx.focus(format!("body-{}", note.id), false);
}

/// Take the placeholder at "index" and bring it to the middle of the page.
pub fn take(s: &mut State, index: usize, tx: &mut Tx) {
    let Some(note) = s.notes.get_mut(s.active) else { return };
    let Some(gap) = gaps_in(&note.body.text).into_iter().nth(index) else { return };
    note.body.set_selection(gap.range.start, gap.range.end);
    s.gaps.taken = Some(gap.range);
    let field = format!("body-{}", note.id);
    tx.animated();
    tx.scroll_center(mark_key(&field, index));
    tx.focus(field, false);
}

/// The next placeholder after the caret, starting over at the end of the note.
pub fn next(s: &mut State, tx: &mut Tx) {
    s.palette_open = false;
    s.more_menu_open = false;
    if !note_open(s) {
        return;
    }
    let body = &s.notes[s.active].body;
    let gaps = gaps_in(&body.text);
    if gaps.is_empty() {
        s.set_notice("No placeholders in this note");
        return;
    }
    let (from, to) = body.range();
    let past = if from == to { from } else { from + 1 };
    let index = gaps.iter().position(|gap| gap.range.start >= past).unwrap_or(0);
    take(s, index, tx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key) -> KeyEvent {
        KeyEvent { key, mods: rune::Mods::NONE }
    }

    fn words(text: &str) -> Vec<&str> {
        gaps_in(text).into_iter().map(|gap| &text[gap.hint]).collect()
    }

    fn typed(edit: &mut TextEdit, state: &mut GapState, copy: &str) {
        for letter in copy.chars() {
            if !handle_key(state, edit, &key(Key::Text(letter.to_string()))) {
                edit.insert(&letter.to_string());
            }
        }
    }

    #[test]
    fn placeholders_are_found_outside_code_and_links() {
        let text = "[TK] a [TK der Sturm, Übergang] b `[TK no]` [TK](x) [TKO x]\n```\n[TK no]\n```\n[TK last]";
        assert_eq!(words(text), ["", "der Sturm, Übergang", "last"]);
        assert_eq!(without_brackets("Then [TK the storm] and [TK ]."), "Then the storm and ….");
        assert_eq!(reminder("none"), None);
        assert_eq!(reminder(text).as_deref(), Some("3 placeholders still open"));
    }

    #[test]
    fn tk_and_a_space_starts_one_and_return_steps_out() {
        let (mut edit, mut state) = (TextEdit::new(""), GapState::default());
        typed(&mut edit, &mut state, "Then TK the storm");
        assert_eq!(edit.text, "Then [TK the storm]");
        assert!(handle_key(&mut state, &mut edit, &key(Key::Enter)));
        typed(&mut edit, &mut state, " and home. ATK now");
        assert_eq!(edit.text, "Then [TK the storm] and home. ATK now");
        assert!(!handle_key(&mut state, &mut edit, &key(Key::Enter)));
    }

    #[test]
    fn undoing_a_placeholder_keeps_the_letters_tk() {
        let (mut edit, mut state) = (TextEdit::new(""), GapState::default());
        typed(&mut edit, &mut state, "TK ");
        assert_eq!(edit.text, "[TK ]");
        edit.undo();
        assert_eq!(edit.text, "TK");
        edit.set_selection(2, 2);
        typed(&mut edit, &mut state, " Maxx");
        assert_eq!(edit.text, "TK Maxx");
    }

    #[test]
    fn backspace_treats_it_as_one_thing_from_outside() {
        let (mut edit, mut state) = (TextEdit::new("a [TK b]"), GapState::default());
        edit.set_selection(8, 8);
        assert!(handle_key(&mut state, &mut edit, &key(Key::Backspace)));
        assert_eq!(edit.range(), (2, 8));
        assert!(selected(&edit));
        edit.set_selection(6, 6);
        assert!(handle_key(&mut state, &mut edit, &key(Key::Backspace)));
        assert_eq!(edit.text, "a b");
    }

    #[test]
    fn selected_words_become_the_placeholder() {
        let mut edit = TextEdit::new("the storm passed");
        insert(&mut edit, 4..9);
        assert_eq!(edit.text, "the [TK storm] passed");
        assert_eq!(edit.range(), (14, 14));
    }
}
