//! Side-by-side draft comparison: a second, independent editable buffer that owns its
//! own text, autosave debounce and recovery handling. It never changes workspace
//! selection and flushes on close, switch and quit (mirrors Matilde's DraftComparison).

use std::fs;
use std::time::SystemTime;

use rune::TextEdit;
use uuid::Uuid;

use crate::model::{AUTOSAVE_DEBOUNCE, Note, State, body_edit};
use crate::workspace::{Draft, Result, Workspace};

pub struct Comparison {
    pub draft_id: String,
    pub title: String,
    pub goal: String,
    /// Workspace-relative folder of the draft, for resolving its local images.
    pub folder: String,
    pub body: TextEdit,
    saved_body: String,
    observed_body: String,
    disk_mtime: Option<SystemTime>,
    disk_len: u64,
    pub error: Option<String>,
    pub autosave_due: Option<f64>,
}

impl Comparison {
    pub fn has_unsaved_text(&self) -> bool {
        self.body.text != self.saved_body
    }

    pub fn open(workspace: &Workspace, draft: &Draft) -> Result<Self> {
        let body = workspace.read(draft)?;
        let mut comparison = Self {
            draft_id: draft.id.clone(),
            title: draft.title(),
            goal: draft.goal.clone(),
            folder: draft.folder(),
            body: body_edit(&body),
            saved_body: body.clone(),
            observed_body: body,
            disk_mtime: None,
            disk_len: 0,
            error: None,
            autosave_due: None,
        };
        comparison.refresh_disk_stamp(workspace);
        Ok(comparison)
    }

    /// Deterministic in-memory comparison for headless snapshots.
    pub fn from_note(note: &Note) -> Self {
        let body = note.body.text.clone();
        Self {
            draft_id: note.draft_id.clone(),
            title: note.title.text.clone(),
            goal: note.goal.text.clone(),
            folder: note.folder.clone(),
            body: body_edit(&body),
            saved_body: body.clone(),
            observed_body: body,
            disk_mtime: None,
            disk_len: 0,
            error: None,
            autosave_due: None,
        }
    }

    fn refresh_disk_stamp(&mut self, workspace: &Workspace) {
        let stamp = workspace
            .url(&self.draft_path(workspace))
            .ok()
            .and_then(|path| fs::metadata(path).ok());
        match stamp {
            Some(meta) => {
                self.disk_mtime = meta.modified().ok();
                self.disk_len = meta.len();
            }
            None => {
                self.disk_mtime = None;
                self.disk_len = 0;
            }
        }
    }

    fn draft_path(&self, workspace: &Workspace) -> String {
        workspace
            .draft(&self.draft_id)
            .ok()
            .flatten()
            .map(|draft| draft.path)
            .unwrap_or_default()
    }

    /// Observe the comparison buffer at logical time now; returns the new debounce
    /// deadline when the text changed since the last observation.
    pub fn observe_edits(&mut self, now: f64) -> Option<f64> {
        if self.body.text == self.observed_body {
            return None;
        }
        self.observed_body = self.body.text.clone();
        let due = now + AUTOSAVE_DEBOUNCE;
        self.autosave_due = Some(due);
        Some(due)
    }

    /// Flush the comparison buffer to its own draft. Refreshes metadata first so a
    /// rename or move never redirects writes to the old path.
    pub fn flush(&mut self, workspace: &Workspace) -> Result<bool> {
        self.autosave_due = None;
        let Some(current) = workspace.draft(&self.draft_id)? else {
            self.error = Some(
                "This comparison draft was moved or removed. Your text is still open here.".into(),
            );
            return Ok(false);
        };
        self.title = current.title();
        self.goal = current.goal.clone();
        self.folder = current.folder();
        let disk = workspace.read(&current)?;
        let mut changed = false;
        if disk != self.saved_body {
            // The file changed outside this buffer. Preserve any unsaved comparison text.
            if self.body.text != self.saved_body {
                let preserved = self.body.text.clone();
                match write_recovery(workspace, &self.draft_id, &preserved) {
                    Ok(path) => {
                        self.error = Some(format!(
                            "The comparison draft changed on disk. Your unsaved text was preserved at {}.",
                            path.display()
                        ));
                    }
                    Err(error) => {
                        self.error = Some(format!(
                            "The comparison draft changed on disk, and its unsaved text could not be preserved: {error}"
                        ));
                    }
                }
            }
            self.body = body_edit(&disk);
            self.saved_body = disk.clone();
            self.observed_body = disk;
            changed = true;
        } else if self.body.text != self.saved_body {
            workspace.save(&current, &self.body.text)?;
            self.saved_body = self.body.text.clone();
            self.observed_body = self.body.text.clone();
            changed = true;
        } else {
            self.observed_body = self.body.text.clone();
        }
        self.refresh_disk_stamp(workspace);
        Ok(changed)
    }

