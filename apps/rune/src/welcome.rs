//! First launch, the calm welcome screen, and choosing a notes folder.
//!
//! A fresh machine opens on a sheet of paper with the name on it: Start writing creates or reuses
//! ~/Documents/Matilde, seeds the welcome note once with the Mac app's markers (welcomeSeeded /
//! welcomeDraft) and begins the first page (first_page.rs). People who already have a Matilde workspace skip
//! the screen entirely. Switching folders flushes first, validates the destination, keeps every
//! existing file and moves every open window to the new folder.

use std::path::Path;

use rune::{Color, Cursor, El, FileDialogOptions, Tx, col, el, row, text};

use crate::model::{Screen, State};
use crate::prefs;
use crate::ui;
use crate::theme::{BUTTON_MOTION, Paper, serif, ui_font};
use crate::first_page;
use crate::windows;
use crate::workspace::{self, Workspace};

/// A first-launch window: no workspace open yet, showing the welcome screen.
pub fn welcome_state() -> State {
    let mut state = State::empty();
    state.screen = Screen::Welcome;
    state.default_root = None;
    state
}

/// A second welcome window copying the first one's preferences, without touching disk.
pub fn copy_welcome_state(from: &State, key: &str) -> State {
    let mut state = welcome_state();
    state.window = key.to_string();
    state.prefs = from.prefs.clone();
    state.theme_override = from.theme_override;
    state.spellcheck = from.spellcheck;
    state.prefs_path = from.prefs_path.clone();
    state.default_root = from.default_root.clone();
    state.sidebar_open = from.sidebar_open;
    state
}

/// Open (creating when needed) the workspace at root, seed the welcome note once for an empty
/// folder, and load every note.
pub fn load_workspace(root: &Path, store_base: &Path) -> Result<State, String> {
    let workspace = Workspace::open(root, store_base).map_err(|error| error.to_string())?;
    if let Err(error) = workspace.welcome_document() {
        eprintln!("Matilde: could not prepare the welcome document: {error}");
    }
    State::loaded(workspace).map_err(|error| error.to_string())
}

impl State {
    /// Adopt another notes folder in this window: flush, drop the old comparison and dialogs,
    /// then load the new workspace. Preferences, window identity and appearance carry over.
    pub fn adopt_workspace_at(&mut self, root: &Path, store_base: &Path) -> Result<(), String> {
        self.flush_everything()?;
        self.close_margin();
        self.assist_cancel_job(true);
        self.close_library_dialog();
        self.sidebar_context_menu = None;
        self.library.folder_menu = None;
        self.palette_open = false;
        self.assist.settings.open = false;
        let next = load_workspace(root, store_base)?;
        let mut next = next;
        next.window = self.window.clone();
        next.prefs = self.prefs.clone();
        next.theme_override = self.theme_override;
        next.spellcheck = self.spellcheck;
        next.prefs_path = self.prefs_path.clone();
        next.default_root = self.default_root.clone();
        next.settings = self.settings.clone();
        next.sidebar_open = self.sidebar_open;
        next.assist.authorized_key = self.assist.authorized_key.clone();
        *self = next;
        self.publish_window();
        Ok(())
    }

    /// Switch every open window to root, remember it, and select its first note (or the freshly
    /// seeded welcome note). Returns one short error instead of changing anything when root
    /// cannot be opened.
    pub fn switch_workspace_all(&mut self, root: &Path) -> Result<(), String> {
        let store_base = self.store_base();
        self.adopt_workspace_at(root, &store_base)?;
        let root_string = root.to_string_lossy().into_owned();
        self.prefs.workspace = Some(root_string);
        self.save_prefs();
        self.post_change(windows::Change::Preferences(self.prefs.clone()));
        if !self.notes.is_empty() {
            self.open_note(0);
        }
        let prefs = self.prefs.clone();
        for handle in windows::other_handles(&self.window) {
            let root = root.to_path_buf();
            let store_base = store_base.clone();
            let prefs = prefs.clone();
            handle.update(move |state, _tx| {
                if state.adopt_workspace_at(&root, &store_base).is_ok() {
                    state.set_prefs(prefs);
                    if !state.notes.is_empty() {
                        state.open_note(0);
                    }
                }
            });
        }
        Ok(())
    }

