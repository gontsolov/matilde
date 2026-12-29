//! Where you were in each note: the caret and how far down the page you had read. A note opens
//! there again, also after Matilde was closed.

use rune::{ScrollPos, ScrollSource, Tx};

use crate::model::{Screen, State};

/// How many frames a page may take to grow to the height it had, while its pictures load.
const PATIENCE: u32 = 90;

#[derive(Default)]
pub struct Place {
    /// The note this is about, by its number in this window.
    note: Option<usize>,
    offset: f32,
    furthest: f32,
    /// Still to be scrolled to, after the note was opened.
    wanted: Option<f32>,
    waited: u32,
}

/// The key of a note's scrolling page.
pub fn page_key(note: usize) -> String {
    format!("canvas-scroll-{note}")
}

impl Place {
    /// How far down a note was scrolled, if it is the one on the page.
    pub fn offset_of(&self, note: usize) -> f32 {
        if self.note == Some(note) { self.offset } else { 0.0 }
    }

    /// Follow the page's scroll.
    pub fn scrolled(&mut self, note: usize, at: &ScrollPos) {
        if self.note != Some(note) {
            *self = Place { note: Some(note), ..Place::default() };
        }
        self.furthest = at.max[1];
        // Your own scrolling ends the way back; until then the page is only settling.
        if matches!(at.source, ScrollSource::Direct | ScrollSource::Momentum) {
            self.wanted = None;
        }
        self.offset = self.wanted.unwrap_or(at.offset[1]);
    }
}

/// Byte offset in "text" of the UTF-16 position the database keeps, which the Mac app shares.
fn from_utf16(text: &str, position: i64) -> usize {
    let mut left = usize::try_from(position).unwrap_or(0);
    for (at, character) in text.char_indices() {
        if left < character.len_utf16() {
            return at;
        }
        left -= character.len_utf16();
    }
    text.len()
}

impl State {
    /// Keep where you are in the open note.
    pub fn keep_place(&self) {
        let (Some(workspace), Some(note)) = (&self.workspace, self.notes.get(self.active)) else { return };
        // On Home the selected note isn't open, and another window may be moving through it.
        if note.draft_id.is_empty() || self.screen != Screen::Editor {
            return;
        }
        let caret = note.body.range().1.min(note.body.text.len());
        let caret = note.body.text.get(..caret).map_or(0, |before| before.encode_utf16().count());
        let offset = if self.place.note == Some(note.id) { self.place.offset } else { 0.0 };
        if let Err(error) = workspace.position(&note.draft_id, caret as i64, f64::from(offset)) {
            eprintln!("Matilde: could not keep the place in a note: {error}");
        }
    }

    /// The open note goes back to where it was left.
    pub fn return_to_place(&mut self) {
        let Some(note) = self.notes.get_mut(self.active) else { return };
        self.place = Place { note: Some(note.id), ..Place::default() };
        let Some(Ok(Some(draft))) = self.workspace.as_ref().map(|workspace| workspace.draft(&note.draft_id)) else {
            return;
        };
        if !note.body.focused {
            let caret = from_utf16(&note.body.text, draft.cursor);
            note.body.set_selection(caret, caret);
        }
        let offset = draft.scroll as f32;
        if offset.is_finite() && offset > 0.0 {
            self.place.offset = offset;
            self.place.wanted = Some(offset);
        }
    }
}