    /// Periodically reload external edits to the compared draft.
    pub fn check_external(&mut self, workspace: &Workspace) -> bool {
        let Ok(Some(current)) = workspace.draft(&self.draft_id) else {
            return false;
        };
        let mut changed = false;
        if self.title != current.title() {
            self.title = current.title();
            changed = true;
        }
        if self.goal != current.goal {
            self.goal = current.goal.clone();
            changed = true;
        }
        let Ok(path) = workspace.url(&current.path) else {
            return changed;
        };
        let Ok(meta) = fs::metadata(&path) else {
            return changed;
        };
        let mtime = meta.modified().ok();
        let len = meta.len();
        if self.disk_mtime == mtime && self.disk_len == len {
            return changed;
        }
        let Ok(disk) = workspace.read(&current) else {
            return changed;
        };
        if disk == self.saved_body {
            self.disk_mtime = mtime;
            self.disk_len = len;
            return changed;
        }
        if self.body.text != self.saved_body {
            let preserved = self.body.text.clone();
            if let Ok(recovery) = write_recovery(workspace, &self.draft_id, &preserved) {
                self.error = Some(format!(
                    "The comparison draft changed on disk. Your unsaved text was preserved at {}.",
                    recovery.display()
                ));
            }
        }
        self.body = body_edit(&disk);
        self.saved_body = disk.clone();
        self.observed_body = disk;
        self.disk_mtime = mtime;
        self.disk_len = len;
        true
    }
}

fn write_recovery(workspace: &Workspace, draft_id: &str, text: &str) -> Result<std::path::PathBuf> {
    let directory = workspace.root.join(".matilde").join("recovery");
    fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{draft_id}-{}.md", Uuid::new_v4()));
    fs::write(&path, text.as_bytes())?;
    Ok(path)
}

impl State {
    /// The note shown by default when comparison opens: a sibling branch if one exists,
    /// otherwise any other note.
    pub fn default_comparison_index(&self) -> Option<usize> {
        let active = self.notes.get(self.active)?;
        if !active.family.is_empty() {
            if let Some(index) = self.notes.iter().position(|note| {
                note.id != active.id && note.family == active.family && !note.family.is_empty()
            }) {
                return Some(index);
            }
        }
        if self.notes.len() > 1 {
            Some((self.active + 1) % self.notes.len())
        } else {
            None
        }
    }

    /// Open a note side-by-side in an independent editable comparison pane.
    pub fn open_comparison_for(&mut self, index: usize) -> bool {
        if index >= self.notes.len() || index == self.active {
            return false;
        }
        // Capture identity before flushing: saving the active note may re-sort the list.
        let draft_id = self.notes[index].draft_id.clone();
        if self.focus_note_elsewhere(&draft_id) {
            return false;
        }
        self.flush_active();
        self.flush_comparison();
        let sample_index = self
            .notes
            .iter()
            .position(|note| note.draft_id == draft_id)
            .unwrap_or(index);
        let Some(workspace) = self.workspace.as_ref() else {
            if let Some(note) = self.notes.get(sample_index) {
                self.comparison = Some(Comparison::from_note(note));
                return true;
            }
            return false;
        };
        if draft_id.is_empty() {
            if let Some(note) = self.notes.get(sample_index) {
                self.comparison = Some(Comparison::from_note(note));
                return true;
            }
            return false;
        }
        let Ok(Some(draft)) = workspace.draft(&draft_id) else {
            return false;
        };
        match Comparison::open(workspace, &draft) {
            Ok(comparison) => {
                self.comparison = Some(comparison);
                self.publish_window();
                true
            }
            Err(error) => {
                eprintln!("Matilde: could not open comparison: {error}");
                false
            }
        }
    }

    /// Toggle comparison mode: open with a sensible second draft or close and flush.
    pub fn toggle_comparison(&mut self) -> bool {
        if self.comparison.is_some() {
            self.close_comparison();
            return true;
        }
        if let Some(index) = self.default_comparison_index() {
            return self.open_comparison_for(index);
        }
        false
    }

    /// Flush and close the comparison pane.
    pub fn close_comparison(&mut self) -> bool {
        let changed = self.flush_comparison();
        self.comparison = None;
        if self.find.pane == crate::pane::Pane::Comparison {
            self.find.open = false;
            self.find.pane = crate::pane::Pane::Main;
        }
        changed
    }

