//! Stash: one shared scratchpad per draft family, stored in the same hidden sidecar
//! layout as MatildeKit (`.matilde/stashes/<family-id>.md`). The right margin stays
//! dedicated to comment cards; the stash opens as a tray panel over the writing area.

use std::fs;
use std::path::PathBuf;

use rune::{El, Key, ScrollSpec, TextEdit, Tx, col, el, icon, row, text, text_input};
use uuid::Uuid;

use crate::icons;
use crate::model::State;
use crate::theme::{Paper, serif, ui_font};
use crate::workspace::{Result, Workspace, message, now_seconds, write_atomic};

pub const STASH_DEBOUNCE: f64 = 0.65;
pub const STASH_PLACEHOLDER: &str = "Loose thoughts, cut passages…";
pub const STASH_WELCOME_SAMPLE: &str = "- Keep this idea for the closing paragraph\n- Find a quieter verb for “performing”\n- Cut passages, links and loose thoughts live here";

impl Workspace {
    pub fn stash_directory(&self) -> Result<PathBuf> {
        let mut url = self.root.clone();
        for component in [".matilde", "stashes"] {
            url.push(component);
            if let Ok(metadata) = fs::symlink_metadata(&url) {
                if metadata.file_type().is_symlink() {
                    return Err(message("Stash storage cannot contain symbolic links."));
                }
            }
        }
        Ok(url)
    }

    pub fn stash_url(&self, family: &str) -> Result<PathBuf> {
        if Uuid::parse_str(family).is_err() {
            return Err(message("Invalid stash identity."));
        }
        let url = self.stash_directory()?.join(format!("{family}.md"));
        if let Ok(metadata) = fs::symlink_metadata(&url) {
            if metadata.file_type().is_symlink() {
                return Err(message("A stash cannot be a symbolic link."));
            }
        }
        Ok(url)
    }

    pub fn read_stash(&self, family: &str) -> Result<String> {
        let url = self.stash_url(family)?;
        if !url.exists() {
            return Ok(String::new());
        }
        Ok(fs::read_to_string(url)?)
    }

    /// Save only when the file still holds `expected`, protecting external edits.
    pub fn save_stash(&self, family: &str, text: &str, expected: &str) -> Result<()> {
        if self.read_stash(family)? != expected {
            return Err(message(
                "The stash changed outside Matilde. Your notes are still open. Use Reload Stash from Disk to preserve your changes in a recovery file and load the external version.",
            ));
        }
        if text == expected {
            return Ok(());
        }
        let url = self.stash_url(family)?;
        if let Some(parent) = url.parent() {
            fs::create_dir_all(parent)?;
        }
        write_atomic(&url, text.as_bytes())
    }

    /// Preserve unsaved stash notes in a unique recovery file before loading external changes.
    pub fn write_stash_recovery(&self, family: &str, text: &str) -> Result<PathBuf> {
        let directory = self.stash_directory()?;
        fs::create_dir_all(&directory)?;
        let recovery = directory.join(format!("{family}-recovery-{}.md", Uuid::new_v4()));
        write_atomic(&recovery, text.as_bytes())?;
        Ok(recovery)
    }
}

fn family_is_uuid(family: &str) -> bool {
    Uuid::parse_str(family).is_ok()
}

pub struct StashState {
    pub is_open: bool,
    pub family: Option<String>,
    pub text: TextEdit,
    pub saved: String,
    pub cursor: usize,
    pub due: Option<f64>,
    pub error: Option<String>,
    pub next_external_check: f64,
}

impl Default for StashState {
    fn default() -> Self {
        Self {
            is_open: false,
            family: None,
            text: TextEdit::new("").with_return_inserts_newline(true),
            saved: String::new(),
            cursor: 0,
            due: None,
            error: None,
            next_external_check: 0.0,
        }
    }
}

impl State {
    fn active_family(&self) -> Option<String> {
        self.notes.get(self.active).map(|note| note.family_key())
    }

