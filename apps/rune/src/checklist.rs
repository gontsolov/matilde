//! Checkboxes in the writing: a drawn box over each `- [ ] ` marker that ticks with one click.
//!
//! The Markdown marker stays in the text and is shown as blank space; its keyed highlight tells
//! the box where that space is, so boxes follow wrapping, edits and scrolling.

use rune::{Color, Cursor, Cx, El, TextEdit, TextHighlight, Tx, el, icon};

use crate::icons;
use crate::markdown::{Checkbox, SOFTENED};
use crate::model::State;
use crate::theme::Paper;

const BOX_SIZE: f32 = 16.0;
/// The clickable area is a little larger than the box.
const HIT_SIZE: f32 = 26.0;
/// Centres the box on the capitals, which sit above the middle of the line.
const CAPITALS_NUDGE: f32 = -2.0;

fn marker_key(field: &str, line: usize) -> String {
    format!("task-marker-{field}-{line}")
}

/// Invisible, keyed ranges over the markers, for locating the boxes.
pub fn marker_highlights<'a>(
    field: &'a str,
    boxes: &'a [Checkbox],
) -> impl Iterator<Item = TextHighlight> + 'a {
    boxes.iter().map(move |task| {
        TextHighlight::new(task.marker.clone(), Color::TRANSPARENT)
            .pad(0.0)
            .key(marker_key(field, task.line))
    })
}

/// Tick or untick the box whose mark sits at byte `mark`, as one undoable edit that leaves the
/// caret where it was.
pub fn toggle(edit: &mut TextEdit, mark: usize) {
    let replacement = match edit.text.as_bytes().get(mark) {
        Some(b' ') => "x",
        Some(b'x' | b'X') => " ",
        _ => return,
    };
    let (anchor, focus) = edit.range();
    edit.set_selection(mark, mark + 1);
    edit.insert(replacement);
    edit.set_selection(anchor, focus);
}

/// `input` (the text field keyed `field`) with its checkboxes drawn on top.
pub fn with_boxes(
    input: El,
    field: &str,
    boxes: &[Checkbox],
    cx: &Cx<State>,
    paper: Paper,
    scale: f32,
    edit: impl Fn(&mut State) -> Option<&mut TextEdit> + Copy + 'static,
) -> El {
    let scale = if scale.is_finite() { scale.clamp(0.5, 2.0) } else { 1.0 };
    let box_size = BOX_SIZE * scale;
    let hit_size = HIT_SIZE * scale;
    let nudge = CAPITALS_NUDGE * scale;
    let stack_key = format!("{field}-stack");
    let origin = cx.layout(&stack_key);
    let mut stack = el().key(stack_key).w_full().child(input);
    for task in boxes {
        let strength = if task.soft { SOFTENED } else { 1.0 };
        let (Some(origin), Some(rect)) = (origin, cx.layout(&marker_key(field, task.line))) else {
            continue;
        };
        let x = rect[0] - origin[0] - (hit_size - box_size) / 2.0 + 1.0 * scale;
        let y = rect[1] - origin[1] + (rect[3] - hit_size) / 2.0 + nudge;
        let mark = task.mark;
        let mut face = el()
            .size(box_size, box_size)
            .radius(4.5 * scale)
            .center();
        face = if task.checked {
            face.fill(paper.ink.alpha(strength))
                .child(icon(&icons::CHECK_BOLD, 12.0 * scale).color(paper.bg))
        } else {
            face.fill(paper.ink.alpha(0.04 * strength))
                .border(1.25, paper.ink.alpha(0.34 * strength))
        };
        stack = stack.child(
            el()
                .key(format!("task-{field}-{}", task.line))
                .size(hit_size, hit_size)
                .center()
                .radius(7.0 * scale)
                .hover(paper.ink.alpha(0.06))
                .cursor(Cursor::Pointer)
                .role("checkbox")
                .checked(task.checked)
                .label(if task.checked { "Mark as not done" } else { "Mark as done" })
                // Ticking a box leaves the caret in the writing.
                .preserve_focus_on_press(true)
                .instant_entrances()
                .on_press(move |s: &mut State, _tx: &mut Tx| {
                    if let Some(edit) = edit(s) {
                        toggle(edit, mark);
                    }
                })
                .child(face)
                .absolute(x, y),
        );
    }
    stack
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_keeps_the_caret_and_the_rest_of_the_text() {
        let mut edit = TextEdit::new("- [ ] Cool\n- [x] Done");
        edit.set_selection(8, 8);
        toggle(&mut edit, 3);
        assert_eq!(edit.text, "- [x] Cool\n- [x] Done");
        assert_eq!(edit.range(), (8, 8));
        toggle(&mut edit, 14);
        assert_eq!(edit.text, "- [x] Cool\n- [ ] Done");
        toggle(&mut edit, 6);
        assert_eq!(edit.text, "- [x] Cool\n- [ ] Done");
    }
}
