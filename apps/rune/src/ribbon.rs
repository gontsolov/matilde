//! A ribbon left between the pages: where you stopped, and a line to yourself about what comes
//! next. It lies across the note under the paragraph you were in, hangs out of the note's card on
//! Home, and opening the note goes straight to it. One per note, and never part of the Markdown.

use std::collections::HashMap;

use rune::{Color, Cursor, El, Key, KeyEvent, LineCap, LineWidgetHeight, Shape, TextEdit, Tx, canvas, el, icon, row, text, text_input};
use serde::{Deserialize, Serialize};

use crate::comments::{AnchoredPassage, CommentAnchor, TextEditDelta, paragraph_range, relocate, track};
use crate::icons;
use crate::model::{Note, Screen, State};
use crate::theme::{Paper, serif};
use crate::workspace::Workspace;

pub const MENU_TITLE: &str = "Leave a Ribbon";
const TAKE_OUT: &str = "Take Out the Ribbon";
const PROMPT: &str = "What comes next?";
const STORED: &str = "ribbon:";
const HEIGHT: f32 = 46.0;

pub struct Ribbon {
    anchor: CommentAnchor,
    pub words: TextEdit,
}

#[derive(Default)]
pub struct Ribbons {
    /// By draft, or by the note's own number where there is no workspace.
    kept: HashMap<String, Ribbon>,
    /// The note that was just opened and still has to go to its ribbon.
    arriving: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    location: usize,
    length: usize,
    quote: String,
    prefix: String,
    suffix: String,
    words: String,
}

fn name(note: &Note) -> String {
    if note.draft_id.is_empty() { format!("note-{}", note.id) } else { note.draft_id.clone() }
}

fn color(dark: bool) -> Color {
    if dark { Color::srgb_u8(172, 96, 80) } else { Color::srgb_u8(168, 76, 60) }
}

pub fn is_dark(p: Paper) -> bool {
    p.ink.r > p.bg.r
}

impl Ribbons {
    /// What this window knows is stored; another window may have moved a ribbon since.
    pub fn load(&mut self, workspace: &Workspace) {
        let Ok(stored) = workspace.states_starting_with(STORED) else { return };
        self.kept.retain(|_, ribbon| ribbon.words.focused);
        for (draft, value) in stored {
            let Ok(ribbon) = serde_json::from_str::<Stored>(&value) else { continue };
            self.kept.entry(draft).or_insert_with(|| Ribbon {
                anchor: CommentAnchor {
                    location: ribbon.location,
                    length: ribbon.length,
                    quote: ribbon.quote,
                    prefix: ribbon.prefix,
                    suffix: ribbon.suffix,
                },
                words: TextEdit::new(ribbon.words),
            });
        }
    }

    pub fn of(&self, note: &Note) -> Option<&Ribbon> {
        self.kept.get(&name(note))
    }

    /// Lay a ribbon under the paragraph that ends at "at".
    pub fn lay(&mut self, note: &Note, at: usize, words: &str) {
        let start = note.body.text[..at].rfind('\n').map_or(0, |index| index + 1);
        let mut anchor = CommentAnchor::default();
        anchor.apply_range(start..at, &note.body.text);
        self.kept.insert(name(note), Ribbon { anchor, words: TextEdit::new(words) });
    }

    fn store(&self, workspace: Option<&Workspace>, draft: &str) {
        let Some(workspace) = workspace else { return };
        let value = self.kept.get(draft).and_then(|ribbon| {
            let anchor = &ribbon.anchor;
            serde_json::to_string(&Stored {
                location: anchor.location,
                length: anchor.length,
                quote: anchor.quote.clone(),
                prefix: anchor.prefix.clone(),
                suffix: anchor.suffix.clone(),
                words: ribbon.words.text.clone(),
            })
            .ok()
        });
        if let Err(error) = workspace.set_state(&format!("{STORED}{draft}"), &value.unwrap_or_default()) {
            eprintln!("Matilde: could not keep the ribbon: {error}");
        }
    }

    /// Follow an edit made in the note.
    pub fn follow(&mut self, note: &Note, edit: &TextEditDelta, body: &str, workspace: Option<&Workspace>) {
        let draft = name(note);
        let Some(ribbon) = self.kept.get_mut(&draft) else { return };
        let before = ribbon.anchor.clone();
        ribbon.anchor = track(&ribbon.anchor, edit, body);
        if ribbon.anchor != before {
            self.store(workspace, &draft);
        }
    }

    pub fn arriving(&self) -> bool {
        self.arriving.is_some()
    }

