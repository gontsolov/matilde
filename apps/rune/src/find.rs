//! Find in note: a small quiet bar at the top right of the page with a match count, next and
//! previous (Return, Shift-Return, ⌘G, ⇧⌘G), a soft highlight on every match and a stronger one
//! on the current match. Case-insensitive and Unicode safe; searching runs only when the query or
//! the searched text changes, never once per frame.

use std::ops::Range;

use rune::{
    Cursor, El, Key, KeyEvent, TextHighlight, Tx, el, icon, row, text, text_input,
};

use crate::icons;
use crate::model::{Screen, State};
use crate::pane::{Pane, text_fingerprint};
use crate::theme::{Paper, ui_font};
use crate::ui;

/// Key of the current match's highlight, used to scroll it into view.
pub const CURRENT_KEY: &str = "find-current";
/// The find bar's width: a short query, the count and three small buttons.
const BAR_WIDTH: f32 = 304.0;

#[derive(Clone, PartialEq, Eq)]
struct SearchKey {
    query: String,
    rev: u64,
    len: usize,
    fingerprint: u64,
    pane: Pane,
}

pub struct FindState {
    pub open: bool,
    /// Which editor the bar searches.
    pub pane: Pane,
    pub query: rune::TextEdit,
    pub matches: Vec<Range<usize>>,
    pub current: usize,
    /// Number of searches run; used by tests to prove frames reuse the result.
    pub searches: u64,
    searched: Option<SearchKey>,
}

impl Default for FindState {
    fn default() -> Self {
        Self {
            open: false,
            pane: Pane::Main,
            query: rune::TextEdit::new(""),
            matches: Vec::new(),
            current: 0,
            searches: 0,
            searched: None,
        }
    }
}

/// The folded text with, for each folded byte, the original byte it came from (`starts` has one
/// extra entry for `text.len()`). Lowercasing per character keeps every match on a char boundary
/// of the original text.
fn fold(text: &str) -> (String, Vec<usize>) {
    let mut folded = String::with_capacity(text.len());
    let mut starts: Vec<usize> = Vec::with_capacity(text.len() + 1);
    for (index, c) in text.char_indices() {
        for lower in c.to_lowercase() {
            let at = folded.len();
            folded.push(lower);
            for _ in at..folded.len() {
                starts.push(index);
            }
        }
    }
    starts.push(text.len());
    (folded, starts)
}

/// All non-overlapping case-insensitive matches of `query` in `text`, in original byte offsets.
pub fn search(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let (haystack, starts) = fold(text);
    let (needle, _) = fold(query);
    if needle.is_empty() || needle.len() > haystack.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut from = 0usize;
    while from <= haystack.len().saturating_sub(needle.len()) {
        let Some(rel) = haystack[from..].find(&needle) else { break };
        let matched = from + rel;
        let end = matched + needle.len();
        let original_start = starts[matched];
        let original_end = starts.get(end).copied().unwrap_or(text.len());
        if original_start < original_end
            && text.is_char_boundary(original_start)
            && text.is_char_boundary(original_end)
        {
            out.push(original_start..original_end);
        }
        from = end.max(matched + 1);
    }
    out
}

fn current_key(s: &State) -> Option<SearchKey> {
    let pane = s.find.pane;
    let edit = pane.edit(s)?;
    Some(SearchKey {
        query: s.find.query.text.clone(),
        rev: edit.content_revision(),
        len: edit.text.len(),
        fingerprint: text_fingerprint(&edit.text),
        pane,
    })
}

/// Recompute the matches when the query or the searched text changed since the last search.
/// Returns true when the matches changed.
pub fn refresh(s: &mut State, _tx: &mut Tx) -> bool {
    let Some(key) = current_key(s) else {
        if s.find.searched.is_some() || !s.find.matches.is_empty() {
            s.find.searched = None;
            s.find.matches.clear();
            s.find.current = 0;
            return true;
        }
        return false;
    };
    if s.find.searched.as_ref() == Some(&key) {
        return false;
    }
    let query_changed = s.find.searched.as_ref().is_none_or(|old| old.query != key.query || old.pane != key.pane);
    let previous = s.find.matches.get(s.find.current).map(|range| range.start);
    let matches = match s.find.pane.edit(s) {
        Some(edit) => search(&edit.text, &key.query),
        None => Vec::new(),
    };
    s.find.current = if query_changed {
        0
    } else {
        previous
            .and_then(|start| matches.iter().position(|range| range.start >= start))
            .unwrap_or(0)
    };
    if matches.is_empty() {
        s.find.current = 0;
    }
    s.find.matches = matches;
    s.find.searched = Some(key);
    s.find.searches += 1;
    true
}

