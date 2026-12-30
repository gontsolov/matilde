//! Notes and folders: create, rename and delete empty folders, rename and duplicate a note,
//! next/previous note, sidebar drag and drop, and the small dialogs that back those actions.
//!
//! File and database changes mirror MatildeKit (SidebarActions.swift and NoteMove.swift):
//! identity and family survive, existing files are never overwritten, deletion goes to the
//! platform Trash only, and a folder with any note or file inside is never removed silently.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rune::{
    DragPayload, El, Key, KeyEvent, PayloadHover, PayloadHoverPhase, PointerPress, TextEdit, Tx,
    el, text_input,
};
use rusqlite::params;

use crate::model::{Screen, State, note_title_label};
use crate::theme::Paper;
use crate::ui;
use crate::windows::Change;
use crate::workspace::{Draft, Result, Workspace, message};

/// In-app drag payload for a sidebar note row (its whole family in its current folder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteDrag {
    pub family: String,
    pub from: String,
}

/// A small input dialog opened from the File menu or a sidebar context menu.
pub enum LibraryDialog {
    RenameNote {
        draft_id: String,
        name: TextEdit,
        error: Option<String>,
    },
    NewFolder {
        parent: String,
        name: TextEdit,
        error: Option<String>,
    },
    RenameFolder {
        folder: String,
        name: TextEdit,
        error: Option<String>,
    },
}

impl LibraryDialog {
    pub fn name_mut(&mut self) -> &mut TextEdit {
        match self {
            LibraryDialog::RenameNote { name, .. }
            | LibraryDialog::NewFolder { name, .. }
            | LibraryDialog::RenameFolder { name, .. } => name,
        }
    }

}

/// Right-click anchor for a folder row in the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderMenu {
    pub folder: String,
    pub x: f32,
    pub y: f32,
}

#[derive(Default)]
pub struct LibraryState {
    pub dialog: Option<LibraryDialog>,
    pub folder_menu: Option<FolderMenu>,
    /// Folder row currently lit as an in-app drop target ("" is the top level).
    pub drop_target: Option<String>,
    /// A file drag is hovering the sidebar.
    pub drop_files_over: bool,
    scratch_edit: TextEdit,
}

impl State {
    /// Text being edited by the open library dialog (the name field).
    pub fn library_dialog_name_mut(&mut self) -> &mut TextEdit {
        if self.library.dialog.is_some() {
            return self.library.dialog.as_mut().unwrap().name_mut();
        }
        &mut self.library.scratch_edit
    }

    // ---- Notes ------------------------------------------------------------

