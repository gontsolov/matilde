//! Several Matilde windows in one app. Each window has its own state, so every one can show a
//! different note, but they all write to the same workspace. This registry keeps them honest:
//! a note is open in one window at a time, changes reach the other windows, and only one window
//! runs the automatic sync.

use std::cell::RefCell;

use rune::{AppHandle, WindowHandle, WindowPlacement};

use crate::model::{Screen, State};
use crate::prefs::Preferences;

pub const MAIN: &str = "main";

/// How far a new window sits from the one it was opened from, in points.
const CASCADE: f64 = 28.0;

#[derive(Clone, PartialEq)]
pub enum Change {
    /// One note was saved, created, moved or removed.
    Note(String),
    /// Many notes or folders may have changed.
    Library,
    /// Device-local preferences changed in one window; every window adopts them.
    Preferences(Preferences),
    /// Carries the API key once it is unlocked, so other windows need not ask for it again.
    AssistSettings(Option<String>),
    SyncAccount,
    /// A loose slip was added, changed or removed in the shared slips folder.
    Slips,
}

struct Open {
    key: String,
    handle: Option<AppHandle<State>>,
    native: Option<WindowHandle>,
    /// Draft IDs this window is editing.
    holds: Vec<String>,
    inbox: Vec<Change>,
}

thread_local! {
    static WINDOWS: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
}

pub fn register(key: &str, handle: Option<AppHandle<State>>) {
    WINDOWS.with_borrow_mut(|windows| {
        windows.retain(|window| window.key != key);
        windows.push(Open { key: key.into(), handle, native: None, holds: Vec::new(), inbox: Vec::new() });
    });
}

pub fn attach(key: &str, native: &WindowHandle) {
    WINDOWS.with_borrow_mut(|windows| {
        if let Some(window) = windows.iter_mut().find(|window| window.key == key) {
            window.native = Some(native.clone());
        }
    });
}

