//! Workspace folders and moving notes between them, compatible with MatildeKit's
//! NoteMove.swift.
//!
//! Moving a draft keeps its identity, family, snapshots and image references intact.
//! Existing files are never replaced: names are collision-checked against disk and
//! metadata, and every filesystem change is rolled back if the move fails.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::params;

use crate::workspace::{Draft, Result, Workspace, message};

impl Workspace {
    /// Create a visible folder directly under the workspace or another folder.
    #[allow(dead_code)]
    pub fn create_folder(&self, name: &str, parent: &str) -> Result<String> {
        let name = Self::valid_name(name)?;
        let path = if parent.is_empty() {
            name
        } else {
            self.valid_folder(parent)?;
            format!("{parent}/{name}")
        };
        let target = self.url(&path)?;
        if fs::symlink_metadata(&target).is_ok() {
            return Err(message("That folder already exists."));
        }
        fs::create_dir(&target)?;
        Ok(path)
    }

    /// A visible, existing folder target (or the workspace root for the empty folder).
    pub fn valid_folder(&self, folder: &str) -> Result<PathBuf> {
        if folder.is_empty() {
            return Ok(self.root.clone());
        }
        if folder.split('/').any(|part| part.starts_with('.')) {
            return Err(message("Notes can only move into visible folders."));
        }
        let target = self.url(folder)?;
        let metadata =
            fs::metadata(&target).map_err(|_| message("That folder is no longer available."))?;
        if !metadata.is_dir() {
            return Err(message("That folder is no longer available."));
        }
        Ok(target)
    }

    /// Drafts shown as one sidebar row: the family members stored in that folder.
    pub fn movable_note(&self, family: &str, folder: &str) -> Result<Vec<Draft>> {
        Ok(self
            .all_drafts()?
            .into_iter()
            .filter(|draft| draft.family == family && draft.folder() == folder)
            .filter(|draft| {
                self.url(&draft.path)
                    .map(|path| fs::symlink_metadata(path).is_ok())
                    .unwrap_or(false)
            })
            .collect())
    }

    /// The first free "Title.md", "Title 2.md", ... in folder, avoiding files on disk,
    /// metadata rows and paths already reserved by the same move.
    pub fn available_path(
        &self,
        title: &str,
        folder: &str,
        reserved: &HashSet<String>,
    ) -> Result<String> {
        let mut taken: HashSet<String> = self
            .all_raw_drafts()?
            .into_iter()
            .map(|draft| draft.path)
            .collect();
        taken.extend(reserved.iter().cloned());
        let mut name = title.to_string();
        let mut number = 2;
        loop {
            let path = self.file_path(&name, folder)?;
            let on_disk = fs::symlink_metadata(self.url(&path)?).is_ok();
            if !taken.contains(&path) && !on_disk {
                return Ok(path);
            }
            name = format!("{title} {number}");
            number += 1;
        }
    }

    /// Relative .assets/... image references written by Matilde.
    pub fn asset_references(text: &str) -> Vec<String> {
        let mut references = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find("![") {
            let after = &rest[start + 2..];
            let Some(close_bracket) = after.find("](") else {
                break;
            };
            let target_text = &after[close_bracket + 2..];
            let Some(close) =
                target_text.find(|character: char| character == ')' || character.is_whitespace())
            else {
                break;
            };
            if target_text[close..].starts_with(')') {
                let raw = &target_text[..close];
                if let Some(decoded) = percent_decode(raw) {
                    if decoded.starts_with(".assets/") && !decoded.contains(':') {
                        let parts: Vec<&str> = decoded.split('/').collect();
                        if parts.len() == 2
                            && !parts[1].is_empty()
                            && !decoded.ends_with('/')
                            && !references.contains(&decoded)
                        {
                            references.push(decoded);
                        }
                    }
                }
                rest = &target_text[close + 1..];
            } else {
                rest = &target_text[close..];
            }
        }
        references
    }