    /// A note with a ribbon opens at it. The text may have changed while it was closed.
    pub fn opening(&mut self, note: &Note) {
        let draft = name(note);
        self.arriving = None;
        if let Some(ribbon) = self.kept.get_mut(&draft) {
            if let Some(range) = relocate(&ribbon.anchor, &note.body.text) {
                ribbon.anchor.apply_range(range, &note.body.text);
            }
            self.arriving = Some(draft);
        }
    }
}

/// The end of the line the ribbon lies under.
fn line_end(ribbon: &Ribbon, body: &str) -> usize {
    let mut at = (ribbon.anchor.location + ribbon.anchor.length).min(body.len());
    while !body.is_char_boundary(at) {
        at -= 1;
    }
    body[at..].find('\n').map_or(body.len(), |end| at + end)
}

fn field_key(note: &Note) -> String {
    format!("ribbon-words-{}", note.id)
}

fn strip_key(note: &Note) -> String {
    format!("ribbon-{}", note.id)
}

/// Bring a note that was just opened to its ribbon, with the caret at the end of the paragraph.
pub fn arrive(s: &mut State, tx: &mut Tx) {
    if s.screen != Screen::Editor || s.ribbons.arriving.is_none() {
        return;
    }
    let draft = s.ribbons.arriving.take();
    let Some(note) = s.notes.get_mut(s.active) else { return };
    if draft != Some(name(note)) {
        return;
    }
    let Some(ribbon) = s.ribbons.kept.get(&name(note)) else { return };
    let caret = line_end(ribbon, &note.body.text);
    note.body.set_selection(caret, caret);
    tx.focus(format!("body-{}", note.id), false);
    tx.scroll_center(strip_key(note));
}

pub fn menu_title(s: &State) -> &'static str {
    let here = s.notes.get(s.active).is_some_and(|note| {
        s.ribbons.of(note).is_some_and(|ribbon| {
            let end = line_end(ribbon, &note.body.text);
            paragraph(note).is_some_and(|range| range.end == end)
        })
    });
    if here { TAKE_OUT } else { MENU_TITLE }
}

/// The paragraph the caret is in, or the last one with words before it.
fn paragraph(note: &Note) -> Option<std::ops::Range<usize>> {
    let body = &note.body.text;
    let mut at = note.body.range().1.min(body.len());
    loop {
        let start = body[..at].rfind('\n').map_or(0, |index| index + 1);
        let end = body[at..].find('\n').map_or(body.len(), |index| at + index);
        if !body[start..end].trim().is_empty() {
            return paragraph_range(body, start.max(at.min(end))).or(Some(start..end)).map(|range| range.start..end);
        }
        if start == 0 {
            return None;
        }
        at = start - 1;
    }
}

/// Leave the ribbon at the caret, bringing it along from wherever it was; or take it out when it
/// is already here.
pub fn leave(s: &mut State, tx: &mut Tx) {
    s.palette_open = false;
    s.more_menu_open = false;
    if s.screen != Screen::Editor {
        return;
    }
    if menu_title(s) == TAKE_OUT {
        take_out(s, tx);
        return;
    }
    let Some(note) = s.notes.get(s.active) else { return };
    let Some(range) = paragraph(note) else { return };
    let mut anchor = CommentAnchor::default();
    anchor.apply_range(range, &note.body.text);
    let draft = name(note);
    let words = s.ribbons.kept.remove(&draft).map(|old| old.words.text.clone()).unwrap_or_default();
    let mut words = TextEdit::new(words);
    words.set_selection(0, words.text.len());
    s.ribbons.kept.insert(draft.clone(), Ribbon { anchor, words });
    s.ribbons.store(s.workspace.as_ref(), &draft);
    tx.focus(field_key(note), false);
}

pub fn take_out(s: &mut State, tx: &mut Tx) {
    let Some(note) = s.notes.get(s.active) else { return };
    let draft = name(note);
    s.ribbons.kept.remove(&draft);
    s.ribbons.store(s.workspace.as_ref(), &draft);
    tx.focus(format!("body-{}", note.id), false);
}

fn words_mut(s: &mut State) -> Option<&mut TextEdit> {
    let draft = name(s.notes.get(s.active)?);
    s.ribbons.kept.get_mut(&draft).map(|ribbon| &mut ribbon.words)
}

