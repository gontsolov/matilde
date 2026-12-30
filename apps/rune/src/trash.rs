//! Native Move to Trash: never a permanent delete.
//!
//! Only the selected Markdown file leaves the workspace. Its metadata is archived in
//! trashed_drafts, children reconnect to the removed parent's parent, and snapshots stay
//! untouched. A failed filesystem move rolls the database transaction back.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use rune::{Key, KeyEvent};
use rusqlite::params;

use crate::workspace::{Draft, Result, Workspace, message};

fn iso_now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Move the draft's Markdown file to Trash and archive its metadata.
pub fn should_trash_on_shortcut(event: &KeyEvent, sidebar_focused: bool) -> bool {
    sidebar_focused && event.mods.cmd && matches!(event.key, Key::Backspace | Key::Delete)
}

impl Workspace {
    /// Trash only this file. Keep its metadata and snapshots as history, and reconnect
    /// children to the removed parent's parent (preserving family roots).
    pub fn trash<F>(&self, draft: &Draft, move_file: F) -> Result<()>
    where
        F: FnOnce(&Path) -> Result<()>,
    {
        let file = self.url(&draft.path)?;
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS trashed_drafts AS SELECT *, '' AS trashed_at FROM drafts WHERE 0",
            [],
        )?;
        self.db.execute("BEGIN IMMEDIATE", [])?;
        let result = (|| -> Result<()> {
            self.db.execute(
                "INSERT INTO trashed_drafts SELECT *, ?1 FROM drafts WHERE id = ?2",
                params![iso_now(), draft.id],
            )?;
            self.db.execute(
                "UPDATE drafts SET parent = ?1 WHERE parent = ?2",
                params![draft.parent, draft.id],
            )?;
            self.db
                .execute("DELETE FROM drafts WHERE id = ?1", params![draft.id])?;
            move_file(&file)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                if let Err(error) = self.db.execute("COMMIT", []) {
                    let _ = self.db.execute("ROLLBACK", []);
                    return Err(error.into());
                }
                Ok(())
            }
            Err(error) => {
                let _ = self.db.execute("ROLLBACK", []);
                Err(error)
            }
        }
    }

    /// Trash using the platform's native Trash folder.
    pub fn trash_draft(&self, draft: &Draft) -> Result<()> {
        self.trash(draft, native_trash_move)
    }
}

/// The Windows Recycle Bin, through the shell so the file can be restored from there.
#[cfg(windows)]
#[allow(unsafe_code)]
fn recycle(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW,
    };

    // The shell takes a list of names, each ended by a zero, and an empty one to finish.
    let mut names: Vec<u16> = path.as_os_str().encode_wide().collect();
    names.extend([0, 0]);
    // Its own thread: the shell runs a message loop, which must not re-enter the app's.
    let moved = std::thread::spawn(move || {
        // SAFETY: names is double-zero-terminated and outlives the call, the other pointers are
        // null as the documentation allows, and COM is balanced on this thread.
        unsafe {
            let started = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0;
            let mut operation: SHFILEOPSTRUCTW = std::mem::zeroed();
            operation.wFunc = FO_DELETE;
            operation.pFrom = names.as_ptr();
            // Never delete for good silently: where there is no Recycle Bin, Windows asks first.
            operation.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT
                | FOF_WANTNUKEWARNING) as u16;
            let code = SHFileOperationW(&mut operation);
            if started {
                CoUninitialize();
            }
            code == 0 && operation.fAnyOperationsAborted == 0
        }
    })
    .join()
    .unwrap_or(false);
    if moved && fs::symlink_metadata(path).is_err() {
        Ok(())
    } else {
        Err(message("Windows could not move this to the Recycle Bin."))
    }
}

/// The user's native Trash directory.
#[cfg(not(windows))]
pub fn native_trash_directory() -> Result<PathBuf> {
    let home = crate::platform::home_dir()
        .ok_or_else(|| message("The home folder is unavailable."))?;
    #[cfg(target_os = "macos")]
    {
        Ok(home.join(".Trash"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("share"));
        Ok(data.join("Trash").join("files"))
    }
}

/// Move a folder into the native Trash, falling back to a recursive copy across volumes.
pub fn native_trash_move_directory(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_err() {
        return Err(message("The folder is no longer on disk."));
    }
    #[cfg(windows)]
    return recycle(path);
    #[cfg(not(windows))]
    {
        let directory = native_trash_directory()?;
        fs::create_dir_all(&directory)?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| message("The folder has no usable name."))?;
        let target = unique_trash_destination(&directory, file_name);
        match fs::rename(path, &target) {
            Ok(()) => Ok(()),
            Err(error) => {
                if let Err(copy_error) = copy_tree(path, &target) {
                    let _ = fs::remove_dir_all(&target);
                    return Err(copy_error);
                }
                if let Err(remove_error) = fs::remove_dir_all(path) {
                    let _ = fs::remove_dir_all(&target);
                    return Err(remove_error.into());
                }
                let _ = error;
                Ok(())
            }
        }
    }
}

