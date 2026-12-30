//! Links in the writing: recognising Markdown links and bare URLs, the ⌘-click opener, pasting
//! a URL over selected words, and the small dialog that adds or edits a link.
//!
//! Behaviour follows the Mac app's `EditorLinks` in `EditorMedia.swift`: only `http`, `https`
//! and `mailto` destinations count; label escapes (`\[`, `\]`, `\\`) are kept; the URL's
//! parentheses become `%28`/`%29`.

use std::ops::Range;

use rune::{El, InputPress, Key, KeyEvent, TextEdit, Tx, col, el};

use crate::model::State;
use crate::pane::Pane;
use crate::theme::Paper;
use crate::ui;

pub const LINK_ERROR: &str = "Enter an http, https, or mailto URL.";

/// A recognised link in Markdown text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    /// The whole link: `[label](url)` for an explicit link, or the bare URL.
    pub range: Range<usize>,
    /// The glyphs a ⌘-click can land on: the label for an explicit link, the URL for a bare one.
    pub clickable: Range<usize>,
    /// The destination as written in the note.
    pub url: String,
    /// Whether this is a bare URL rather than `[label](url)`.
    pub bare: bool,
}

/// The link dialog's open state.
pub struct LinkEditor {
    pane: Pane,
    range: Range<usize>,
    /// The Markdown at that range when the dialog opened.
    original: String,
    label: String,
    pub url: TextEdit,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct LinkState {
    pub editor: Option<LinkEditor>,
    /// Set when the dialog is dismissed by a click outside or its close button, so the next poll
    /// hands the caret back to the writing.
    pub focus_after_close: Option<Pane>,
}

/// Whether `text` is a link destination the app opens: no whitespace, and an `http`, `https`
/// (with a host) or `mailto` scheme.
pub fn destination(text: &str) -> Option<String> {
    if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (scheme, rest) = text.split_once(':')?;
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => {
            let authority = rest.strip_prefix("//")?;
            let host = authority.split(['/', '?', '#']).next().unwrap_or("");
            (!host.is_empty()).then(|| text.to_string())
        }
        "mailto" => (!rest.is_empty()).then(|| text.to_string()),
        _ => None,
    }
}

/// `label` and `destination` as a Markdown link, escaping the label's brackets and backslashes
/// and the URL's parentheses, as the Mac app does.
pub fn markdown(label: &str, destination: &str) -> String {
    let mut escaped = String::with_capacity(label.len());
    for c in label.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '[' => escaped.push_str("\\["),
            ']' => escaped.push_str("\\]"),
            other => escaped.push(other),
        }
    }
    let url = destination.replace('(', "%28").replace(')', "%29");
    format!("[{escaped}]({url})")
}

/// The label of a Markdown link with its escapes undone.
pub fn unescape_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(next @ ('[' | ']' | '\\')) => out.push(next),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Consumes a backtick code span starting at `i` within `line`, returning the byte after it.
fn code_span_end(line: &str, i: usize) -> Option<usize> {
    let rest = &line[i + 1..];
    let rel = rest.find('`')?;
    (rel > 0).then(|| i + 1 + rel + 1)
}