/// Scroll the current match into view.
pub fn reveal_current(s: &State, tx: &mut Tx) {
    if s.find.open && !s.find.matches.is_empty() {
        tx.scroll_center(CURRENT_KEY);
    }
}

/// Open the find bar for the focused editor, prefilled with the selected words when there are
/// any. A second ⌘F while it is open selects its query so typing starts a new search.
pub fn open(s: &mut State, tx: &mut Tx) {
    if s.screen != Screen::Editor || s.notes.is_empty() {
        return;
    }
    if s.find.open {
        s.find.query.set_selection(0, s.find.query.text.len());
        tx.focus("find-query", false);
        return;
    }
    let pane = Pane::focused(s);
    let selection = pane.edit(s).and_then(|edit| {
        if !edit.focused {
            return None;
        }
        let (a, b) = edit.range();
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        (start < end && end <= edit.text.len()).then(|| edit.text[start..end].trim().to_string())
    });
    s.find.open = true;
    s.find.pane = pane;
    if let Some(selected) = selection {
        if !selected.is_empty() {
            let single = selected.split_whitespace().collect::<Vec<_>>().join(" ");
            s.find.query = rune::TextEdit::new(single);
            let len = s.find.query.text.len();
            s.find.query.set_selection(0, len);
        }
    } else if !s.find.query.text.is_empty() {
        let len = s.find.query.text.len();
        s.find.query.set_selection(0, len);
    }
    s.find.searched = None;
    refresh(s, tx);
    reveal_current(s, tx);
    // The bar mounts with the next frame, so ask for focus once it shows.
    tx.focus_when_shown("find-query", false);
}

/// Close the find bar and leave the caret on the current match in the writing.
pub fn close(s: &mut State, tx: &mut Tx) {
    if !s.find.open {
        return;
    }
    refresh(s, tx);
    s.find.open = false;
    let pane = s.find.pane;
    let range = s.find.matches.get(s.find.current).cloned();
    if let Some(range) = range {
        if let Some(edit) = pane.edit_mut(s) {
            if !edit.is_composing() {
                let len = edit.text.len();
                let start = range.start.min(len);
                let end = range.end.min(len);
                if edit.text.is_char_boundary(start) && edit.text.is_char_boundary(end) {
                    edit.set_selection(start, end);
                }
            }
        }
    }
    if let Some(key) = pane.body_key(s) {
        tx.focus(key, false);
    }
}

/// Whether there is something for ⌘G / ⇧⌘G to step through.
pub fn can_step(s: &State) -> bool {
    s.find.open || !s.find.matches.is_empty()
}

/// Go to the next (`delta > 0`) or previous match, wrapping at the ends. While the bar is open
/// the current highlight moves and scrolls into view; after it closed, the match is selected in
/// the writing.
pub fn step(s: &mut State, tx: &mut Tx, delta: isize) -> bool {
    refresh(s, tx);
    let total = s.find.matches.len();
    if total == 0 {
        return false;
    }
    let next = (s.find.current as isize + delta).rem_euclid(total as isize) as usize;
    s.find.current = next;
    if s.find.open {
        reveal_current(s, tx);
    } else if let Some(range) = s.find.matches.get(next).cloned() {
        let pane = s.find.pane;
        if let Some(edit) = pane.edit_mut(s) {
            if !edit.is_composing() && range.end <= edit.text.len() {
                edit.set_selection(range.start, range.end);
            }
        }
        if let Some(key) = pane.body_key(s) {
            tx.focus(key, false);
        }
    }
    true
}