    /// Flush the comparison buffer now. Does nothing when no comparison is open or when
    /// running on deterministic sample data.
    pub fn flush_comparison(&mut self) -> bool {
        let Some(workspace) = self.workspace.as_ref() else {
            if let Some(comparison) = self.comparison.as_mut() {
                comparison.autosave_due = None;
                comparison.observed_body = comparison.body.text.clone();
                comparison.saved_body = comparison.body.text.clone();
            }
            return false;
        };
        let Some(comparison) = self.comparison.as_mut() else {
            return false;
        };
        match comparison.flush(workspace) {
            Ok(changed) => changed,
            Err(error) => {
                comparison.error = Some(error.to_string());
                false
            }
        }
    }

    pub fn observe_comparison_edits(&mut self, now: f64) -> Option<f64> {
        self.comparison.as_mut()?.observe_edits(now)
    }

    pub fn flush_comparison_if_due(&mut self, now: f64) -> bool {
        let due = self.comparison.as_ref().and_then(|c| c.autosave_due);
        match due {
            Some(due) if now >= due => self.flush_comparison(),
            _ => false,
        }
    }

    /// Reload external edits in the comparison pane during the periodic check.
    pub fn check_comparison_external(&mut self) -> bool {
        let Some(workspace) = self.workspace.as_ref() else {
            return false;
        };
        let Some(comparison) = self.comparison.as_mut() else {
            return false;
        };
        comparison.check_external(workspace)
    }

    /// Switch the comparison pane to the next other draft, flushing the previous one.
    pub fn cycle_comparison(&mut self) -> bool {
        self.flush_active();
        if self.notes.len() < 2 {
            return false;
        }
        let current = self.comparison.as_ref().map(|c| c.draft_id.clone());
        let mut candidates: Vec<usize> = (0..self.notes.len())
            .filter(|index| *index != self.active)
            .filter(|index| Some(self.notes[*index].draft_id.as_str()) != current.as_deref())
            .collect();
        if candidates.is_empty() {
            candidates = (0..self.notes.len())
                .filter(|index| *index != self.active)
                .collect();
        }
        // Prefer the next family sibling when there is one.
        let family = self.notes[self.active].family.clone();
        let next = candidates
            .iter()
            .copied()
            .find(|index| !family.is_empty() && self.notes[*index].family == family)
            .or_else(|| candidates.first().copied());
        match next {
            Some(index) => self.open_comparison_for(index),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Screen;
    use crate::workspace::Workspace;
    use std::fs;
    use tempfile::tempdir;

    fn workspace_with_two() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        Workspace,
        Draft,
        Draft,
    ) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let first = workspace.create("First", "", "Goal A", "alpha").unwrap();
        let second = workspace.create("Second", "", "Goal B", "beta").unwrap();
        (root, store, workspace, first, second)
    }

    fn index_of(state: &State, draft_id: &str) -> usize {
        state
            .notes
            .iter()
            .position(|note| note.draft_id == draft_id)
            .unwrap()
    }

    #[test]
    fn comparison_is_independent_and_flushes_to_its_own_draft() {
        let (root, _store, workspace, first, second) = workspace_with_two();
        let mut state = State::loaded(workspace).unwrap();
        let first_index = index_of(&state, &first.id);
        let second_index = index_of(&state, &second.id);
        state.active = first_index;
        state.screen = Screen::Editor;
        assert!(state.open_comparison_for(second_index));
        assert_eq!(state.comparison.as_ref().unwrap().draft_id, second.id);
        assert_eq!(state.comparison.as_ref().unwrap().body.text, "beta");

        state.notes[first_index].body = TextEdit::new("alpha edited in main");
        state.comparison.as_mut().unwrap().body = TextEdit::new("beta edited in comparison");

        assert!(state.flush_active());
        assert_eq!(
            fs::read_to_string(root.path().join("First.md")).unwrap(),
            "alpha edited in main"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("Second.md")).unwrap(),
            "beta"
        );