    /// Rename a note's Markdown file (and show the new title). The file keeps its folder,
    /// identity, family and goal; an existing file is never replaced.
    pub fn rename_note(&mut self, draft_id: &str, name: &str) -> std::result::Result<(), String> {
        self.flush_active();
        let workspace = self
            .workspace
            .as_ref()
            .ok_or_else(|| "The notes folder is unavailable.".to_string())?;
        let draft = workspace
            .draft(draft_id)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "That note is no longer in the folder.".to_string())?;
        let before = self.note_paths();
        workspace.rename(&draft, name).map_err(|error| error.to_string())?;
        let _ = workspace.set_state(&format!("untitled:{draft_id}"), "false");
        self.refresh_library();
        self.post_change(Change::Library);
        self.notes_moved(&before, true);
        self.settle_links(true);
        Ok(())
    }

    /// Duplicate a note beside itself: same text and goal, a new independent family, a unique
    /// "Title copy" name, then open the copy. Mirrors Workspace.duplicate in MatildeKit.
    pub fn duplicate_note(&mut self, index: usize) -> bool {
        let Some(draft_id) = self.notes.get(index).map(|note| note.draft_id.clone()) else {
            return false;
        };
        self.flush_active();
        let Some(workspace) = self.workspace.as_ref() else { return false };
        let draft = match workspace.draft(&draft_id) {
            Ok(Some(draft)) => draft,
            _ => return false,
        };
        let text = match workspace.read(&draft) {
            Ok(text) => text,
            Err(error) => {
                self.set_error_notice(format!("Could not duplicate the note: {error}"));
                return false;
            }
        };
        let copy = match workspace.duplicate(&draft, &text) {
            Ok(copy) => copy,
            Err(error) => {
                self.set_error_notice(format!("Could not duplicate the note: {error}"));
                return false;
            }
        };
        self.refresh_library();
        self.post_change(Change::Library);
        if let Some(index) = self.notes.iter().position(|note| note.draft_id == copy.id) {
            self.open_note(index);
        }
        true
    }

    /// Open the next or previous note in sidebar order, wrapping at the ends. Mirrors
    /// AppModel.cycleNote in the Mac app.
    pub fn cycle_note(&mut self, forward: bool) {
        if self.screen != Screen::Editor || self.notes.is_empty() {
            return;
        }
        let active_family = self.notes[self.active].family_key();
        let mut rows: Vec<usize> = Vec::new();
        for folder in self.sidebar_folders() {
            if self.is_folder_collapsed(&folder) {
                continue;
            }
            for (main, _) in self.families_in_folder(&folder) {
                rows.push(main);
            }
        }
        if rows.len() < 2 {
            return;
        }
        let position = rows
            .iter()
            .position(|&index| self.notes[index].family_key() == active_family)
            .unwrap_or(0);
        let next = if forward {
            (position + 1) % rows.len()
        } else {
            (position + rows.len() - 1) % rows.len()
        };
        let target = rows[next];
        self.open_note(target);
    }

    // ---- Folders ----------------------------------------------------------

    /// Create a folder (top level when parent is empty), show it in the sidebar and return its
    /// path.
    pub fn create_folder(&mut self, parent: &str, name: &str) -> std::result::Result<String, String> {
        self.flush_active();
        let workspace = self
            .workspace
            .as_ref()
            .ok_or_else(|| "The notes folder is unavailable.".to_string())?;
        let created = workspace
            .create_folder(name, parent)
            .map_err(|error| error.to_string())?;
        self.refresh_library();
        self.reveal_folder(&created);
        self.post_change(Change::Library);
        Ok(created)
    }

    /// Rename the last component of a folder and update every contained path.
    pub fn rename_folder(&mut self, folder: &str, name: &str) -> std::result::Result<(), String> {
        self.flush_active();
        let workspace = self
            .workspace
            .as_ref()
            .ok_or_else(|| "The notes folder is unavailable.".to_string())?;
        let before = self.note_paths();
        let renamed = workspace
            .rename_folder_native(folder, name)
            .map_err(|error| error.to_string())?;
        self.collapsed_folders = self
            .collapsed_folders
            .iter()
            .map(|collapsed| rename_folder_path(collapsed, folder, &renamed))
            .collect();
        if self.library.drop_target.as_deref() == Some(folder) {
            self.library.drop_target = None;
        }
        self.refresh_library();
        self.post_change(Change::Library);
        self.notes_moved(&before, true);
        self.settle_links(true);
        Ok(())
    }

    /// Move an empty folder to the native Trash; a folder holding any note or file is refused
    /// with a short notice instead of disappearing silently.
    pub fn trash_folder(&mut self, folder: &str) -> std::result::Result<(), String> {
        self.trash_folder_with(folder, crate::trash::native_trash_move_directory)
    }

    pub fn trash_folder_with<F>(
        &mut self,
        folder: &str,
        move_dir: F,
    ) -> std::result::Result<(), String>
    where
        F: FnOnce(&Path) -> Result<()>,
    {
        self.flush_active();
        let workspace = self
            .workspace
            .as_ref()
            .ok_or_else(|| "The notes folder is unavailable.".to_string())?;
        workspace
            .trash_empty_folder(folder, move_dir)
            .map_err(|error| error.to_string())?;
        let prefix = format!("{folder}/");
        self.collapsed_folders
            .retain(|collapsed| collapsed != folder && !collapsed.starts_with(&prefix));
        if let Some(target) = &self.library.drop_target {
            if target == folder || target.starts_with(&prefix) {
                self.library.drop_target = None;
            }
        }
        self.refresh_library();
        self.post_change(Change::Library);
        Ok(())
    }

    /// Move the family in drag.from into drag.to, using the same move code as the palette and
    /// the context menu.
    pub fn move_family_from(&mut self, family: &str, from: &str, to: &str) -> bool {
        if from == to {
            return false;
        }
        let Some(index) = self
            .notes
            .iter()
            .position(|note| note.family_key() == family && note.folder == from)
        else {
            return false;
        };
        let moved = self.move_note_to_folder(index, to);
        if !moved {
            self.set_error_notice("Could not move the note there.");
        }
        moved
    }

    // ---- Dialog entry points ---------------------------------------------

    pub fn open_rename_note_dialog(&mut self, index: usize) {
        let Some(note) = self.notes.get(index) else { return };
        let draft_id = note.draft_id.clone();
        let name = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.draft(&draft_id).ok().flatten())
            .map(|draft| draft.title())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| note_title_label(&note.title.text));
        self.sidebar_context_menu = None;
        self.library.folder_menu = None;
        self.library.dialog = Some(LibraryDialog::RenameNote {
            draft_id,
            name: TextEdit::new(&name),
            error: None,
        });
    }

    pub fn open_new_folder_dialog(&mut self, parent: &str) {
        self.sidebar_context_menu = None;
        self.library.folder_menu = None;
        self.library.dialog = Some(LibraryDialog::NewFolder {
            parent: parent.to_string(),
            name: TextEdit::new(""),
            error: None,
        });
    }

    pub fn open_rename_folder_dialog(&mut self, folder: &str) {
        let name = folder.rsplit('/').next().unwrap_or(folder).to_string();
        self.sidebar_context_menu = None;
        self.library.folder_menu = None;
        self.library.dialog = Some(LibraryDialog::RenameFolder {
            folder: folder.to_string(),
            name: TextEdit::new(&name),
            error: None,
        });
    }

    pub fn close_library_dialog(&mut self) {
        self.library.dialog = None;
    }

    /// Apply the open library dialog. On error the dialog stays open with one quiet line.
    pub fn submit_library_dialog(&mut self, tx: &mut Tx) {
        let Some(dialog) = self.library.dialog.take() else { return };
        match dialog {
            LibraryDialog::RenameNote { draft_id, name, .. } => {
                match self.rename_note(&draft_id, &name.text) {
                    Ok(()) => {}
                    Err(error) => {
                        self.library.dialog = Some(LibraryDialog::RenameNote {
                            draft_id,
                            name,
                            error: Some(error),
                        });
                    }
                }
            }
            LibraryDialog::NewFolder { parent, name, .. } => {
                match self.create_folder(&parent, &name.text) {
                    // In a long sidebar the new folder may be out of sight.
                    Ok(created) => {
                        self.sidebar_open = true;
                        tx.scroll_into_view(format!("folder-row-{created}"));
                    }
                    Err(error) => {
                        self.library.dialog = Some(LibraryDialog::NewFolder {
                            parent,
                            name,
                            error: Some(error),
                        });
                    }
                }
            }
            LibraryDialog::RenameFolder { folder, name, .. } => {
                match self.rename_folder(&folder, &name.text) {
                    Ok(()) => {}
                    Err(error) => {
                        self.library.dialog = Some(LibraryDialog::RenameFolder {
                            folder,
                            name,
                            error: Some(error),
                        });
                    }
                }
            }
        }
    }

    /// Import dropped Markdown/text files or folders with the existing importer.
    pub fn import_dropped(&mut self, files: &[PathBuf]) {
        let accepted: Vec<PathBuf> = files.iter().filter(|path| importable(path)).cloned().collect();
        if accepted.is_empty() {
            self.set_error_notice("Only Markdown and text files can be imported.");
            return;
        }
        self.import_paths(&accepted);
    }
}