    /// Start writing on this machine: create or reuse ~/Documents/Matilde (or the folder the
    /// welcome screen names) and begin the first page in a brand-new workspace.
    pub fn start_writing(&mut self, _tx: &mut Tx) {
        let root = self
            .default_root
            .clone()
            .or_else(|| self.prefs_path.as_ref().map(|_| workspace::default_workspace_root()));
        let Some(root) = root else {
            self.set_error_notice("Choose a notes folder first.");
            return;
        };
        let root = root;
        if let Err(error) = self.start_writing_in(&root) {
            self.set_error_notice(error);
        }
    }

    /// Start writing in an explicit folder (shared with tests that use temp directories).
    pub fn start_writing_in(&mut self, root: &Path) -> Result<(), String> {
        self.enter(root)
    }

    /// Open a folder; from the welcome screen, a new one begins with the first page.
    fn enter(&mut self, root: &Path) -> Result<(), String> {
        let arriving = self.screen == Screen::Welcome;
        self.switch_workspace_all(root)?;
        if arriving {
            self.begin_first_page();
        }
        Ok(())
    }

    /// Show the native folder picker for choosing another notes folder. MATILDE_WORKSPACE
    /// still wins over the saved choice.
    pub fn begin_choose_notes_folder(&mut self, tx: &mut Tx) {
        if prefs::env_workspace_override().is_some() {
            self.assist.settings.open = false;
            self.set_error_notice("The notes folder is set by MATILDE_WORKSPACE.");
            return;
        }
        self.flush_active();
        self.assist.settings.open = false;
        let options = FileDialogOptions {
            title: "Choose your writing folder".into(),
            confirm_label: Some("Choose".into()),
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, |state: &mut State, result, tx| {
            match result {
                Ok(Some(path)) => {
                    if let Err(error) = state.enter(&path) {
                        state.set_error_notice(error);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    state.set_error_notice(format!("The folder picker is unavailable: {error}"));
                }
            }
            tx.instant();
        });
    }

    /// The folder shown on the welcome screen and in Settings.
    pub fn welcome_folder_label(&self) -> String {
        let root = self
            .default_root
            .clone()
            .unwrap_or_else(workspace::default_workspace_root);
        let shown = prefs::display_path(&root);
        shown.strip_prefix("~/").unwrap_or(&shown).to_string()
    }
}

/// The calm first-launch screen: a sheet of paper with the name written on it, Start writing, a
/// quiet secondary way to choose another folder, and the folder it will use.
pub fn welcome_view(s: &State, p: Paper, dark: bool) -> El {
    let drag_bar = el().key("welcome-drag").w_full().h(42.0).window_drag().absolute(0.0, 0.0);
    let line = text("The writing is yours.")
        .font(serif(21.0, 400.0, 29.0).italic())
        .color(p.muted);
    let start = el()
        .key("welcome-start")
        .h(38.0)
        .px(22.0)
        .center()
        .radius(999.0)
        .fill(p.button_bg)
        .hover(p.button_bg.alpha(0.88))
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label("Start writing")
        .on_press(|s: &mut State, tx: &mut Tx| s.start_writing(tx))
        .child(
            text("Start writing")
                .font(ui_font(13.5, 500.0))
                .color(p.button_ink),
        );
    let folder = row()
        .center_y()
        .gap(2.0)
        .child(
            text(format!("Notes are kept in {}.", s.welcome_folder_label()))
                .font(ui_font(11.5, 400.0))
                .color(p.muted.alpha(0.85)),
        )
        .child(ui::link_button("Choose a folder…", p, |s: &mut State, tx| s.begin_choose_notes_folder(tx)));

    let body = col()
        .key("welcome-body")
        .w_full()
        .h_full()
        .center()
        .pb(36.0)
        .child(first_page::name(s, p))
        .child(first_page::line_appears(s, line))
        .child(first_page::start_appears(s, col().center().gap(18.0).pt(40.0).child(start).child(folder)));

    let desk = if dark { Color::srgb_u8(22, 22, 23) } else { Color::srgb_u8(231, 226, 215) };
    let sheet = el()
        .w_full()
        .h_full()
        .child(crate::shaders::paper_surface(
            "welcome-paper",
            p.bg,
            p.preset,
            false,
        ))
        .child(body);
    el()
        .key("welcome-stage")
        .w_full()
        .h_full()
        .fill(desk)
        .child(first_page::settle(s, sheet, p, dark))
        .child(drag_bar)
}

/// First launch for pictures.
pub fn scene(dark: bool) -> State {
    let mut state = welcome_state();
    state.theme_override = Some(dark);
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn welcome_with_temp_prefs() -> (tempfile::TempDir, State) {
        let temp = tempdir().unwrap();
        let mut state = welcome_state();
        state.prefs_path = Some(temp.path().join(prefs::PREFERENCES_FILE));
        state.default_root = Some(temp.path().join("Matilde"));
        (temp, state)
    }

    #[test]
    fn a_fresh_machine_starts_on_the_welcome_screen() {
        let (_temp, state) = welcome_with_temp_prefs();
        assert_eq!(state.screen, Screen::Welcome);
        assert!(state.workspace.is_none());
        assert!(state.notes.is_empty());
        let shown = prefs::display_path(&state.default_root.clone().unwrap());
        assert_eq!(state.welcome_folder_label(), shown.strip_prefix("~/").unwrap_or(&shown));
    }

    #[test]
    fn start_writing_creates_the_folder_and_seeds_the_welcome_note_once() {
        let (temp, mut state) = welcome_with_temp_prefs();
        let root = temp.path().join("Matilde");
        state.start_writing_in(&root).unwrap();
        assert_eq!(state.screen, Screen::Editor);
        assert_eq!(state.notes.len(), 2);
        assert_eq!(state.notes[0].title.text, crate::first_page::TITLE);
        assert_eq!(state.notes[1].title.text, workspace::WELCOME_TITLE);
        assert_eq!(state.notes[1].goal.text, workspace::WELCOME_GOAL);
        let seeded = root.join(format!("{}.md", workspace::WELCOME_TITLE));
        assert!(seeded.exists());
        let body = fs::read_to_string(&seeded).unwrap();
        assert!(body.starts_with("Welcome to Matilde."));

        // The chosen folder and marker are remembered.
        let saved = prefs::Preferences::load(&temp.path().join(prefs::PREFERENCES_FILE));
        assert_eq!(saved.workspace.as_deref(), Some(root.to_string_lossy().as_ref()));
        let workspace = state.workspace.as_ref().unwrap();
        assert_eq!(workspace.state("welcomeSeeded").unwrap().as_deref(), Some("true"));
        assert!(workspace.state("welcomeDraft").unwrap().is_some());

        // Deleting the welcome note and reopening never seeds it again.
        state.trash_note(1);
        state.trash_note(0);
        assert!(state.notes.is_empty());
        state.refresh_library();
        assert!(state.notes.is_empty());
        let reopened = load_workspace(&root, temp.path()).unwrap();
        assert!(reopened.notes.is_empty(), "welcome is seeded once, never again");
    }

    #[test]
    fn switching_folders_carries_preferences_and_never_replaces_existing_files() {
        let (temp, mut first) = welcome_with_temp_prefs();
        first.start_writing_in(&temp.path().join("First")).unwrap();
        first.prefs.text_size = 22.0;
        first.set_prefs(first.prefs.clone());

        let second_root = temp.path().join("Second");
        fs::create_dir_all(&second_root).unwrap();
        fs::write(second_root.join("Existing.md"), "existing words").unwrap();
        first.switch_workspace_all(&second_root).unwrap();
        assert_eq!(first.notes.len(), 1);
        assert_eq!(first.notes[0].title.text, "Existing");
        assert_eq!(fs::read_to_string(second_root.join("Existing.md")).unwrap(), "existing words");
        assert_eq!(first.prefs.text_size, 22.0);
        assert_eq!(first.notes[first.active].body.text, "existing words");
        let saved = prefs::Preferences::load(&temp.path().join(prefs::PREFERENCES_FILE));
        assert_eq!(saved.workspace.as_deref(), Some(second_root.to_string_lossy().as_ref()));

        // A file cannot be a notes folder: one short error, nothing changes.
        let file = temp.path().join("NotAFolder");
        fs::write(&file, "x").unwrap();
        assert!(first.switch_workspace_all(&file).is_err());
        assert_eq!(first.notes.len(), 1);
    }
}