    /// Flush and bind the stash to the active family. Branches in one family keep the same
    /// stash open; switching families flushes, closes and loads the new family's notes.
    pub fn stash_bind_active(&mut self) {
        let Some(family) = self.active_family() else {
            self.stash_flush();
            self.stash.is_open = false;
            self.stash.family = None;
            self.stash.text = TextEdit::new("").with_return_inserts_newline(true);
            self.stash.saved.clear();
            return;
        };
        if self.stash.family.as_deref() == Some(family.as_str()) {
            return;
        }
        if !self.stash_flush() && self.stash.error.is_some() {
            self.stash_preserve_recovery();
        }
        self.stash.is_open = false;
        self.stash.error = None;
        self.stash.due = None;
        let text = if let Some(workspace) = self.workspace.as_ref() {
            if family_is_uuid(&family) {
                workspace.read_stash(&family).unwrap_or_default()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let cursor = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.state(&format!("stash:{family}:cursor")).ok().flatten())
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let mut edit = TextEdit::new(text.clone()).with_return_inserts_newline(true);
        edit.set_caret(cursor.min(text.len()));
        self.stash.family = Some(family);
        self.stash.text = edit;
        self.stash.saved = text;
        self.stash.cursor = cursor;
        self.stash.next_external_check = 0.0;
    }

    pub fn stash_toggle(&mut self, tx: &mut Tx) {
        if self.stash.is_open {
            self.stash_close(tx);
        } else {
            self.stash_check_external();
            self.stash.error = None;
            self.stash.is_open = true;
            tx.focus("stash-editor", false);
        }
    }

    pub fn stash_close(&mut self, tx: &mut Tx) {
        if !self.stash_flush() && self.stash.error.is_some() {
            return;
        }
        self.stash.is_open = false;
        if let Some(note) = self.notes.get(self.active) {
            tx.focus(format!("body-{}", note.id), false);
        }
    }

    /// Preserve unsaved stash notes in a recovery file when closing or switching cannot save.
    pub fn stash_preserve_recovery(&mut self) -> Option<PathBuf> {
        let family = self.stash.family.clone()?;
        if !family_is_uuid(&family) {
            return None;
        }
        let workspace = self.workspace.as_ref()?;
        let local = self.stash.text.text.clone();
        if local == self.stash.saved {
            return None;
        }
        workspace.write_stash_recovery(&family, &local).ok()
    }

    pub fn stash_edited(&mut self, now: f64) {
        self.stash.due = Some(now + STASH_DEBOUNCE);
    }

    pub fn stash_flush(&mut self) -> bool {
        self.stash.due = None;
        let Some(family) = self.stash.family.clone() else {
            return false;
        };
        let text = self.stash.text.text.clone();
        let Some(workspace) = self.workspace.as_ref() else {
            let changed = text != self.stash.saved;
            self.stash.saved = text;
            return changed;
        };
        if !family_is_uuid(&family) {
            let changed = text != self.stash.saved;
            self.stash.saved = text;
            return changed;
        }
        if text != self.stash.saved {
            match workspace.save_stash(&family, &text, &self.stash.saved) {
                Ok(()) => {
                    self.stash.saved = text;
                    self.stash.error = None;
                }
                Err(error) => {
                    self.stash.error = Some(error.to_string());
                    return false;
                }
            }
        }
        self.stash.cursor = self.stash.text.range().0;
        let _ = workspace.set_state(
            &format!("stash:{family}:cursor"),
            &self.stash.cursor.to_string(),
        );
        true
    }

    /// Reload clean external edits; keep local unsaved notes and surface the conflict.
    pub fn stash_check_external(&mut self) {
        let Some(family) = self.stash.family.clone() else {
            return;
        };
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        if !family_is_uuid(&family) {
            return;
        }
        let Ok(disk) = workspace.read_stash(&family) else {
            return;
        };
        if disk == self.stash.saved {
            return;
        }
        let local = self.stash.text.text.clone();
        if local != self.stash.saved {
            if let Err(error) = workspace.save_stash(&family, &local, &self.stash.saved) {
                self.stash.error = Some(error.to_string());
            }
        } else {
            let mut edit = TextEdit::new(disk.clone()).with_return_inserts_newline(true);
            edit.set_caret(self.stash.cursor.min(disk.len()));
            self.stash.text = edit;
            self.stash.saved = disk;
            self.stash.error = None;
        }
    }

    /// Reload from disk, preserving unsaved notes in a recovery file first.
    pub fn stash_reload_preserving(&mut self) {
        let Some(family) = self.stash.family.clone() else {
            return;
        };
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        if !family_is_uuid(&family) {
            return;
        }
        let local = self.stash.text.text.clone();
        if local != self.stash.saved {
            let _ = workspace.write_stash_recovery(&family, &local);
        }
        let disk = workspace.read_stash(&family).unwrap_or_default();
        let mut edit = TextEdit::new(disk.clone()).with_return_inserts_newline(true);
        edit.set_caret(self.stash.cursor.min(disk.len()));
        self.stash.text = edit;
        self.stash.saved = disk;
        self.stash.due = None;
        self.stash.error = None;
    }

    /// Poll debounced saving and external changes. Returns true when visible state changed.
    pub fn poll_stash(&mut self, now: f64) -> bool {
        let mut redraw = false;
        if let Some(due) = self.stash.due
            && now >= due
        {
            redraw |= self.stash_flush();
        }
        if self.workspace.is_some() && now >= self.stash.next_external_check {
            self.stash.next_external_check = now + 1.0;
            let before = self.stash.text.text.clone();
            let error_before = self.stash.error.clone();
            self.stash_check_external();
            redraw |= before != self.stash.text.text || error_before != self.stash.error;
        }
        redraw
    }

    pub fn stash_wake_deadline(&self) -> Option<f64> {
        if self.workspace.is_none() {
            return self.stash.due;
        }
        self.stash.due.or(Some(self.stash.next_external_check))
    }
}

pub fn stash_panel(s: &State, p: Paper) -> El {
    if !s.stash.is_open {
        return el();
    }
    let header = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(icon(&icons::INBOX, 15.0).color(p.muted))
                .child(
                    text("Stash")
                        .font(ui_font(13.0, 600.0))
                        .color(p.ink),
                )
                .grow(1.0),
        )
        .child(
            el()
                .size(26.0, 26.0)
                .center()
                .radius(7.0)
                .hover(p.ink.alpha(0.07))
                .cursor(rune::Cursor::Pointer)
                .label("Close Stash")
                .help(crate::platform::keys("Close Stash · ⇧⌘J").into_owned())
                .on_press(|s: &mut State, tx: &mut Tx| s.stash_close(tx))
                .child(icon(&icons::CLOSE, 14.0).color(p.muted)),
        );