/// A bare URL starting at `start`: end byte, or `None`.
pub fn bare_url_end(text: &str, start: usize) -> Option<usize> {
    let rest = text.get(start..)?;
    let scheme = ["https://", "http://", "mailto:"]
        .into_iter()
        .find(|scheme| {
            rest.get(..scheme.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
        })?;
    let mut end = rest.len();
    for (i, c) in rest[scheme.len()..].char_indices() {
        if c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`') {
            end = scheme.len() + i;
            break;
        }
    }
    loop {
        let part = &rest[..end];
        let Some(last) = part.chars().next_back() else { break };
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') {
            end -= last.len_utf8();
        } else if last == ')' && part.matches(')').count() > part.matches('(').count() {
            end -= 1;
        } else if last == ']' && part.matches(']').count() > part.matches('[').count() {
            end -= 1;
        } else {
            break;
        }
    }
    if end <= scheme.len() {
        return None;
    }
    let whole = &rest[..end];
    if matches!(scheme, "http://" | "https://") {
        let host = &whole[scheme.len()..];
        let host = host.split(['/', '?', '#']).next().unwrap_or("");
        if host.is_empty() {
            return None;
        }
    }
    Some(start + end)
}

/// Whether `offset` sits inside an already collected span.
fn inside(spans: &[Range<usize>], at: usize) -> bool {
    spans.iter().any(|range| range.start <= at && at < range.end)
}

/// Recognise explicit Markdown links and bare URLs outside fenced code and inline code spans.
pub fn links_in(text: &str) -> Vec<LinkSpan> {
    let mut spans: Vec<LinkSpan> = Vec::new();
    let mut in_fence = false;
    let mut offset = 0usize;
    for raw_line in text.split('\n') {
        let line_start = offset;
        let line_end = line_start + raw_line.len();
        offset = line_end + 1;
        if raw_line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || raw_line.is_empty() {
            continue;
        }
        let bytes = raw_line.as_bytes();
        let mut code: Vec<Range<usize>> = Vec::new();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                if let Some(end) = code_span_end(raw_line, i) {
                    code.push(line_start + i..line_start + end);
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
        // Explicit links: `[label](url)`, never the `![alt](ref)` of an image.
        i = 0;
        while i < bytes.len() {
            if bytes[i] == b'['
                && (i == 0 || bytes[i - 1] != b'!')
                && !inside(&code, line_start + i)
            {
                if let Some((label_end, url_end)) = link_at_bracket(raw_line, i) {
                    let url = raw_line[label_end + 2..url_end].to_string();
                    let label_start = line_start + i + 1;
                    let label_finish = line_start + label_end;
                    spans.push(LinkSpan {
                        range: line_start + i..line_start + url_end + 1,
                        clickable: label_start..label_finish,
                        url,
                        bare: false,
                    });
                    i = url_end + 1;
                    continue;
                }
            }
            i += 1;
        }
        // Bare URLs anywhere else on the line.
        i = 0;
        while i < bytes.len() {
            let excluded = inside(&code, line_start + i)
                || spans.iter().any(|span| span.range.start <= line_start + i && line_start + i < span.range.end);
            if excluded {
                i += 1;
                continue;
            }
            if let Some(end) = bare_url_end(raw_line, i) {
                let url = raw_line[i..end].to_string();
                spans.push(LinkSpan {
                    range: line_start + i..line_start + end,
                    clickable: line_start + i..line_start + end,
                    url,
                    bare: true,
                });
                i = end;
                continue;
            }
            i += 1;
        }
    }
    spans.sort_by_key(|span| span.range.start);
    spans
}

/// For a `[` at `open` in `line`, the byte index of its `]` and of the closing `)`.
pub(crate) fn link_at_bracket(line: &str, open: usize) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut i = open + 1;
    let label_start = i;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b']' => break,
            b'\n' => return None,
            _ => i += 1,
        }
    }
    if i >= bytes.len() || i == label_start {
        return None;
    }
    let label_end = i;
    if bytes.get(label_end + 1) != Some(&b'(') {
        return None;
    }
    let mut j = label_end + 2;
    let url_start = j;
    while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b')' {
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b')' || j == url_start {
        return None;
    }
    Some((label_end, j))
}

/// The link whose clickable part contains `offset`.
pub fn link_at(text: &str, offset: usize) -> Option<LinkSpan> {
    links_in(text)
        .into_iter()
        .find(|span| span.clickable.start <= offset && offset < span.clickable.end)
}

/// An explicit Markdown link whose whole range encloses `range` (the selection a ⌘K edits).
pub fn enclosing_link(text: &str, range: Range<usize>) -> Option<LinkSpan> {
    links_in(text).into_iter().find(|span| {
        !span.bare && span.range.start <= range.start && range.end <= span.range.end
    })
}

/// Whether the focused editor holds a text selection, which is when ⌘K edits a link instead of
/// opening the palette (as in the Mac app).
pub fn shortcut_targets_link(s: &State) -> bool {
    let pane = Pane::focused(s);
    pane.edit(s).is_some_and(|edit| {
        edit.focused && {
            let (a, b) = edit.range();
            a != b
        }
    })
}

/// ⌘K over selected writing: open the link dialog on the selected text, or on the link the
/// selection sits inside.
pub fn begin_from_shortcut(s: &mut State, tx: &mut Tx) -> bool {
    let pane = Pane::focused(s);
    let Some(edit) = pane.edit(s) else { return false };
    if !edit.focused {
        return false;
    }
    let (a, b) = edit.range();
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    if start == end {
        return false;
    }
    let text = edit.text.as_str();
    let (range, label, destination) = if let Some(link) = enclosing_link(text, start..end) {
        let label = unescape_label(&text[link.clickable.clone()]);
        (link.range, label, link.url)
    } else {
        (start..end, text[start..end].to_string(), String::new())
    };
    let mut url = TextEdit::new(destination);
    let len = url.text.len();
    url.set_selection(0, len);
    s.links.editor = Some(LinkEditor { pane, original: text[range.clone()].to_string(), range, label, url, error: None });
    s.sidebar_focused = false;
    // The dialog mounts with the next frame, so ask for focus once it shows.
    tx.focus_when_shown("link-url", false);
    true
}

/// Save the dialog: replace the range with `[label](url)` as one undo step, or show what a URL
/// must look like.
pub fn save(s: &mut State, tx: &mut Tx) -> bool {
    let Some(editor) = s.links.editor.as_mut() else { return false };
    let trimmed = editor.url.text.trim().to_string();
    let Some(url) = destination(&trimmed) else {
        editor.error = Some(LINK_ERROR.to_string());
        tx.focus("link-url", false);
        return false;
    };
    let Some(mut editor) = s.links.editor.take() else { return false };
    let markdown_link = markdown(&editor.label, &url);
    let pane = editor.pane;
    let inserted = if let Some(edit) = pane.edit_mut(s) {
        if edit.is_composing() {
            false
        } else {
            let len = edit.text.len();
            let start = editor.range.start.min(len);
            let end = editor.range.end.min(len);
            if start <= end
                && edit.text.is_char_boundary(start)
                && edit.text.is_char_boundary(end)
                && edit.text[start..end] == editor.original
            {
                edit.set_selection(start, end);
                edit.insert(&markdown_link);
                let caret = start + markdown_link.len();
                edit.set_selection(caret, caret);
                true
            } else {
                false
            }
        }
    } else {
        false
    };
    if inserted {
        if let Some(key) = pane.body_key(s) {
            tx.focus(key, false);
        }
    } else {
        // The note closed or changed elsewhere, or an input method is composing: keep the dialog
        // open and touch nothing.
        editor.error = Some("The note changed. Select the words again to add the link.".to_string());
        s.links.editor = Some(editor);
    }
    true
}

/// Close the dialog without changing the writing and hand the caret back to the body.
pub fn cancel(s: &mut State, tx: &mut Tx) -> bool {
    let Some(editor) = s.links.editor.take() else { return false };
    if let Some(key) = editor.pane.body_key(s) {
        tx.focus(key, false);
    }
    true
}

/// Keys inside the link dialog: Return saves, Escape cancels.
pub fn dialog_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match ev.key {
        Key::Enter if !ev.mods.shift => {
            save(s, tx);
            true
        }
        Key::Escape => cancel(s, tx),
        _ => false,
    }
}

/// The link dialog: the URL field, an error line when the destination is not allowed, and
/// Cancel / Save Link.
pub fn dialog(s: &State, p: Paper, dark: bool) -> El {
    let Some(editor) = s.links.editor.as_ref() else {
        return el();
    };
    let focused = editor.url.focused;
    let input = rune::text_input(&editor.url, ui::body_font())
        .key("link-url")
        .label("Link URL")
        .placeholder("https://…", p.muted.alpha(0.6))
        .single_line()
        .w_full()
        .min_w(0.0)
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(|s: &mut State| {
            let editor = s.links.editor.as_mut().unwrap();
            editor.error = None;
            &mut editor.url
        });
    let mut fields = col()
        .key("link-dialog-fields")
        .w_full()
        .gap(8.0)
        .child(ui::input_box(input, focused, p));
    if let Some(error) = editor.error.as_deref() {
        fields = fields.child(el().key("link-dialog-error").child(ui::error_line(error, p)));
    }
    ui::Dialog::new("link-dialog", "Link")
        .section(fields)
        .footer(
            None,
            vec![
                ui::ghost_button("Cancel", p, |s: &mut State, tx: &mut Tx| {
                    cancel(s, tx);
                }),
                ui::primary_button("Save Link", true, p, |s: &mut State, tx: &mut Tx| {
                    save(s, tx);
                }),
            ],
        )
        .on_key(dialog_key)
        .build(p, dark, |s: &mut State| {
            if let Some(editor) = s.links.editor.take() {
                s.links.focus_after_close = Some(editor.pane);
            }
        })
}

/// ⌘-click on a link in the writing: open `http`, `https` and `mailto` destinations in the
/// browser or mail app. Returns true when the press was consumed.
pub fn press_open_link(s: &mut State, pane: Pane, press: &InputPress, tx: &mut Tx) -> bool {
    let mods = press.mods();
    if !mods.cmd || mods.shift || mods.alt {
        return false;
    }
    let Some(offset) = press.glyph_offset().or_else(|| press.offset()) else {
        return false;
    };
    let Some(edit) = pane.edit(s) else { return false };
    let Some(span) = link_at(&edit.text, offset) else { return false };
    if destination(&span.url).is_none() {
        return crate::note_links::open(s, pane, &span.url, tx);
    }
    tx.open_url(&span.url).is_ok()
}

/// Pasting a copied URL over selected words turns them into a Markdown link; returns true when
/// the paste was taken.
pub fn paste_url_over_selection(s: &mut State, pane: Pane, text: &str) -> bool {
    let Some(url) = destination(text) else { return false };
    let Some(edit) = pane.edit_mut(s) else { return false };
    if edit.is_composing() {
        return false;
    }
    let (a, b) = edit.range();
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    if start == end || end > edit.text.len() || crate::images::image_selected(s, pane) {
        return false;
    }
    let Some(edit) = pane.edit_mut(s) else { return false };
    if !edit.text.is_char_boundary(start) || !edit.text.is_char_boundary(end) {
        return false;
    }
    let label = edit.text[start..end].to_string();
    let link = markdown(&label, &url);
    edit.set_selection(start, end);
    edit.insert(&link);
    let caret = start + link.len();
    edit.set_selection(caret, caret);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_allows_only_http_https_and_mailto() {
        assert_eq!(destination("https://matilde.page/a?b=c").as_deref(), Some("https://matilde.page/a?b=c"));
        assert_eq!(destination("HTTP://example.com").as_deref(), Some("HTTP://example.com"));
        assert_eq!(destination("mailto:someone@example.com").as_deref(), Some("mailto:someone@example.com"));
        assert!(destination("example.com").is_none());
        assert!(destination("file:///etc/passwd").is_none());
        assert!(destination("javascript:alert(1)").is_none());
        assert!(destination("https://example.com/a b").is_none());
        assert!(destination("https://").is_none());
        assert!(destination("mailto:").is_none());
        assert!(destination("").is_none());
    }

    #[test]
    fn markdown_escapes_label_and_url_like_the_mac_app() {
        assert_eq!(markdown("label", "https://matilde.page"), "[label](https://matilde.page)");
        assert_eq!(markdown("a [b] c\\", "https://x.test/a(b)"), "[a \\[b\\] c\\\\](https://x.test/a%28b%29)");
        assert_eq!(unescape_label("a \\[b\\] c\\\\"), "a [b] c\\");
    }

    fn at(text: &str, part: &str) -> usize {
        text.find(part).unwrap()
    }

    #[test]
    fn links_are_recognised_outside_code() {
        let text = "See [Matilde](https://matilde.page) and https://example.com/x, plus `https://code.test`.\n```\nhttps://fence.test\n```";
        let spans = links_in(text);
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert_eq!(spans[0].url, "https://matilde.page");
        assert_eq!(spans[0].clickable, at(text, "Matilde")..at(text, "Matilde") + "Matilde".len());
        assert_eq!(spans[1].url, "https://example.com/x");
        assert!(spans[1].bare);
        assert!(link_at(text, at(text, "Matilde")).is_some());
        assert!(link_at(text, at(text, "example.com/x")).is_some());
        assert!(link_at(text, at(text, "https://code.test")).is_none());
        assert!(link_at(text, at(text, "https://fence.test")).is_none());
    }

    #[test]
    fn images_are_not_links_and_an_enclosing_selection_finds_the_link() {
        let text = "![alt](.assets/a.png) [label](https://x.test)";
        let spans = links_in(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].url, "https://x.test");
        let label = at(text, "label");
        let inside = enclosing_link(text, label + 1..label + 4).unwrap();
        assert_eq!(inside.range, spans[0].range);
        assert!(enclosing_link(text, 0..4).is_none());
    }

    #[test]
    fn unicode_offsets_stay_on_char_boundaries() {
        let text = "Écrire [café ☕](https://ex.test) et https://ex.test/ü";
        for span in links_in(text) {
            assert!(text.is_char_boundary(span.range.start) && text.is_char_boundary(span.range.end));
            assert!(text.is_char_boundary(span.clickable.start) && text.is_char_boundary(span.clickable.end));
        }
        let spans = links_in(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].url, "https://ex.test");
    }

    #[test]
    fn pasting_a_url_over_words_makes_one_link_edit() {
        let mut state = State::default();
        state.notes[0].body = TextEdit::new("hello world").with_return_inserts_newline(true);
        state.notes[0].body.set_selection(6, 11);
        assert!(paste_url_over_selection(&mut state, Pane::Main, "https://example.com"));
        assert_eq!(state.notes[0].body.text, "hello [world](https://example.com)");
        assert_eq!(state.notes[0].body.range(), (34, 34));
        // Not a URL, or no selection: the paste goes on to the editor.
        assert!(!paste_url_over_selection(&mut state, Pane::Main, "just text"));
        assert!(!paste_url_over_selection(&mut state, Pane::Main, "https://example.com"));
        // Undo removes the link as one step.
        state.notes[0].body.undo();
        assert_eq!(state.notes[0].body.text, "hello world");
    }
}