fn importable(path: &Path) -> bool {
    if path.is_dir() {
        return true;
    }
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "txt" | "text"
            )
        })
        .unwrap_or(false)
}

fn rename_folder_path(path: &str, folder: &str, renamed: &str) -> String {
    if path == folder {
        return renamed.to_string();
    }
    match path.strip_prefix(&format!("{folder}/")) {
        Some(rest) => format!("{renamed}/{rest}"),
        None => path.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Workspace operations (compatible with MatildeKit)
// ---------------------------------------------------------------------------

impl Workspace {
    /// A new independent note beside draft with the same text and goal and a unique name.
    pub fn duplicate(&self, draft: &Draft, text: &str) -> Result<Draft> {
        let available =
            self.available_path(&format!("{} copy", draft.title()), &draft.folder(), &Default::default())?;
        let name = Path::new(&available)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("copy")
            .to_string();
        self.create(&name, &draft.folder(), &draft.goal, text)
    }

    /// Rename the last component of folder, updating every path inside (including subfolders).
    pub fn rename_folder<F>(&self, folder: &str, name: &str, move_dir: F) -> Result<String>
    where
        F: FnOnce(&Path, &Path) -> io::Result<()>,
    {
        if folder.is_empty() {
            return Err(message("The top-level folder cannot be renamed."));
        }
        let name = Self::valid_name(name)?;
        let renamed = match folder.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{name}"),
            None => name,
        };
        if renamed == folder {
            return Ok(folder.to_string());
        }
        let source = self.valid_folder(folder)?;
        let target = self.url(&renamed)?;
        if renamed.to_lowercase() != folder.to_lowercase()
            && fs::symlink_metadata(&target).is_ok()
        {
            return Err(message("That folder already exists."));
        }
        let contained: Vec<Draft> = self
            .all_drafts()?
            .into_iter()
            .filter(|draft| draft.folder() == folder || draft.folder().starts_with(&format!("{folder}/")))
            .collect();
        let mut moved = false;
        self.db.execute("BEGIN IMMEDIATE", [])?;
        let outcome = (|| -> Result<()> {
            for draft in &contained {
                let path = rewrite_folder(&draft.path, folder, &renamed);
                if path != draft.path {
                    self.db.execute(
                        "UPDATE drafts SET path = ?1 WHERE id = ?2",
                        params![path, draft.id],
                    )?;
                }
            }
            move_dir(&source, &target)?;
            moved = true;
            Ok(())
        })();
        match outcome {
            Ok(()) => {
                if let Err(error) = self.db.execute("COMMIT", []) {
                    let _ = self.db.execute("ROLLBACK", []);
                    if moved {
                        let _ = fs::rename(&target, &source);
                    }
                    return Err(error.into());
                }
                Ok(renamed)
            }
            Err(error) => {
                let _ = self.db.execute("ROLLBACK", []);
                if moved {
                    let _ = fs::rename(&target, &source);
                }
                Err(error)
            }
        }
    }

    pub fn rename_folder_native(&self, folder: &str, name: &str) -> Result<String> {
        self.rename_folder(folder, name, |source, target| fs::rename(source, target))
    }

    /// Move an empty folder (and any empty subfolders) to the Trash. Refuses when any note or
    /// file lives inside, so nothing with writing in it can disappear silently.
    pub fn trash_empty_folder<F>(&self, folder: &str, move_dir: F) -> Result<()>
    where
        F: FnOnce(&Path) -> Result<()>,
    {
        if folder.is_empty() {
            return Err(message("The top-level folder cannot be moved to the Trash."));
        }
        let directory = self.valid_folder(folder)?;
        let has_drafts = self
            .all_drafts()?
            .into_iter()
            .any(|draft| draft.folder() == folder || draft.folder().starts_with(&format!("{folder}/")));
        if has_drafts || folder_has_files(&directory)? {
            return Err(message("That folder still has notes."));
        }
        move_dir(&directory)?;
        Ok(())
    }

}

fn rewrite_folder(path: &str, folder: &str, renamed: &str) -> String {
    if path == folder {
        return renamed.to_string();
    }
    match path.strip_prefix(&format!("{folder}/")) {
        Some(rest) => format!("{renamed}/{rest}"),
        None => path.to_string(),
    }
}

/// True when a directory tree holds any file other than .DS_Store (or a .assets folder).
fn folder_has_files(directory: &Path) -> Result<bool> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == ".DS_Store" {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if name == ".assets" || folder_has_files(&entry.path())? {
                return Ok(true);
            }
        } else {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------------------
// Sidebar drag sources and drop targets
// ---------------------------------------------------------------------------

/// Make a sidebar note row draggable as its whole family in its current folder.
pub fn note_drag_source(el: El, index: usize) -> El {
    el.draggable(move |s: &State| {
        s.notes.get(index).map(|note| {
            DragPayload::new(NoteDrag {
                family: note.family_key(),
                from: note.folder.clone(),
            })
        })
    })
    .drag_threshold(8.0)
    .drag_preview_opacity(0.55)
    .on_payload_drag_start(|s: &mut State, _payload, _tx| {
        s.library.folder_menu = None;
        s.sidebar_context_menu = None;
        s.library.drop_target = None;
    })
    .on_payload_drag_end(|s: &mut State, _outcome, _tx| {
        s.library.drop_target = None;
    })
}

/// Accept notes dragged from the sidebar onto a folder row ("" is the top level).
pub fn accept_note_drop(el: El, folder: &str) -> El {
    let check = folder.to_string();
    let hover = folder.to_string();
    let drop = folder.to_string();
    el.accepts_payload(move |_s: &State, payload: &DragPayload| {
        payload
            .downcast_ref::<NoteDrag>()
            .is_some_and(|drag| drag.from != check)
    })
    .on_payload_hover(move |s: &mut State, event: &PayloadHover, _tx| {
        if event.phase() == PayloadHoverPhase::Leave {
            if s.library.drop_target.as_deref() == Some(hover.as_str()) {
                s.library.drop_target = None;
            }
            return;
        }
        let allowed = event
            .downcast_ref::<NoteDrag>()
            .is_some_and(|drag| drag.from != hover);
        if allowed {
            s.library.drop_target = Some(hover.clone());
        }
    })
    .on_payload_drop(move |s: &mut State, payload: &DragPayload, _point, _tx| {
        s.library.drop_target = None;
        if let Some(drag) = payload.downcast_ref::<NoteDrag>() {
            if drag.from != drop {
                s.move_family_from(&drag.family, &drag.from, &drop);
            }
        }
    })
}

/// Let Markdown/text files and folders dropped from Finder land in the sidebar and be imported.
pub fn accept_file_import(el: El) -> El {
    el.accepts_files(|path| importable(path))
        .on_drop_files(|s: &mut State, files: &[PathBuf], _tx| {
            s.library.drop_files_over = false;
            s.import_dropped(files);
        })
        .on_drop_hover(|s: &mut State, over, _tx| {
            s.library.drop_files_over = over;
        })
}

// ---------------------------------------------------------------------------
// Dialogs and the folder context menu
// ---------------------------------------------------------------------------

fn dialog_keys(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key == Key::Enter && !ev.mods.shift {
        s.submit_library_dialog(tx);
        return true;
    }
    if ev.key == Key::Escape {
        s.close_library_dialog();
        return true;
    }
    false
}

/// Render the open rename / new-folder dialog, if any.
pub fn dialog_overlay(s: &State, p: Paper, dark: bool) -> Option<El> {
    let dialog = s.library.dialog.as_ref()?;
    let (title, label_text, placeholder, action) = match dialog {
        LibraryDialog::RenameNote { .. } => {
            ("Rename Note", "Name", "Note name", "Rename")
        }
        LibraryDialog::NewFolder { .. } => {
            ("New Folder", "Name", "Folder name", "Create Folder")
        }
        LibraryDialog::RenameFolder { .. } => ("Rename Folder", "Name", "Folder name", "Rename"),
    };
    let name = dialog.name_mut_for_ui();
    let input = ui::style_input(text_input(name, ui::body_font()), p)
        .key("library-dialog-name")
        .label(label_text)
        .placeholder(placeholder, p.muted.alpha(0.7))
        .single_line()
        .autofocus()
        .on_edit(|s: &mut State| s.library_dialog_name_mut());
    let error = match dialog {
        LibraryDialog::RenameNote { error, .. }
        | LibraryDialog::NewFolder { error, .. }
        | LibraryDialog::RenameFolder { error, .. } => error.as_deref(),
    };
    let focused = name.focused;
    let mut card = ui::Dialog::new("library-dialog", title);
    if let LibraryDialog::NewFolder { parent, .. } = dialog {
        if !parent.is_empty() {
            card = card.subtitle(format!("Inside {}", parent.replace('/', " / ")));
        }
    }
    Some(
        card.section(ui::field(label_text, None, input, focused, p))
            .error(error)
            .on_key(dialog_keys)
            .footer(
                None,
                vec![
                    ui::ghost_button("Cancel", p, |s: &mut State, _tx| s.close_library_dialog()),
                    ui::primary_button(action, true, p, |s: &mut State, tx| {
                        s.submit_library_dialog(tx)
                    }),
                ],
            )
            .build(p, dark, |s: &mut State| s.close_library_dialog()),
    )
}

impl LibraryDialog {
    fn name_mut_for_ui(&self) -> &TextEdit {
        match self {
            LibraryDialog::RenameNote { name, .. }
            | LibraryDialog::NewFolder { name, .. }
            | LibraryDialog::RenameFolder { name, .. } => name,
        }
    }
}

/// The quiet right-click menu for a folder row.
pub fn folder_menu_overlay(_s: &State, menu: &FolderMenu, p: Paper) -> El {
    let folder = menu.folder.clone();
    let folder_for_new_note = folder.clone();
    let folder_for_new_folder = folder.clone();
    let folder_for_rename = folder.clone();
    let folder_for_trash = folder.clone();
    let is_root = folder.is_empty();
    let mut card = ui::popover_card(208.0, p)
        .key("folder-context-menu")
        .on_press(|s: &mut State, _tx: &mut Tx| {
            s.library.folder_menu = None;
        })
        .child(ui::menu_row("New Note", "", false, p, move |s, tx| {
            s.library.folder_menu = None;
            let folder = folder_for_new_note.clone();
            s.create_note_in_folder(&folder, tx);
        }))
        .child(ui::menu_row("New Folder\u{2026}", "", false, p, move |s, _tx| {
            s.library.folder_menu = None;
            s.open_new_folder_dialog(&folder_for_new_folder);
        }));
    if !is_root {
        card = card
            .child(ui::menu_divider(p))
            .child(ui::menu_row("Rename Folder\u{2026}", "", false, p, move |s, _tx| {
                s.library.folder_menu = None;
                s.open_rename_folder_dialog(&folder_for_rename);
            }))
            .child(ui::menu_row(crate::platform::TRASH, "", true, p, move |s, _tx| {
                s.library.folder_menu = None;
                if let Err(error) = s.trash_folder(&folder_for_trash) {
                    s.set_error_notice(error);
                }
            }));
    }
    let _ = folder;
    let positioned = card
        .anchored_rect([menu.x, menu.y, 1.0, 1.0], rune::Side::Bottom, rune::Align::Start, 0.0)
        .anchored_in("root")
        .anchored_margin(8.0);
    ui::floating(el())
        .key("folder-context-backdrop")
        .w_full()
        .h_full()
        .absolute(0.0, 0.0)
        .on_press(|s: &mut State, _tx: &mut Tx| {
            s.library.folder_menu = None;
        })
        .on_secondary_press(|s: &mut State, _pt: PointerPress, _tx: &mut Tx| {
            s.library.folder_menu = None;
        })
        .child(positioned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use std::fs;
    use tempfile::{TempDir, tempdir};

    fn open_temp() -> (TempDir, TempDir, Workspace) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        (root, store, workspace)
    }

    fn state_at(root: &TempDir, store: &TempDir) -> State {
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        State::loaded(workspace).unwrap()
    }

    #[test]
    fn duplicate_copies_text_and_goal_into_a_new_uniquely_named_note() {
        let (root, _store, workspace) = open_temp();
        let original = workspace.create("Letter", "", "A goal", "body text").unwrap();
        let copy = workspace.duplicate(&original, "body text").unwrap();
        assert_eq!(copy.path, "Letter copy.md");
        assert_eq!(copy.goal, "A goal");
        assert_ne!(copy.family, original.family);
        assert_eq!(fs::read_to_string(root.path().join("Letter copy.md")).unwrap(), "body text");
        let second = workspace.duplicate(&original, "body text").unwrap();
        assert_eq!(second.path, "Letter copy 2.md");
        // Existing files are never overwritten.
        assert_eq!(fs::read_to_string(root.path().join("Letter.md")).unwrap(), "body text");
    }

    #[test]
    fn rename_and_trash_empty_folders_keep_notes_safe() {
        let (root, _store, workspace) = open_temp();
        workspace.create_folder("Essays", "").unwrap();
        let draft = workspace.create("Story", "Essays", "", "words").unwrap();

        let error = workspace.trash_empty_folder("Essays", |_| Ok(())).unwrap_err();
        assert!(error.to_string().contains("still has notes"));
        assert!(root.path().join("Essays/Story.md").exists());

        let renamed = workspace.rename_folder_native("Essays", "Drafts").unwrap();
        assert_eq!(renamed, "Drafts");
        assert!(!root.path().join("Essays").exists());
        assert!(root.path().join("Drafts/Story.md").exists());
        assert_eq!(workspace.draft(&draft.id).unwrap().unwrap().path, "Drafts/Story.md");

        // Nested empty folder can be renamed too.
        workspace.create_folder("Deep", "Drafts").unwrap();
        let renamed = workspace.rename_folder_native("Drafts/Deep", "Deeper").unwrap();
        assert_eq!(renamed, "Drafts/Deeper");
        assert!(root.path().join("Drafts/Deeper").is_dir());

        // An empty folder goes to the Trash through the provided mover.
        workspace.create_folder("Empty", "").unwrap();
        let trash = tempdir().unwrap();
        workspace
            .trash_empty_folder("Empty", |directory| {
                fs::rename(directory, trash.path().join("Empty"))?;
                Ok(())
            })
            .unwrap();
        assert!(!root.path().join("Empty").exists());
        assert!(trash.path().join("Empty").is_dir());

        // A folder holding an external file is not empty either.
        workspace.create_folder("Raw", "").unwrap();
        fs::write(root.path().join("Raw/External.md"), "external").unwrap();
        assert!(workspace.trash_empty_folder("Raw", |_| Ok(())).is_err());
    }

    #[test]
    fn notes_can_be_renamed_and_duplicated_from_state() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        fs::write(root.path().join("First.md"), "first").unwrap();
        fs::write(root.path().join("Second.md"), "second").unwrap();
        let mut state = state_at(&root, &store);
        let first = state.notes.iter().position(|note| note.title.text == "First").unwrap();
        let draft_id = state.notes[first].draft_id.clone();

        state.rename_note(&draft_id, "Renamed").unwrap();
        assert!(root.path().join("Renamed.md").exists());
        assert!(!root.path().join("First.md").exists());
        assert!(state.notes.iter().any(|note| note.title.text == "Renamed"));

        let index = state.notes.iter().position(|note| note.title.text == "Renamed").unwrap();
        assert!(state.duplicate_note(index));
        assert!(root.path().join("Renamed copy.md").exists());
        assert_eq!(state.screen, Screen::Editor);
        assert_eq!(state.notes[state.active].title.text, "Renamed copy");
    }

    #[test]
    fn folders_are_created_renamed_and_only_empty_ones_trashed() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        fs::write(root.path().join("Note.md"), "note").unwrap();
        let mut state = state_at(&root, &store);
        state.create_folder("", "Essays").unwrap();
        assert!(state.folders.iter().any(|folder| folder == "Essays"));

        let note_index = state.notes.iter().position(|note| note.title.text == "Note").unwrap();
        assert!(state.move_note_to_folder(note_index, "Essays"));
        assert_eq!(state.notes.iter().find(|note| note.title.text == "Note").unwrap().folder, "Essays");
        assert!(state.trash_folder_with("Essays", |_| Ok(())).is_err());

        // Move it out and rename the folder before deleting it.
        let index = state.notes.iter().position(|note| note.title.text == "Note").unwrap();
        assert!(state.move_note_to_folder(index, ""));
        state.rename_folder("Essays", "Drafts").unwrap();
        assert!(state.folders.iter().any(|folder| folder == "Drafts"));
        assert!(!state.folders.iter().any(|folder| folder == "Essays"));
        let trash = tempdir().unwrap();
        state
            .trash_folder_with("Drafts", |directory| {
                fs::rename(directory, trash.path().join("Drafts"))?;
                Ok(())
            })
            .unwrap();
        assert!(!state.folders.iter().any(|folder| folder == "Drafts"));
        assert!(trash.path().join("Drafts").is_dir());
    }

    #[test]
    fn next_and_previous_note_follow_sidebar_order_and_wrap() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        io::Write::write_all(&mut fs::File::create(root.path().join("A.md")).unwrap(), b"a").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15));
        io::Write::write_all(&mut fs::File::create(root.path().join("B.md")).unwrap(), b"b").unwrap();
        let mut state = state_at(&root, &store);
        state.screen = Screen::Editor;
        let first = state.notes[0].title.text.clone();
        state.cycle_note(true);
        assert_ne!(state.notes[state.active].title.text, first);
        let second = state.notes[state.active].title.text.clone();
        state.cycle_note(true);
        assert_eq!(state.notes[state.active].title.text, first);
        state.cycle_note(false);
        assert_eq!(state.notes[state.active].title.text, second);
    }

    #[test]
    fn moving_a_family_carries_all_its_branches() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        workspace.create_folder("Archive", "").unwrap();
        let source = workspace.create("Story", "", "goal", "source").unwrap();
        let branch = workspace.branch(&source, "branch").unwrap();
        drop(workspace);
        let mut state = state_at(&root, &store);
        assert_eq!(state.notes.len(), 2);
        assert!(state.move_family_from(&source.family, "", "Archive"));
        assert!(state.notes.iter().all(|note| note.folder == "Archive"));
        assert!(root.path().join("Archive/Story.md").exists());
        assert!(root.path().join("Archive/Story — Alternative 1.md").exists());
        assert!(!root.path().join("Story.md").exists());
        let _ = branch;
    }
}
