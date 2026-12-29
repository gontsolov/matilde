//! Which editor a note-level action targets: the open note in the main writing column, or the
//! independent draft beside it in the comparison pane.

use rune::TextEdit;

use crate::model::{Screen, State};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Main,
    Comparison,
}

impl Pane {
    /// The pane whose body holds keyboard focus right now. The comparison pane wins when it is
    /// focused; otherwise the main note.
    pub fn focused(s: &State) -> Pane {
        if s.comparison.as_ref().is_some_and(|comparison| comparison.body.focused)
            && !s.notes.get(s.active).is_some_and(|note| note.body.focused)
        {
            Pane::Comparison
        } else {
            Pane::Main
        }
    }

    pub fn edit<'a>(self, s: &'a State) -> Option<&'a TextEdit> {
        match self {
            Pane::Main => s.notes.get(s.active).map(|note| &note.body),
            Pane::Comparison => s.comparison.as_ref().map(|comparison| &comparison.body),
        }
    }

    pub fn edit_mut<'a>(self, s: &'a mut State) -> Option<&'a mut TextEdit> {
        match self {
            Pane::Main => s.notes.get_mut(s.active).map(|note| &mut note.body),
            Pane::Comparison => s.comparison.as_mut().map(|comparison| &mut comparison.body),
        }
    }

    /// Key of the body text field, for focusing and layout reads.
    pub fn body_key(self, s: &State) -> Option<String> {
        match self {
            Pane::Main => s.notes.get(s.active).map(|note| format!("body-{}", note.id)),
            Pane::Comparison => s
                .comparison
                .as_ref()
                .map(|comparison| format!("comparison-body-{}", comparison.draft_id)),
        }
    }

    /// Whether this pane is on screen in the editor for the current state.
    pub fn present(self, s: &State) -> bool {
        s.screen == Screen::Editor && !s.notes.is_empty() && match self {
            Pane::Main => true,
            Pane::Comparison => s.comparison.is_some(),
        }
    }
}

/// A cheap fingerprint of a note's text, for caches keyed by a text revision that survive a new
/// `TextEdit` being swapped in for the same note: a revision number restarts at zero on reload.
/// Samples every 37th byte plus the ends, so it stays microseconds on long notes.
pub fn text_fingerprint(text: &str) -> u64 {
    let bytes = text.as_bytes();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ bytes.len() as u64;
    for &b in bytes.iter().step_by(37) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &b in bytes.iter().rev().take(16) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