/// A short length of ribbon with its end cut to a swallowtail.
fn cloth(length: f32, width: f32, upright: bool, color: Color) -> El {
    let turn = |x: f32, y: f32| if upright { [y, x] } else { [x, y] };
    let notch = width * 0.5;
    let shape = Shape::new()
        .fill(
            vec![
                turn(0.0, 0.0),
                turn(length, 0.0),
                turn(length - notch, width / 2.0),
                turn(length, width),
                turn(0.0, width),
            ],
            color,
        )
        // The woven edges catch a little less light.
        .stroke_with(vec![turn(0.0, 1.6), turn(length - 2.4, 1.6)], false, 0.7, LineCap::Butt, Color::BLACK.alpha(0.16))
        .stroke_with(
            vec![turn(0.0, width - 1.6), turn(length - 2.4, width - 1.6)],
            false,
            0.7,
            LineCap::Butt,
            Color::BLACK.alpha(0.16),
        );
    let [w, h] = turn(length, width);
    canvas(shape).size(w, h)
}

/// The ribbon across the page, for the note's text field.
pub fn widget(s: &State, note: &Note, p: Paper) -> Option<(usize, LineWidgetHeight, El)> {
    let ribbon = s.ribbons.of(note)?;
    let color = color(is_dark(p));
    let words = text_input(&ribbon.words, serif(16.0, 400.0, 22.0).italic())
        .key(field_key(note))
        .label(PROMPT)
        .placeholder(PROMPT, p.muted.alpha(0.55))
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(p.muted)
        .caret(color, color.alpha(0.18))
        .on_edit_opt(|s: &mut State| words_mut(s))
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            if let Some(draft) = s.notes.get(s.active).map(name) {
                s.ribbons.store(s.workspace.as_ref(), &draft);
            }
        })
        .on_input_key(|s: &mut State, ev: &KeyEvent, tx: &mut Tx| {
            if !matches!(ev.key, Key::Enter | Key::Tab) {
                return false;
            }
            if let Some(note) = s.notes.get(s.active) {
                tx.focus(format!("body-{}", note.id), false);
            }
            true
        });
    let strip = row()
        .key(strip_key(note))
        .w_full()
        .h(HEIGHT)
        .pt(16.0)
        .gap(12.0)
        .center_y()
        .cursor(Cursor::Text)
        .child(cloth(44.0, 12.0, false, color))
        .child(words)
        .child(
            el()
                .key("ribbon-take-out")
                .size(24.0, 24.0)
                .center()
                .radius(7.0)
                .hover(p.ink.alpha(0.06))
                .cursor(Cursor::Pointer)
                .role("button")
                .label(TAKE_OUT)
                .help(TAKE_OUT)
                .on_press(|s: &mut State, tx: &mut Tx| take_out(s, tx))
                .child(icon(&icons::CLOSE, 13.0).color(p.muted.alpha(0.55))),
        );
    Some((line_end(ribbon, &note.body.text), LineWidgetHeight::Fixed(HEIGHT), strip))
}

/// The end of the ribbon hanging over the top of a note's card.
pub fn hanging(p: Paper) -> El {
    cloth(38.0, 13.0, true, color(is_dark(p)))
}

/// The line to yourself, as a note's card shows it.
pub fn line(ribbon: &Ribbon, p: Paper) -> Option<El> {
    let words = ribbon.words.text.trim();
    (!words.is_empty()).then(|| {
        text(words.to_string())
            .font(serif(14.5, 400.0, 21.0).italic())
            .color(p.accent)
            .w_full()
            .wrap()
            .max_lines(2)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ribbon_is_still_there_after_another_note_and_a_restart() {
        let (root, store) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(root.path().join("Essay.md"), "The bridge comes next.").unwrap();
        std::fs::write(root.path().join("Letter.md"), "Dear Mira").unwrap();
        let load = || State::loaded(Workspace::open(root.path(), store.path()).unwrap()).unwrap();
        let find = |s: &State, title: &str| s.notes.iter().position(|note| note.title.text == title).unwrap();

        let mut s = load();
        let essay = find(&s, "Essay");
        s.open_note(essay);
        let draft = name(&s.notes[essay]);
        s.ribbons.lay(&s.notes[essay], 10, "Describe the river");
        s.ribbons.store(s.workspace.as_ref(), &draft);

        let letter = find(&s, "Letter");
        s.open_note(letter);
        s.go_home();
        let essay = find(&s, "Essay");
        s.open_note(essay);
        assert_eq!(s.ribbons.of(&s.notes[essay]).unwrap().words.text, "Describe the river");

        let again = load();
        let essay = find(&again, "Essay");
        assert_eq!(again.ribbons.of(&again.notes[essay]).unwrap().words.text, "Describe the river");
    }
}