    let mut column = col()
        .w_full()
        .h_full()
        .padding(16.0)
        .pt(16.0 + if crate::platform::trailing_room() > 0.0 { 30.0 } else { 0.0 })
        .gap(8.0)
        .child(header);

    if let Some(error) = &s.stash.error {
        column = column.child(
            row()
                .w_full()
                .gap(6.0)
                .px(8.0)
                .py(6.0)
                .radius(7.0)
                .fill(p.accent.alpha(0.08))
                .child(icon(&icons::MESSAGE_EXCLAMATION, 14.0).color(p.accent))
                .child(
                    text(error.clone())
                        .font(ui_font(11.0, 400.0))
                        .color(p.ink)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .child(
                    el()
                        .px(6.0)
                        .py(2.0)
                        .radius(5.0)
                        .hover(p.ink.alpha(0.07))
                        .cursor(rune::Cursor::Pointer)
                        .on_press(|s: &mut State, _tx: &mut Tx| s.stash_reload_preserving())
                        .child(
                            text("Reload")
                                .font(ui_font(10.5, 500.0))
                                .color(p.accent),
                        ),
                ),
        );
    }

    let editor = text_input(&s.stash.text, serif(17.0, 400.0, 26.0))
        .key("stash-editor")
        .label("Stash editor")
        .placeholder(STASH_PLACEHOLDER, p.muted.alpha(0.65))
        .return_inserts_newline(true)
        .w_full()
        .min_h(if s.slips.items.is_empty() { 240.0 } else { 0.0 })
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.2))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(|s: &mut State| &mut s.stash.text)
        .on_input_change(|s: &mut State, _tx: &mut Tx| s.stash_edited(now_seconds()))
        .on_input_key(|s: &mut State, ev, tx| {
            if ev.key == Key::Escape {
                s.stash_close(tx);
                return true;
            }
            false
        });

    column = column.child(
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(editor),
    );
    if let Some(slips) = crate::slip::stash_section(s, p) {
        column = column.child(slips);
    }

    el()
        .key("stash-panel")
        .pin(None, None, Some(16.0), Some(0.0))
        .w(420.0)
        .h(360.0)
        .radius(12.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .shadow(18.0, 40.0, p.shadow.alpha(0.55))
        .clip_rounded(12.0)
        .child(column)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Screen, State};
    use crate::workspace::Workspace;
    use tempfile::tempdir;

    #[test]
    fn stash_storage_round_trips_shares_family_and_blocks_external_overwrites() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let draft = workspace.create("Draft", "", "", "Body text").unwrap();
        let family = draft.family.clone();
        assert!(Uuid::parse_str(&family).is_ok());
        assert_eq!(workspace.read_stash(&family).unwrap(), "");
        workspace.save_stash(&family, "- first note", "").unwrap();
        assert_eq!(workspace.read_stash(&family).unwrap(), "- first note");
        workspace
            .save_stash(&family, "- first note\n- second", "- first note")
            .unwrap();
        let error = workspace
            .save_stash(&family, "- overwrite", "- first note")
            .unwrap_err()
            .to_string();
        assert!(error.contains("changed outside Matilde"));
        assert_eq!(workspace.read_stash(&family).unwrap(), "- first note\n- second");

        let recovery = workspace
            .write_stash_recovery(&family, "- unsaved local")
            .unwrap();
        assert_eq!(fs::read_to_string(recovery).unwrap(), "- unsaved local");

        // A branch shares the same family stash; no copying, no separate file.
        let branch = workspace.branch(&draft, "Body text").unwrap();
        assert_eq!(branch.family, family);
        workspace
            .save_stash(&branch.family, "- shared from branch", "- first note\n- second")
            .unwrap();
        assert_eq!(workspace.read_stash(&family).unwrap(), "- shared from branch");
    }

    #[test]
    fn stash_rejects_invalid_identities_and_symlinks() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        assert!(workspace.stash_url("not-a-uuid").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = tempdir().unwrap();
            let target = outside.path().join("outside.md");
            fs::write(&target, "secret").unwrap();
            let family = Uuid::new_v4().to_string();
            let directory = root.path().join(".matilde").join("stashes");
            fs::create_dir_all(&directory).unwrap();
            symlink(&target, directory.join(format!("{family}.md"))).unwrap();
            let error = workspace.stash_url(&family).unwrap_err().to_string();
            assert!(error.contains("symbolic link"));
            assert!(workspace.read_stash(&family).unwrap_err().to_string().contains("symbolic link"));

            // A symlinked stashes directory is refused too.
            let root2 = tempdir().unwrap();
            let store2 = tempdir().unwrap();
            let workspace2 = Workspace::open(root2.path(), store2.path()).unwrap();
            let stashes = root2.path().join(".matilde").join("stashes");
            symlink(outside.path(), &stashes).unwrap();
            assert!(workspace2.stash_directory().is_err());
        }
    }

    #[test]
    fn stash_state_debounces_flushes_reloads_and_follows_family_switches() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let first = workspace.create("First", "", "", "One body").unwrap();
        let second = workspace.create("Second", "", "", "Two body").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.screen = Screen::Editor;
        let first_index = state.notes.iter().position(|n| n.draft_id == first.id).unwrap();
        state.open_note(first_index);
        assert_eq!(state.stash.family.as_deref(), Some(first.family.as_str()));

        state.stash.is_open = true;
        state.stash.text = TextEdit::new("Loose thoughts").with_return_inserts_newline(true);
        state.stash_edited(10.0);
        assert!(!state.poll_stash(10.5));
        assert_eq!(state.workspace.as_ref().unwrap().read_stash(&first.family).unwrap(), "");
        assert!(state.poll_stash(10.66));
        assert_eq!(
            state.workspace.as_ref().unwrap().read_stash(&first.family).unwrap(),
            "Loose thoughts"
        );

        // Clean external edits reload; dirty local edits keep the buffer and surface a conflict.
        state.workspace.as_ref().unwrap().save_stash(&first.family, "External", "Loose thoughts").unwrap();
        state.stash_check_external();
        assert_eq!(state.stash.text.text, "External");
        assert_eq!(state.stash.saved, "External");
        state.stash.text = TextEdit::new("Local unsaved").with_return_inserts_newline(true);
        state.workspace.as_ref().unwrap().save_stash(&first.family, "External again", "External").unwrap();
        state.stash_check_external();
        assert_eq!(state.stash.text.text, "Local unsaved");
        assert!(state.stash.error.as_deref().unwrap().contains("changed outside Matilde"));
        assert!(!state.stash_flush());
        assert_eq!(state.stash.text.text, "Local unsaved");

        // A branch in the same family keeps the stash panel and buffer.
        let branch_index = state.notes.iter().position(|n| n.draft_id == first.id).unwrap();
        state.active = branch_index;
        state.notes[branch_index].family = first.family.clone();
        state.stash_bind_active();
        assert_eq!(state.stash.family.as_deref(), Some(first.family.as_str()));
        assert!(state.stash.is_open);
        assert_eq!(state.stash.text.text, "Local unsaved");

        // Switching to another family flushes (or surfaces the conflict), closes and loads empty.
        let second_index = state.notes.iter().position(|n| n.draft_id == second.id).unwrap();
        state.open_note(second_index);
        assert!(!state.stash.is_open);
        assert_eq!(state.stash.family.as_deref(), Some(second.family.as_str()));
        assert_eq!(state.stash.text.text, "");
        assert!(state.stash.error.is_none());
    }

    #[test]
    fn stash_state_in_samples_stays_in_memory() {
        let mut state = State::default();
        state.stash_bind_active();
        assert_eq!(state.stash.family.as_deref(), Some("note-0"));
        state.stash.text = TextEdit::new("sample stash").with_return_inserts_newline(true);
        state.stash_edited(1.0);
        assert!(state.poll_stash(1.7));
        assert_eq!(state.stash.saved, "sample stash");
        assert!(state.stash.error.is_none());
    }
}