/// Bring the page of a note that was just opened to where it was left.
pub fn arrive(s: &mut State, tx: &mut Tx) {
    let Some(wanted) = s.place.wanted else { return };
    let open = s.notes.get(s.active).map(|note| note.id);
    if s.screen != Screen::Editor || s.place.note != open || s.ribbons.arriving() {
        s.place.wanted = None;
        return;
    }
    if s.place.waited > 0 && s.place.furthest + 0.5 >= wanted {
        s.place.wanted = None;
        return;
    }
    if s.place.waited >= PATIENCE {
        s.place.wanted = None;
        s.place.offset = wanted.min(s.place.furthest);
        return;
    }
    s.place.waited += 1;
    if let Some(note) = open {
        tx.scroll_to_y(page_key(note), wanted);
    }
    tx.wake_after(std::time::Duration::from_millis(16));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use rune::Env;
    use rune::Runtime;
    use std::path::Path;

    fn long(name: &str) -> String {
        (0..80).map(|n| format!("{name} paragraph {n}, with a few words 🌿 in it.")).collect::<Vec<_>>().join("\n")
    }

    fn opened(root: &Path, store: &Path) -> Runtime<State> {
        let mut state = State::loaded(Workspace::open(root, store).unwrap()).unwrap();
        state.theme_override = Some(false);
        let mut runtime = Runtime::new(state, crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.poll = Some(crate::model::poll_state);
        runtime.frame(0.0);
        runtime
    }

    fn open(runtime: &mut Runtime<State>, title: &str) -> usize {
        let index = runtime.state.notes.iter().position(|note| note.title.text == title).unwrap();
        let id = runtime.state.notes[index].id;
        runtime.update(|s, _tx| s.open_note(index));
        runtime.frame(1.0 / 60.0);
        id
    }

    /// How far the page is scrolled, by where its first line is drawn.
    fn offset(runtime: &Runtime<State>, id: usize) -> f32 {
        let page = runtime.presented(&page_key(id)).unwrap().0;
        let title = runtime.presented(&format!("title-{id}")).unwrap().0;
        page[1] + 54.0 - title[1]
    }

    #[test]
    fn every_note_opens_where_it_was_left_also_after_closing_matilde() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("One.md"), long("One")).unwrap();
        std::fs::write(root.path().join("Two.md"), long("Two")).unwrap();
        let mut runtime = opened(root.path(), store.path());
        let one = open(&mut runtime, "One");
        for _ in 0..20 {
            runtime.frame(1.0 / 60.0);
        }
        let caret = long("One").find("One paragraph 40").unwrap();
        runtime.update(|s, tx| {
            let active = s.active;
            s.notes[active].body.set_selection(caret, caret);
            tx.scroll_to_y(page_key(one), 900.0);
        });
        for _ in 0..20 {
            runtime.frame(1.0 / 60.0);
        }
        assert!((offset(&runtime, one) - 900.0).abs() < 1.0, "{}", offset(&runtime, one));

        let two = open(&mut runtime, "Two");
        assert!(offset(&runtime, two).abs() < 1.0, "a note never read opens at its start");
        for _ in 0..20 {
            runtime.frame(1.0 / 60.0);
        }

        open(&mut runtime, "One");
        assert!((offset(&runtime, one) - 900.0).abs() < 1.0, "first frame: {}", offset(&runtime, one));
        runtime.update(|s, _tx| s.go_home());
        runtime.frame(1.0 / 60.0);
        open(&mut runtime, "One");
        // The page grows out of its card on Home, already where it was.
        for _ in 0..90 {
            runtime.frame(1.0 / 60.0);
        }
        assert!((offset(&runtime, one) - 900.0).abs() < 1.0, "from Home: {}", offset(&runtime, one));
        runtime.update(|s, _tx| {
            s.flush_active();
        });
        drop(runtime);

        let mut runtime = opened(root.path(), store.path());
        let one = open(&mut runtime, "One");
        for _ in 0..90 {
            runtime.frame(1.0 / 60.0);
        }
        assert!((offset(&runtime, one) - 900.0).abs() < 1.0, "again: {}", offset(&runtime, one));
        assert_eq!(runtime.state.notes[runtime.state.active].body.range(), (caret, caret));
        let two = open(&mut runtime, "Two");
        assert!(offset(&runtime, two).abs() < 1.0);
    }

    #[test]
    fn a_place_past_the_end_of_a_shortened_note_is_its_end() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("One.md"), "short 🌿").unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let draft = workspace.scan().unwrap().drafts.remove(0);
        workspace.position(&draft.id, 7, 5000.0).unwrap();
        let mut runtime = opened(root.path(), store.path());
        let one = open(&mut runtime, "One");
        for _ in 0..PATIENCE + 5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(offset(&runtime, one) < 200.0);
        assert!(runtime.state.place.wanted.is_none());
        let body = &runtime.state.notes[0].body;
        assert_eq!(body.range().0, "short ".len(), "never inside a character");
    }
}