/// The keyboard shortcuts the find bar owns, tried before the rest of the editor's keys.
pub fn handle_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('g') && !ev.mods.alt && !crate::platform::extra_control(ev.mods) {
        if can_step(s) {
            step(s, tx, if ev.mods.shift { -1 } else { 1 });
            return true;
        }
    }
    false
}

/// Soft highlights for every match, the current one stronger and keyed for scrolling.
pub fn highlights(s: &State, pane: Pane, p: Paper) -> Vec<TextHighlight> {
    if !s.find.open || s.find.pane != pane || s.find.matches.is_empty() {
        return Vec::new();
    }
    s.find
        .matches
        .iter()
        .enumerate()
        .map(|(index, range)| {
            if index == s.find.current {
                TextHighlight::new(range.clone(), p.accent.alpha(0.34))
                    .pad(1.5)
                    .radius(3.5)
                    .vpad(1.0)
                    .ring(p.accent.alpha(0.55), 1.0)
                    .key(CURRENT_KEY)
            } else {
                TextHighlight::new(range.clone(), p.accent.alpha(0.15))
                    .pad(1.5)
                    .radius(3.5)
                    .vpad(1.0)
            }
        })
        .collect()
}

fn small_button(
    glyph: &'static rune::Icon,
    label: &'static str,
    help: &'static str,
    enabled: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let button = el()
        .size(24.0, 24.0)
        .center()
        .radius(6.0)
        .label(label)
        .child(icon(glyph, 15.0).color(if enabled { p.muted } else { p.muted.alpha(0.4) }));
    let button = button.preserve_focus_on_press(true);
    if enabled {
        button
            .hover(p.ink.alpha(0.07))
            .cursor(Cursor::Pointer)
            .help(crate::platform::keys(help).into_owned())
            .on_press(on_press)
    } else {
        button.help(crate::platform::keys(help).into_owned())
    }
}