    /// Move drafts into folder. Returns the new path for each moved draft id.
    /// Referenced images are copied, not moved, because other drafts and snapshots may
    /// share them.
    pub fn move_drafts<F>(
        &self,
        drafts: &[Draft],
        folder: &str,
        mut move_item: F,
    ) -> Result<HashMap<String, String>>
    where
        F: FnMut(&Path, &Path) -> io::Result<()>,
    {
        self.valid_folder(folder)?;
        let pending: Vec<&Draft> = drafts
            .iter()
            .filter(|draft| draft.folder() != folder)
            .collect();
        if pending.is_empty() {
            return Ok(HashMap::new());
        }

        let mut plan: Vec<(&Draft, PathBuf, PathBuf, String)> = Vec::new();
        let mut reserved: HashSet<String> = HashSet::new();
        for draft in pending {
            let from = self.url(&draft.path)?;
            if fs::symlink_metadata(&from).is_err() {
                return Err(message(format!(
                    "'{}' is no longer on disk.",
                    draft.title()
                )));
            }
            let path = self.available_path(&draft.title(), folder, &reserved)?;
            reserved.insert(path.clone());
            let to = self.url(&path)?;
            plan.push((draft, from, to, path));
        }

        // Check every referenced image before changing anything.
        let mut assets: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (draft, _, _, _) in &plan {
            let body = self.read(draft)?;
            for reference in Self::asset_references(&body) {
                let source_relative = if draft.folder().is_empty() {
                    reference.clone()
                } else {
                    format!("{}/{reference}", draft.folder())
                };
                let source = self.url(&source_relative)?;
                if fs::symlink_metadata(&source).is_err() {
                    continue;
                }
                let target_relative = if folder.is_empty() {
                    reference.clone()
                } else {
                    format!("{folder}/{reference}")
                };
                let target = self.url(&target_relative)?;
                if assets.iter().any(|(_, planned)| planned == &target) {
                    continue;
                }
                if fs::symlink_metadata(&target).is_ok() {
                    let same = fs::read(&source)
                        .ok()
                        .zip(fs::read(&target).ok())
                        .map(|(left, right)| left == right)
                        .unwrap_or(false);
                    if !same {
                        let name = target
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("image");
                        return Err(message(format!(
                            "A different image named {name} already exists in that folder."
                        )));
                    }
                    continue;
                }
                assets.push((source, target));
            }
        }

        let mut copied: Vec<PathBuf> = Vec::new();
        let mut created_directories: Vec<PathBuf> = Vec::new();
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();

        let outcome = (|| -> Result<()> {
            self.db.execute("BEGIN IMMEDIATE", [])?;
            let result = (|| -> Result<()> {
                for (source, target) in &assets {
                    if let Some(directory) = target.parent() {
                        if !directory.exists() {
                            fs::create_dir(directory)?;
                            created_directories.push(directory.to_path_buf());
                        }
                    }
                    fs::copy(source, target)?;
                    copied.push(target.clone());
                }
                for (draft, from, to, path) in &plan {
                    self.db.execute(
                        "UPDATE drafts SET path = ?1 WHERE id = ?2",
                        params![path, draft.id],
                    )?;
                    if fs::symlink_metadata(to).is_ok() {
                        return Err(message("A file with that name already exists."));
                    }
                    move_item(from, to)?;
                    moved.push((from.clone(), to.clone()));
                }
                Ok(())
            })();
            match result {
                Ok(()) => {
                    self.db.execute("COMMIT", [])?;
                    Ok(())
                }
                Err(error) => {
                    let _ = self.db.execute("ROLLBACK", []);
                    Err(error)
                }
            }
        })();

        if let Err(error) = outcome {
            for (from, to) in moved.iter().rev() {
                let _ = fs::rename(to, from);
            }
            for file in &copied {
                let _ = fs::remove_file(file);
            }
            for directory in created_directories.iter().rev() {
                let _ = fs::remove_dir(directory);
            }
            return Err(error);
        }

        Ok(plan
            .into_iter()
            .map(|(draft, _, _, path)| (draft.id.clone(), path))
            .collect())
    }

    /// Convenience wrapper using a same-volume rename.
    pub fn move_drafts_native(
        &self,
        drafts: &[Draft],
        folder: &str,
    ) -> Result<HashMap<String, String>> {
        self.move_drafts(drafts, folder, |from, to| fs::rename(from, to))
    }
}