        assert!(state.flush_comparison());
        assert_eq!(
            fs::read_to_string(root.path().join("Second.md")).unwrap(),
            "beta edited in comparison"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("First.md")).unwrap(),
            "alpha edited in main"
        );
        // Each buffer kept its own text (the flushed note may have re-sorted).
        let first_index = index_of(&state, &first.id);
        assert_eq!(state.notes[first_index].body.text, "alpha edited in main");
        assert_eq!(
            state.comparison.as_ref().unwrap().body.text,
            "beta edited in comparison"
        );
        assert!(
            !state
                .comparison
                .as_ref()
                .unwrap()
                .body
                .text
                .contains("alpha")
        );
    }

    #[test]
    fn switching_main_notes_flushes_and_closes_the_comparison() {
        let (root, _store, workspace, first, second) = workspace_with_two();
        let third = workspace.create("Third", "", "", "gamma").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        let first_index = index_of(&state, &first.id);
        let second_index = index_of(&state, &second.id);
        let third_index = index_of(&state, &third.id);
        state.active = first_index;
        state.open_comparison_for(second_index);
        state.comparison.as_mut().unwrap().body = TextEdit::new("unsaved comparison");
        state.open_note(third_index);
        assert!(state.comparison.is_none());
        assert_eq!(
            fs::read_to_string(root.path().join("Second.md")).unwrap(),
            "unsaved comparison"
        );
        assert_eq!(state.active, third_index);
    }

    #[test]
    fn closing_comparison_flushes_its_pending_edits() {
        let (root, _store, workspace, first, second) = workspace_with_two();
        let mut state = State::loaded(workspace).unwrap();
        let first_index = index_of(&state, &first.id);
        let second_index = index_of(&state, &second.id);
        state.active = first_index;
        state.open_comparison_for(second_index);
        state.comparison.as_mut().unwrap().body = TextEdit::new("pending close");
        assert!(state.close_comparison());
        assert!(state.comparison.is_none());
        assert_eq!(
            fs::read_to_string(root.path().join("Second.md")).unwrap(),
            "pending close"
        );
    }

    #[test]
    fn switching_comparison_target_flushes_the_previous_buffer() {
        let (root, _store, workspace, first, second) = workspace_with_two();
        let third = workspace.create("Third", "", "", "gamma").unwrap();
        workspace.create("Fourth", "", "", "delta").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        let first_index = index_of(&state, &first.id);
        let second_index = index_of(&state, &second.id);
        let third_index = index_of(&state, &third.id);
        state.active = first_index;
        state.open_comparison_for(second_index);
        state.comparison.as_mut().unwrap().body = TextEdit::new("edited second");
        assert!(state.open_comparison_for(third_index));
        assert_eq!(state.comparison.as_ref().unwrap().draft_id, third.id);
        assert_eq!(
            fs::read_to_string(root.path().join("Second.md")).unwrap(),
            "edited second"
        );
    }

    #[test]
    fn comparison_autosave_debounces_and_flushes_when_due() {
        let (root, _store, workspace, first, second) = workspace_with_two();
        let mut state = State::loaded(workspace).unwrap();
        let first_index = index_of(&state, &first.id);
        let second_index = index_of(&state, &second.id);
        state.active = first_index;
        state.open_comparison_for(second_index);
        state.comparison.as_mut().unwrap().body = TextEdit::new("debounced comparison");
        let due = state.observe_comparison_edits(10.0).unwrap();
        assert!((due - 10.65).abs() < 1e-9);
        assert!(!state.flush_comparison_if_due(10.64));
        assert_eq!(
            fs::read_to_string(root.path().join("Second.md")).unwrap(),
            "beta"
        );
        assert!(state.flush_comparison_if_due(10.66));
        assert_eq!(
            fs::read_to_string(root.path().join("Second.md")).unwrap(),
            "debounced comparison"
        );
    }

    #[test]
    fn external_edit_preserves_unsaved_comparison_text_in_recovery() {
        let (root, _store, workspace, first, second) = workspace_with_two();
        let mut state = State::loaded(workspace).unwrap();
        let first_index = index_of(&state, &first.id);
        let second_index = index_of(&state, &second.id);
        state.active = first_index;
        state.open_comparison_for(second_index);
        state.comparison.as_mut().unwrap().body = TextEdit::new("my local comparison edit");
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(root.path().join("Second.md"), "changed on disk").unwrap();

        assert!(state.check_comparison_external());
        let comparison = state.comparison.as_ref().unwrap();
        assert_eq!(comparison.body.text, "changed on disk");
        let error = comparison.error.clone().expect("recovery message");
        assert!(error.replace('\\', "/").contains(".matilde/recovery"));
        let recovery_path = error
            .split("preserved at ")
            .nth(1)
            .unwrap()
            .trim_end_matches('.');
        assert_eq!(
            fs::read_to_string(recovery_path).unwrap(),
            "my local comparison edit"
        );
    }

    #[test]
    fn comparison_prefers_a_family_sibling_by_default() {
        let (_root, _store, workspace, first, second) = workspace_with_two();
        let branch = workspace.branch(&first, "alpha branch").unwrap();
        let third = workspace.create("Third", "", "", "gamma").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        let _ = second;
        let _ = third;
        let first_index = index_of(&state, &first.id);
        state.active = first_index;
        let default_index = state.default_comparison_index().unwrap();
        assert_eq!(state.notes[default_index].draft_id, branch.id);
        assert!(state.toggle_comparison());
        assert_eq!(state.comparison.as_ref().unwrap().draft_id, branch.id);
        assert!(state.toggle_comparison());
        assert!(state.comparison.is_none());
    }
}