#[cfg(not(windows))]
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// First free destination inside the Trash directory: "Note.md", "Note 2.md", ...
pub fn unique_trash_destination(directory: &Path, file_name: &str) -> PathBuf {
    let candidate = directory.join(file_name);
    if fs::symlink_metadata(&candidate).is_err() {
        return candidate;
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(file_name);
    let extension = path.extension().and_then(|extension| extension.to_str());
    let mut number = 2;
    loop {
        let name = match extension {
            Some(extension) => format!("{stem} {number}.{extension}"),
            None => format!("{stem} {number}"),
        };
        let candidate = directory.join(name);
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        number += 1;
    }
}

/// Move a file into the native Trash, falling back to copy-then-remove across volumes.
pub fn native_trash_move(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_err() {
        return Err(message("The file is no longer on disk."));
    }
    #[cfg(windows)]
    return recycle(path);
    #[cfg(not(windows))]
    {
        let directory = native_trash_directory()?;
        fs::create_dir_all(&directory)?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| message("The file has no usable name."))?;
        let target = unique_trash_destination(&directory, file_name);

        #[cfg(target_os = "linux")]
        let info_target = write_trash_info(&directory, &target, path);

        match fs::rename(path, &target) {
            Ok(()) => {}
            Err(error) => {
                if fs::copy(path, &target).is_err() {
                    let _ = fs::remove_file(&target);
                    #[cfg(target_os = "linux")]
                    if let Some(info) = &info_target {
                        let _ = fs::remove_file(info);
                    }
                    return Err(error.into());
                }
                if let Err(remove_error) = fs::remove_file(path) {
                    let _ = fs::remove_file(&target);
                    return Err(remove_error.into());
                }
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn write_trash_info(files_directory: &Path, target: &Path, original: &Path) -> Option<PathBuf> {
    let root = files_directory.parent()?.join("info");
    fs::create_dir_all(&root).ok()?;
    let name = target.file_name()?.to_str()?;
    let info = root.join(format!("{name}.trashinfo"));
    let path_line = percent_encode_path(original);
    let contents = format!(
        "[Trash Info]\nPath={path_line}\nDeletionDate={}\n",
        chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")
    );
    fs::write(&info, contents).ok()?;
    Some(info)
}

#[cfg(target_os = "linux")]
fn percent_encode_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut encoded = String::new();
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use rune::Mods;
    use std::fs;
    use tempfile::tempdir;

    fn open_temp() -> (tempfile::TempDir, tempfile::TempDir, Workspace) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        (root, store, workspace)
    }

    fn move_to(folder: &Path) -> impl FnOnce(&Path) -> Result<()> + '_ {
        move |file: &Path| {
            let name = file.file_name().unwrap();
            fs::rename(file, folder.join(name))?;
            Ok(())
        }
    }

    /// Puts a real file in the Recycle Bin: `cargo test recycle_bin -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn files_and_folders_go_to_the_recycle_bin() {
        let root = tempdir().unwrap();
        let file = root.path().join("Matilde recycle test.md");
        fs::write(&file, "words").unwrap();
        native_trash_move(&file).unwrap();
        assert!(!file.exists());
        let folder = root.path().join("Matilde recycle folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("One.md"), "words").unwrap();
        native_trash_move_directory(&folder).unwrap();
        assert!(!folder.exists());
        assert!(native_trash_move(&file).is_err());
    }

    #[test]
    fn trashing_archives_metadata_reconnects_children_and_keeps_snapshots() {
        let (root, store, workspace) = open_temp();
        let trash = tempdir().unwrap();
        let original = workspace
            .create("Story", "", "Finish it", "root text")
            .unwrap();
        let parent = workspace.branch(&original, "parent text").unwrap();
        let child = workspace.branch(&parent, "child text").unwrap();
        let sibling = workspace.branch(&original, "sibling text").unwrap();
        let snapshots_before: Vec<(String, String, String)> = {
            let mut statement = workspace
                .db
                .prepare("SELECT id, source, child FROM snapshots ORDER BY id")
                .unwrap();
            let rows = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap();
            rows.map(|row| row.unwrap()).collect()
        };
        let snapshot_files: Vec<PathBuf> = fs::read_dir(root.path().join(".matilde/snapshots"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(snapshot_files.len(), 3);

        workspace.trash(&parent, move_to(trash.path())).unwrap();

        assert!(workspace.draft(&parent.id).unwrap().is_none());
        assert!(!root.path().join(&parent.path).exists());
        assert!(trash.path().join("Story — Alternative 1.md").exists());

        // The child reconnects to the removed parent's parent (the family root).
        let stored_child = workspace.draft(&child.id).unwrap().unwrap();
        assert_eq!(stored_child.parent.as_deref(), Some(original.id.as_str()));
        assert_eq!(stored_child.family, original.family);
        let stored_original = workspace.draft(&original.id).unwrap().unwrap();
        assert!(stored_original.parent.is_none());
        let stored_sibling = workspace.draft(&sibling.id).unwrap().unwrap();
        assert_eq!(stored_sibling.parent.as_deref(), Some(original.id.as_str()));

        // Archived metadata keeps the row and a timestamp.
        let archived: Vec<(String, Option<String>, String)> = {
            let mut statement = workspace
                .db
                .prepare("SELECT id, parent, trashed_at FROM trashed_drafts")
                .unwrap();
            let rows = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap();
            rows.map(|row| row.unwrap()).collect()
        };
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].0, parent.id);
        assert_eq!(archived[0].1.as_deref(), Some(original.id.as_str()));
        assert!(archived[0].2.ends_with('Z'));

        // Snapshots are untouched.
        let snapshots_after: Vec<(String, String, String)> = {
            let mut statement = workspace
                .db
                .prepare("SELECT id, source, child FROM snapshots ORDER BY id")
                .unwrap();
            let rows = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap();
            rows.map(|row| row.unwrap()).collect()
        };
        assert_eq!(snapshots_after, snapshots_before);
        for file in snapshot_files {
            assert!(file.exists());
        }

        drop(workspace);
        let reopened = Workspace::open(root.path(), store.path()).unwrap();
        assert!(reopened.draft(&parent.id).unwrap().is_none());
        assert_eq!(
            reopened
                .draft(&child.id)
                .unwrap()
                .unwrap()
                .parent
                .as_deref(),
            Some(original.id.as_str())
        );
    }

    #[test]
    fn trashing_a_family_root_leaves_children_as_roots_in_the_same_family() {
        let (_root, _store, workspace) = open_temp();
        let trash = tempdir().unwrap();
        let original = workspace.create("Root", "", "", "root").unwrap();
        let left = workspace.branch(&original, "left").unwrap();
        let right = workspace.branch(&original, "right").unwrap();
        workspace.trash(&original, move_to(trash.path())).unwrap();
        for branch in [left, right] {
            let stored = workspace.draft(&branch.id).unwrap().unwrap();
            assert!(stored.parent.is_none());
            assert_eq!(stored.family, original.family);
        }
    }

    #[test]
    fn failed_trash_move_rolls_back_metadata_and_keeps_the_file() {
        let (root, _store, workspace) = open_temp();
        let original = workspace.create("Keep", "", "", "keep me").unwrap();
        let child = workspace.branch(&original, "keep me").unwrap();
        let before = workspace.all_drafts().unwrap().len();

        let error = workspace
            .trash(&original, |_| Err(message("Trash is unavailable")))
            .unwrap_err();
        assert!(error.to_string().contains("unavailable"));

        assert_eq!(workspace.all_drafts().unwrap().len(), before);
        let stored = workspace.draft(&original.id).unwrap().unwrap();
        assert_eq!(stored.path, "Keep.md");
        assert!(root.path().join("Keep.md").exists());
        assert_eq!(
            fs::read_to_string(root.path().join("Keep.md")).unwrap(),
            "keep me"
        );
        let stored_child = workspace.draft(&child.id).unwrap().unwrap();
        assert_eq!(stored_child.parent.as_deref(), Some(original.id.as_str()));
        let archived: i64 = workspace
            .db
            .query_row("SELECT count(*) FROM trashed_drafts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(archived, 0);
    }

    #[test]
    fn trash_destination_names_avoid_collisions() {
        let directory = tempdir().unwrap();
        let first = unique_trash_destination(directory.path(), "Note.md");
        assert_eq!(first.file_name().unwrap(), "Note.md");
        fs::write(&first, "first").unwrap();
        let second = unique_trash_destination(directory.path(), "Note.md");
        assert_eq!(second.file_name().unwrap(), "Note 2.md");
        fs::write(&second, "second").unwrap();
        let third = unique_trash_destination(directory.path(), "Note.md");
        assert_eq!(third.file_name().unwrap(), "Note 3.md");
        assert_eq!(fs::read_to_string(&first).unwrap(), "first");
    }

    #[test]
    fn command_delete_only_trashes_when_the_sidebar_owns_focus() {
        let command_backspace = KeyEvent {
            key: Key::Backspace,
            mods: Mods {
                cmd: true,
                ..Mods::NONE
            },
        };
        assert!(should_trash_on_shortcut(&command_backspace, true));
        assert!(!should_trash_on_shortcut(&command_backspace, false));
        let plain_backspace = KeyEvent {
            key: Key::Backspace,
            mods: Mods::NONE,
        };
        assert!(!should_trash_on_shortcut(&plain_backspace, true));
        let command_text = KeyEvent {
            key: Key::Command('x'),
            mods: Mods {
                cmd: true,
                ..Mods::NONE
            },
        };
        assert!(!should_trash_on_shortcut(&command_text, true));
    }
}