/// Hide what the system draws around a window, its shadow and buttons, or bring it back.
pub fn show_frame(key: &str, shown: bool) {
    #[cfg(target_os = "macos")]
    if let Some(number) = WINDOWS.with_borrow(|windows| {
        windows.iter().find(|window| window.key == key)?.native.as_ref()?.window_number()
    }) {
        crate::platform::show_window_frame(number, shown);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (key, shown);
}

/// Whether there is a window to see. A window that was never attached is a test's.
pub fn is_on_screen(key: &str) -> bool {
    handle(key).is_none_or(|window| window.is_visible() && window.is_minimized() != Some(true))
}

pub fn unregister(key: &str) {
    let next = WINDOWS.with_borrow_mut(|windows| {
        windows.retain(|window| window.key != key);
        windows.first().and_then(|window| window.handle.clone())
    });
    // The next window may just have taken over syncing.
    if let Some(next) = next {
        next.wake();
    }
}

/// The oldest open window syncs and watches the folder for everyone.
pub fn is_lead(key: &str) -> bool {
    WINDOWS.with_borrow(|windows| {
        !windows.iter().any(|window| window.key == key) || windows[0].key == key
    })
}

/// Replace what a window holds; returns the notes it let go of.
fn set_holds(key: &str, holds: Vec<String>) -> Vec<String> {
    WINDOWS.with_borrow_mut(|windows| {
        let Some(window) = windows.iter_mut().find(|window| window.key == key) else {
            return Vec::new();
        };
        let before = std::mem::replace(&mut window.holds, holds);
        before.into_iter().filter(|id| !window.holds.contains(id)).collect()
    })
}

/// The other window that has this note open, if any.
pub fn holder(key: &str, draft_id: &str) -> Option<String> {
    if draft_id.is_empty() {
        return None;
    }
    WINDOWS.with_borrow(|windows| {
        windows
            .iter()
            .find(|window| window.key != key && window.holds.iter().any(|id| id == draft_id))
            .map(|window| window.key.clone())
    })
}

pub fn post(from: &str, change: Change) {
    let handles: Vec<_> = WINDOWS.with_borrow_mut(|windows| {
        windows
            .iter_mut()
            .filter(|window| window.key != from)
            .filter_map(|window| {
                if !window.inbox.contains(&change) {
                    window.inbox.push(change.clone());
                }
                window.handle.clone()
            })
            .collect()
    });
    for handle in handles {
        handle.wake();
    }
}

pub fn take(key: &str) -> Vec<Change> {
    WINDOWS.with_borrow_mut(|windows| {
        windows
            .iter_mut()
            .find(|window| window.key == key)
            .map(|window| std::mem::take(&mut window.inbox))
            .unwrap_or_default()
    })
}

/// Handles for every other open window, so one window can move all of them at once.
pub fn other_handles(from: &str) -> Vec<AppHandle<State>> {
    WINDOWS.with_borrow(|windows| {
        windows
            .iter()
            .filter(|window| window.key != from)
            .filter_map(|window| window.handle.clone())
            .collect()
    })
}

pub fn handle(key: &str) -> Option<AppHandle<State>> {
    WINDOWS.with_borrow(|windows| {
        windows.iter().find(|window| window.key == key).and_then(|window| window.handle.clone())
    })
}

pub fn focus(key: &str) {
    if let Some(handle) = handle(key) {
        handle.focus();
    }
}

/// Where a window opened from `key` goes: the same size, a step down and to the right.
pub fn cascade(key: &str) -> Option<WindowPlacement> {
    let native = WINDOWS.with_borrow(|windows| {
        windows.iter().find(|window| window.key == key).and_then(|window| window.native.clone())
    })?;
    let from = native.placement()?;
    if from.full_screen || from.maximized || from.minimized {
        return None;
    }
    let step = (CASCADE * from.scale).round() as i32;
    Some(WindowPlacement {
        position: (from.position.0 + step, from.position.1 + step),
        content_position: (from.content_position.0 + step, from.content_position.1 + step),
        ..from
    })
}

impl State {
    /// Tell the other windows which notes this one is editing. Letting go of a note passes on
    /// its latest text and comments.
    pub fn publish_window(&mut self) {
        let mut holds = Vec::new();
        if self.screen == Screen::Editor {
            if let Some(note) = self.notes.get(self.active) {
                holds.push(note.draft_id.clone());
            }
        }
        if let Some(comparison) = &self.comparison {
            holds.push(comparison.draft_id.clone());
        }
        holds.retain(|id| !id.is_empty());
        for released in set_holds(&self.window, holds) {
            post(&self.window, Change::Note(released));
        }
    }

    pub fn post_change(&self, change: Change) {
        post(&self.window, change);
    }

    /// Bring the other window forward when it already has this note open.
    pub fn focus_note_elsewhere(&self, draft_id: &str) -> bool {
        let Some(key) = holder(&self.window, draft_id) else { return false };
        focus(&key);
        true
    }

    /// Have the window that is editing this note move it to the Trash, so its unsaved words go
    /// along with it.
    pub fn trash_elsewhere(&self, draft_id: &str) -> bool {
        let Some(key) = holder(&self.window, draft_id) else { return false };
        if let Some(handle) = handle(&key) {
            let draft_id = draft_id.to_string();
            handle.update(move |s, _tx| {
                if let Some(index) = s.notes.iter().position(|note| note.draft_id == draft_id) {
                    s.trash_note(index);
                }
            });
        }
        true
    }

    /// Point the links of a note open in another window at the notes that moved, there where its
    /// text is being written. True when another window has it.
    pub fn relink_elsewhere(&self, draft_id: &str, moved: &[crate::note_links::Moved]) -> bool {
        let Some(key) = holder(&self.window, draft_id) else { return false };
        if let Some(handle) = handle(&key) {
            let draft_id = draft_id.to_string();
            let moved = moved.to_vec();
            handle.update(move |s, _tx| {
                if let Some(index) = s.notes.iter().position(|note| note.draft_id == draft_id) {
                    s.relink_note(index, &moved);
                }
            });
        }
        true
    }

    /// Take in what the other windows changed. Returns true when something visible changed.
    pub fn apply_window_changes(&mut self, now: f64) -> bool {
        let changes = take(&self.window);
        if changes.is_empty() {
            return false;
        }
        let library = changes.contains(&Change::Library);
        let mut notes_changed = library;
        for change in changes {
            match change {
                Change::Note(id) => {
                    notes_changed = true;
                    if !library {
                        self.refresh_note(&id);
                    }
                }
                Change::Library => self.refresh_library(),
                Change::Preferences(prefs) => self.set_prefs(prefs),
                Change::AssistSettings(key) => {
                    self.load_assist_config();
                    if key.is_some() || !self.assist.key_present {
                        self.assist.authorized_key = key;
                    }
                    if self.assist.automatic_paused {
                        self.assist.idle_deadline = None;
                    }
                }
                Change::SyncAccount => self.sync.refresh_account(),
                Change::Slips => {
                    self.slips.stale = true;
                }
            }
        }
        if notes_changed {
            // Row numbers may have moved under an open menu.
            self.sidebar_context_menu = None;
            if is_lead(&self.window) {
                self.sync.note_local_edit(now);
            }
        }
        true
    }

    /// The state of a new window on the same workspace, on Home or straight on a note.
    pub fn for_new_window(&self, key: &str, draft_id: Option<&str>) -> Option<Self> {
        let (root, store) = self.workspace_store_paths()?;
        let mut state = match crate::workspace::Workspace::open(&root, &store).and_then(State::loaded) {
            Ok(state) => state,
            Err(error) => {
                eprintln!("Matilde: could not open a new window: {error}");
                return None;
            }
        };
        state.window = key.into();
        state.theme_override = self.theme_override;
        state.prefs = self.prefs.clone();
        state.spellcheck = self.spellcheck;
        state.prefs_path = self.prefs_path.clone();
        state.default_root = self.default_root.clone();
        state.assist.authorized_key = self.assist.authorized_key.clone();
        // A focus session only sets this window's sidebar aside.
        state.sidebar_open = self.sidebar_open || self.session.restore_sidebar;
        state.collapsed_folders = self.collapsed_folders.clone();
        if let Some(index) =
            draft_id.and_then(|id| state.notes.iter().position(|note| note.draft_id == id))
        {
            state.open_note(index);
        }
        Some(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use std::fs;
    use tempfile::{TempDir, tempdir};

    fn two_windows() -> (TempDir, TempDir, State, State) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        fs::write(root.path().join("First.md"), "first").unwrap();
        fs::write(root.path().join("Second.md"), "second").unwrap();
        let mut a = State::loaded(Workspace::open(root.path(), store.path()).unwrap()).unwrap();
        a.window = MAIN.into();
        register(MAIN, None);
        register("two", None);
        let b = a.for_new_window("two", None).unwrap();
        (root, store, a, b)
    }

    fn index(state: &State, title: &str) -> usize {
        state.notes.iter().position(|note| note.title.text == title).unwrap()
    }

    #[test]
    fn a_note_is_open_in_one_window_at_a_time() {
        let (_root, _store, mut a, mut b) = two_windows();
        a.open_note(index(&a, "First"));
        b.open_note(index(&b, "First"));
        assert_eq!(b.screen, Screen::Home, "the note stays in the window that has it");
        b.open_note(index(&b, "Second"));
        assert_eq!(b.screen, Screen::Editor);
        assert!(!a.open_comparison_for(index(&a, "Second")));

        a.go_home();
        b.open_note(index(&b, "First"));
        assert_eq!(b.notes[b.active].title.text, "First");
    }

    #[test]
    fn edits_and_comments_reach_the_other_window() {
        let (root, _store, mut a, mut b) = two_windows();
        a.open_note(index(&a, "First"));
        let note = a.active;
        a.notes[note].body = crate::model::body_edit("first, and more");
        let _ = a.observe_edits_at(1.0);
        a.add_private_comment_range(0..5).unwrap();
        a.notes[a.active].private_comments[0].editor =
            rune::TextEdit::new("keep this");
        a.go_home();

        assert!(b.apply_window_changes(2.0));
        b.open_note(index(&b, "First"));
        assert_eq!(b.notes[b.active].body.text, "first, and more");
        assert_eq!(b.notes[b.active].private_comments.len(), 1);

        b.notes[b.active].body = crate::model::body_edit("written in the second window");
        let _ = b.observe_edits_at(3.0);
        b.go_home();
        a.apply_window_changes(4.0);
        a.open_note(index(&a, "First"));
        a.flush_active();
        assert_eq!(
            fs::read_to_string(root.path().join("First.md")).unwrap(),
            "written in the second window"
        );
    }

    #[test]
    fn new_and_trashed_notes_reach_the_other_window() {
        let (_root, _store, mut a, mut b) = two_windows();
        a.open_note(index(&a, "First"));
        let (open_id, before) = (a.notes[a.active].id, a.notes.len());
        b.create_note_now().unwrap();
        b.go_home();
        a.apply_window_changes(1.0);
        assert_eq!(a.notes.len(), before + 1);
        assert_eq!(a.notes[a.active].id, open_id, "the open note stays open");

        b.trash_note(index(&b, "Second"));
        a.apply_window_changes(1.5);
        assert_eq!(a.notes.len(), before);
        assert!(a.notes.iter().all(|note| note.title.text != "Second"));
        assert_eq!(a.notes[a.active].id, open_id);

        post("two", Change::Library);
        a.apply_window_changes(2.0);
        assert_eq!(a.notes.len(), before);
        assert_eq!(a.notes[a.active].id, open_id);
        assert_eq!(a.screen, Screen::Editor);
    }

    #[test]
    fn only_the_oldest_window_leads() {
        let (_root, _store, _a, _b) = two_windows();
        assert!(is_lead(MAIN));
        assert!(!is_lead("two"));
        unregister(MAIN);
        assert!(is_lead("two"));
    }
}