/// The find bar: quiet paper card pinned to the top right of the page.
pub fn bar(s: &State, p: Paper) -> El {
    if !s.find.open {
        return el();
    }
    let query = s.find.query.text.as_str();
    let count = if query.is_empty() {
        String::new()
    } else if s.find.matches.is_empty() {
        "No matches".to_string()
    } else {
        format!("{} of {}", s.find.current.min(s.find.matches.len() - 1) + 1, s.find.matches.len())
    };
    let has_matches = !s.find.matches.is_empty();
    let field = text_input(&s.find.query, ui_font(13.0, 400.0))
        .key("find-query")
        .label("Find in note")
        .placeholder("Find", p.muted.alpha(0.55))
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(|s: &mut State| &mut s.find.query)
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            refresh(s, tx);
            reveal_current(s, tx);
        })
        .on_input_key(|s: &mut State, ev: &KeyEvent, tx: &mut Tx| match ev.key {
            Key::Enter => {
                step(s, tx, if ev.mods.shift { -1 } else { 1 });
                true
            }
            Key::Escape => {
                close(s, tx);
                true
            }
            _ => false,
        });

    ui::floating(
        ui::menu_shadow(row(), p)
            .key("find-bar")
            .pin(None, Some(54.0), Some(22.0), None)
            .w(BAR_WIDTH)
            .center_y()
            .gap(4.0)
            .pl(12.0)
            .pr(6.0)
            .py(6.0)
            .radius(ui::RADIUS_LG)
            .fill(p.card)
            .border(1.0, p.ink.alpha(0.11))
            .child(icon(&icons::SEARCH, 14.0).color(p.muted.alpha(0.8)))
            .child(field)
            .child(
                text(count)
                    .font(ui::subtle_hint_font())
                    .color(p.muted)
                    .min_w(52.0),
            )
            .child(small_button(
                &icons::CHEVRON_UP,
                "Previous match",
                "Previous match · ⇧Return",
                has_matches,
                p,
                |s, tx| {
                    step(s, tx, -1);
                },
            ))
            .child(small_button(
                &icons::CHEVRON_DOWN,
                "Next match",
                "Next match · Return",
                has_matches,
                p,
                |s, tx| {
                    step(s, tx, 1);
                },
            ))
            .child(small_button(
                &icons::CLOSE,
                "Close find",
                "Close find · Esc",
                true,
                p,
                |s, tx| close(s, tx),
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::State;

    #[test]
    fn search_is_case_insensitive_and_unicode_safe() {
        let text = "Café café CAFÉ naïve";
        let hits = search(text, "café");
        assert_eq!(hits.len(), 3, "{hits:?}");
        for hit in &hits {
            assert!(text.is_char_boundary(hit.start) && text.is_char_boundary(hit.end));
        }
        assert_eq!(&text[hits[0].clone()], "Café");
        assert_eq!(&text[hits[1].clone()], "café");
        assert_eq!(&text[hits[2].clone()], "CAFÉ");
        assert_eq!(search(text, "NAÏVE").len(), 1);
        assert_eq!(search("Über alles", "ÜBER").len(), 1);
        assert_eq!(search("日本語 テスト", "テスト"), vec![10..19]);
    }

    #[test]
    fn search_finds_every_match_in_order() {
        let text = "one two one three one";
        let hits = search(text, "one");
        assert_eq!(hits, vec![0..3, 8..11, 18..21]);
        assert!(search(text, "").is_empty());
        assert!(search(text, "zzz").is_empty());
        // An emoji and combining characters stay intact.
        let emoji = "a 🎉 b 🎉";
        let hits = search(emoji, "🎉");
        assert_eq!(hits.len(), 2);
        assert_eq!(&emoji[hits[1].clone()], "🎉");
    }

    fn editor_state(body: &str) -> State {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.active = 0;
        state.notes[0].body = rune::TextEdit::new(body).with_return_inserts_newline(true);
        state
    }

    fn runtime(state: State) -> rune::Runtime<State> {
        fn view(_: &State, _: &mut rune::Cx<State>) -> El {
            el()
        }
        let mut runtime = rune::Runtime::new(state, view, (900.0, 640.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime
    }

    #[test]
    fn refresh_runs_only_when_the_query_or_text_changes() {
        let mut runtime = runtime(editor_state("alpha beta alpha"));
        runtime.update(|state, tx| {
            state.find.open = true;
            state.find.query = rune::TextEdit::new("alpha");
            assert!(refresh(state, tx));
            assert_eq!(state.find.matches, vec![0..5, 11..16]);
            assert_eq!(state.find.searches, 1);
            for _ in 0..25 {
                assert!(!refresh(state, tx));
            }
            assert_eq!(state.find.searches, 1, "repeated frames must not search again");
            let end = state.notes[0].body.text.len();
            state.notes[0].body.set_caret(end);
            state.notes[0].body.insert(" alpha");
            assert!(refresh(state, tx));
            assert_eq!(state.find.matches.len(), 3);
            assert_eq!(state.find.searches, 2);
        });
    }

    #[test]
    fn stepping_wraps_and_escape_selects_the_current_match() {
        let mut runtime = runtime(editor_state("one two one three one"));
        runtime.update(|state, tx| {
            state.find.pane = Pane::Main;
            open(state, tx);
            assert!(state.find.open);
            state.find.query = rune::TextEdit::new("one");
            refresh(state, tx);
            assert_eq!(state.find.matches.len(), 3);
            assert_eq!(state.find.current, 0);
            assert!(step(state, tx, 1));
            assert_eq!(state.find.current, 1);
            assert!(step(state, tx, 1));
            assert_eq!(state.find.current, 2);
            assert!(step(state, tx, 1));
            assert_eq!(state.find.current, 0);
            assert!(step(state, tx, -1));
            assert_eq!(state.find.current, 2);
            close(state, tx);
            assert!(!state.find.open);
            assert_eq!(state.notes[0].body.range(), (18, 21));
        });
    }

    #[test]
    fn opening_prefills_the_query_from_the_selected_words() {
        let mut runtime = runtime(editor_state("golden hours and quiet winds"));
        runtime.update(|state, tx| {
            state.notes[0].body.focused = true;
            state.notes[0].body.set_selection(7, 12);
            open(state, tx);
            assert_eq!(state.find.query.text, "hours");
            assert_eq!(state.find.matches, vec![7..12]);
            assert_eq!(state.find.query.range(), (0, 5));
        });
    }
}
