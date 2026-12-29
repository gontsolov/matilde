//! The line a divider (---) draws across the whole width of the writing.

use std::ops::Range;

use rune::{Color, Cx, El, TextHighlight, el};

use crate::markdown::SOFTENED;
use crate::model::State;
use crate::theme::Paper;

/// One divider line in the note, shown as a rule while the caret is elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divider {
    /// Line number, which identifies the rule while it is on screen.
    pub line: usize,
    pub range: Range<usize>,
    /// Drawn faintly, with the rest of a softened paragraph.
    pub soft: bool,
}

fn marker_key(field: &str, line: usize) -> String {
    format!("divider-mark-{field}-{line}")
}

/// Invisible, keyed ranges over the dividers, for locating the rules.
pub fn marker_highlights<'a>(field: &'a str, dividers: &'a [Divider]) -> impl Iterator<Item = TextHighlight> + 'a {
    dividers.iter().map(move |divider| {
        TextHighlight::new(divider.range.clone(), Color::TRANSPARENT).pad(0.0).key(marker_key(field, divider.line))
    })
}

/// The text field keyed "field" with its rules drawn on top, from one edge of the text to the other.
pub fn with_rules(input: El, field: &str, dividers: &[Divider], cx: &Cx<State>, paper: Paper) -> El {
    let stack_key = format!("{field}-dividers");
    let origin = cx.layout(&stack_key);
    let mut stack = el().key(stack_key).w_full().child(input);
    for divider in dividers {
        let (Some(origin), Some(rect)) = (origin, cx.layout(&marker_key(field, divider.line))) else {
            continue;
        };
        let inset = (rect[0] - origin[0]).max(0.0);
        let strength = if divider.soft { SOFTENED } else { 1.0 };
        stack = stack.child(
            el()
                .key(format!("divider-{field}-{}", divider.line))
                .size((origin[2] - inset * 2.0).max(0.0), 1.0)
                .fill(paper.ink.alpha(0.16 * strength))
                .inert()
                .instant_entrances()
                .absolute(inset, (rect[1] - origin[1] + rect[3] / 2.0).round()),
        );
    }
    stack
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Screen;
    use rune::Env;
    use rune::Runtime;

    #[test]
    fn a_divider_spans_the_writing_and_shows_its_dashes_only_at_the_caret() {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.notes[0].body = crate::model::body_edit("Before\n---\nAfter");
        let id = state.notes[0].id;
        let mut runtime = Runtime::new(state, crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let field = format!("body-{id}");
        let body = runtime.presented(&field).unwrap().0;
        let rule = runtime.presented(&format!("divider-{field}-1")).expect("the rule is drawn").0;
        assert!(rule[2] > body[2] - 16.0, "{rule:?} in {body:?}");
        assert!(rule[1] > body[1] && rule[1] < body[1] + body[3]);
        runtime.update(|s, _tx| {
            s.notes[0].body.focused = true;
            s.notes[0].body.set_selection(8, 8);
        });
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented(&format!("divider-{field}-1")).is_none());
    }
}