fn percent_decode(value: &str) -> Option<String> {
    if !value.contains('%') {
        return Some(value.to_string());
    }
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            let byte = u8::from_str_radix(hex, 16).ok()?;
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use std::fs;
    use tempfile::tempdir;

    fn open_temp() -> (tempfile::TempDir, tempfile::TempDir, Workspace) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        (root, store, workspace)
    }

    #[test]
    fn creates_folders_and_rejects_hidden_or_duplicate_names() {
        let (root, _store, workspace) = open_temp();
        let created = workspace.create_folder("Essays", "").unwrap();
        assert_eq!(created, "Essays");
        assert!(root.path().join("Essays").is_dir());
        assert!(workspace.create_folder("Essays", "").is_err());
        assert!(workspace.create_folder(".hidden", "").is_err());
        assert!(workspace.create_folder("Deep", "Essays").is_ok());
        assert!(root.path().join("Essays/Deep").is_dir());
        assert!(workspace.create_folder("Bad/Name", "").is_err());
        assert!(workspace.valid_folder("../outside").is_err());
        assert!(workspace.valid_folder(".assets").is_err());
        assert!(workspace.valid_folder("Missing").is_err());
        assert_eq!(workspace.valid_folder("").unwrap(), workspace.root());
    }

    #[test]
    fn moving_notes_never_overwrites_and_keeps_ids_and_metadata() {
        let (root, _store, workspace) = open_temp();
        workspace.create_folder("Inbox", "").unwrap();
        workspace.create_folder("Archive", "").unwrap();
        let draft = workspace
            .create("Note", "Inbox", "A goal", "inbox content")
            .unwrap();
        let mut other_family = workspace
            .create("Other", "Inbox", "", "other content")
            .unwrap();
        let archive_existing = workspace
            .create("Note", "Archive", "", "archive content")
            .unwrap();
        // A file that exists only on disk still reserves its name.
        fs::write(root.path().join("Archive/Note 2.md"), "external").unwrap();

        let drafts = workspace.movable_note(&draft.family, "Inbox").unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].id, draft.id);

        let moves = workspace.move_drafts_native(&drafts, "Archive").unwrap();
        assert_eq!(moves.get(&draft.id).unwrap(), "Archive/Note 3.md");
        assert!(!root.path().join("Inbox/Note.md").exists());
        assert_eq!(
            fs::read_to_string(root.path().join("Archive/Note 3.md")).unwrap(),
            "inbox content"
        );
        // Existing files are untouched.
        assert_eq!(
            fs::read_to_string(root.path().join("Archive/Note.md")).unwrap(),
            "archive content"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("Archive/Note 2.md")).unwrap(),
            "external"
        );
        // Identity, family, goal and dates survive the move.
        let stored = workspace.draft(&draft.id).unwrap().unwrap();
        assert_eq!(stored.path, "Archive/Note 3.md");
        assert_eq!(stored.family, draft.family);
        assert_eq!(stored.goal, "A goal");
        assert!(stored.edited_at.unwrap() > 0.0);

        // A draft already in the destination folder is not moved again.
        assert!(
            workspace
                .move_drafts_native(&[stored.clone()], "Archive")
                .unwrap()
                .is_empty()
        );

        // Other families are left alone.
        other_family.path = "Inbox/Other.md".into();
        assert_eq!(
            workspace.draft(&other_family.id).unwrap().unwrap().path,
            "Inbox/Other.md"
        );
        assert_eq!(
            workspace.draft(&archive_existing.id).unwrap().unwrap().path,
            "Archive/Note.md"
        );
    }

    #[test]
    fn moving_two_same_titled_notes_reserves_unique_names() {
        let (root, _store, workspace) = open_temp();
        workspace.create_folder("A", "").unwrap();
        workspace.create_folder("B", "").unwrap();
        let first = workspace.create("Same", "A", "", "one").unwrap();
        let second = workspace.create("Same", "B", "", "two").unwrap();
        // Move the B note away first so both can meet in C later.
        workspace.create_folder("C", "").unwrap();
        let drafts = workspace.all_drafts().unwrap();
        let moves = workspace.move_drafts_native(&drafts, "C").unwrap();
        drop((first, second));
        let paths: HashSet<&str> = moves.values().map(String::as_str).collect();
        assert!(paths.contains("C/Same.md"));
        assert!(paths.contains("C/Same 2.md"));
        assert_eq!(
            fs::read_to_string(root.path().join("C/Same.md")).unwrap(),
            "one"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("C/Same 2.md")).unwrap(),
            "two"
        );
    }

    #[test]
    fn moving_copies_assets_and_rejects_conflicting_images() {
        let (root, _store, workspace) = open_temp();
        workspace.create_folder("Inbox", "").unwrap();
        workspace.create_folder("Archive", "").unwrap();
        fs::create_dir_all(root.path().join("Inbox/.assets")).unwrap();
        fs::write(root.path().join("Inbox/.assets/photo.png"), b"image-bytes").unwrap();
        let draft = workspace
            .create("With image", "Inbox", "", "See ![photo](.assets/photo.png)")
            .unwrap();
        assert_eq!(
            Workspace::asset_references(
                "See ![photo](.assets/photo.png) and ![x](.assets/photo 2.png)"
            ),
            vec![".assets/photo.png".to_string()]
        );
        assert_eq!(
            Workspace::asset_references("![x](.assets/photo%202.png)"),
            vec![".assets/photo 2.png".to_string()]
        );
        assert_eq!(
            Workspace::asset_references("![x](https://example.com/a.png)"),
            Vec::<String>::new()
        );

        let moves = workspace
            .move_drafts_native(&[draft.clone()], "Archive")
            .unwrap();
        assert_eq!(moves.get(&draft.id).unwrap(), "Archive/With image.md");
        assert_eq!(
            fs::read(root.path().join("Archive/.assets/photo.png")).unwrap(),
            b"image-bytes"
        );
        // Originals stay for snapshots and other drafts.
        assert!(root.path().join("Inbox/.assets/photo.png").exists());

        // A different image with the same name in the destination refuses the move.
        workspace.create_folder("Third", "").unwrap();
        fs::create_dir_all(root.path().join("Third/.assets")).unwrap();
        fs::write(root.path().join("Third/.assets/photo.png"), b"different").unwrap();
        let moved = workspace.draft(&draft.id).unwrap().unwrap();
        let error = workspace
            .move_drafts_native(&[moved.clone()], "Third")
            .unwrap_err();
        assert!(error.to_string().contains("different image"));
        assert_eq!(
            workspace.draft(&draft.id).unwrap().unwrap().path,
            moved.path
        );
        assert_eq!(
            fs::read(root.path().join("Third/.assets/photo.png")).unwrap(),
            b"different"
        );
        // An identical image is fine.
        fs::write(root.path().join("Third/.assets/photo.png"), b"image-bytes").unwrap();
        assert_eq!(
            workspace
                .move_drafts_native(&[moved], "Third")
                .unwrap()
                .get(&draft.id)
                .unwrap(),
            "Third/With image.md"
        );
    }

    #[test]
    fn failed_move_rolls_back_files_and_metadata() {
        let (root, _store, workspace) = open_temp();
        workspace.create_folder("From", "").unwrap();
        workspace.create_folder("To", "").unwrap();
        let first = workspace.create("One", "From", "", "one").unwrap();
        let second = workspace.create("Two", "From", "", "two").unwrap();
        let drafts = vec![first.clone(), second.clone()];

        let mut count = 0;
        let result = workspace.move_drafts(&drafts, "To", |from, to| {
            count += 1;
            if count == 2 {
                return Err(io::Error::other("disk full"));
            }
            fs::rename(from, to)
        });
        assert!(result.is_err());
        assert!(root.path().join("From/One.md").exists());
        assert!(root.path().join("From/Two.md").exists());
        assert!(!root.path().join("To/One.md").exists());
        assert_eq!(
            workspace.draft(&first.id).unwrap().unwrap().path,
            "From/One.md"
        );
        assert_eq!(
            workspace.draft(&second.id).unwrap().unwrap().path,
            "From/Two.md"
        );
    }
}
