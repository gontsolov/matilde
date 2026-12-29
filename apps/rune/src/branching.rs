//! Draft branching and family naming, compatible with MatildeKit's Workspace.branch
//! and Workspace.branchBase.
//!
//! Branching snapshots the source text into .matilde/snapshots, writes a uniquely
//! named sibling Markdown file, inherits the goal and writing position, and records
//! the parent/family relationship in SQLite. Both drafts remain independently editable.

use std::fs;

use chrono::{SecondsFormat, Utc};
use rusqlite::params;

use crate::workspace::{Draft, Result, Workspace, message, new_id, write_atomic};

/// Matilde's branch naming base: strip any trailing " — Alternative N" repetitions so
/// titles never stack suffixes. Mirrors the macOS regex
/// ( [—–-] Alternative \d+)+$ with the whole-title guard.
pub fn branch_base(title: &str) -> String {
    let mut end = title.len();
    let mut stripped = false;
    while let Some(start) = alternative_suffix_start(&title[..end]) {
        end = start;
        stripped = true;
    }
    if stripped && end > 0 {
        title[..end].to_string()
    } else {
        title.to_string()
    }
}

/// Index of the space that starts a trailing " — Alternative N" (or en/plain dash).
fn alternative_suffix_start(text: &str) -> Option<usize> {
    let before_digits = text.trim_end_matches(|character: char| character.is_ascii_digit());
    if before_digits.len() == text.len() || before_digits.is_empty() {
        return None;
    }
    let before_alternative = before_digits.strip_suffix(" Alternative ")?;
    let (dash_index, dash) = before_alternative.char_indices().next_back()?;
    if !matches!(dash, '—' | '–' | '-') {
        return None;
    }
    let before_dash = &before_alternative[..dash_index];
    before_dash
        .ends_with(' ')
        .then(|| before_dash.len().saturating_sub(1))
}

fn iso_now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

impl Workspace {
    /// Snapshot the source draft and open a new sibling branch with a unique name.
    pub fn branch(&self, source: &Draft, text: &str) -> Result<Draft> {
        self.save(source, text)?;
        let base = branch_base(&source.title());
        let folder = source.folder();
        let mut number = 1;
        let path = loop {
            let candidate = self.file_path(&format!("{base} — Alternative {number}"), &folder)?;
            number += 1;
            let on_disk = fs::symlink_metadata(self.url(&candidate)?).is_ok();
            if !on_disk && self.draft_with_path(&candidate)?.is_none() {
                break candidate;
            }
        };

        let child_id = new_id();
        let snapshot_id = new_id();
        let snapshot_url = self
            .root
            .join(".matilde")
            .join("snapshots")
            .join(format!("{snapshot_id}.md"));
        let snapshot_path = format!(".matilde/snapshots/{snapshot_id}.md");
        let child_url = self.url(&path)?;
        let snapshot_folder = snapshot_url
            .parent()
            .ok_or_else(|| message("The snapshot folder is unavailable."))?;
        fs::create_dir_all(snapshot_folder)?;

        // Write both files first; anything that fails leaves neither file behind.
        write_atomic(&snapshot_url, text.as_bytes())?;
        if let Err(error) = write_atomic(&child_url, text.as_bytes()) {
            let _ = fs::remove_file(&snapshot_url);
            return Err(error);
        }

        let recorded = (|| -> Result<()> {
            self.db.execute("BEGIN IMMEDIATE", [])?;
            let result = self
                .db
                .execute(
                    "INSERT INTO drafts (id, path, family, parent, goal, cursor, scroll) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        child_id,
                        path,
                        source.family,
                        source.id,
                        source.goal,
                        source.cursor,
                        source.scroll
                    ],
                )
                .and_then(|_| {
                    self.db.execute(
                        "INSERT INTO snapshots (id, source, child, path, created) \
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![snapshot_id, source.id, child_id, snapshot_path, iso_now()],
                    )
                });
            match result {
                Ok(_) => {
                    self.db.execute("COMMIT", [])?;
                    Ok(())
                }
                Err(error) => {
                    let _ = self.db.execute("ROLLBACK", []);
                    Err(error.into())
                }
            }
        })();
        if let Err(error) = recorded {
            let _ = fs::remove_file(&snapshot_url);
            let _ = fs::remove_file(&child_url);
            return Err(error);
        }
        // Private comments belong to each draft but follow a branch onto the same passages.
        let _ = self.copy_user_comments(&source.id, &child_id, text);

        let child = Draft {
            id: child_id,
            path,
            family: source.family.clone(),
            parent: Some(source.id.clone()),
            goal: source.goal.clone(),
            cursor: source.cursor,
            scroll: source.scroll,
            created_at: None,
            edited_at: None,
        };
        self.dated(child)
    }

    /// The branches that share a draft family, in creation order (root first).
    #[allow(dead_code)]
    pub fn family_drafts(&self, family: &str) -> Result<Vec<Draft>> {
        let mut drafts: Vec<Draft> = self
            .all_drafts()?
            .into_iter()
            .filter(|draft| draft.family == family)
            .collect();
        drafts.sort_by(|left, right| {
            let left_key = (left.created_at.unwrap_or(0.0), left.path.clone());
            let right_key = (right.created_at.unwrap_or(0.0), right.path.clone());
            left_key
                .partial_cmp(&right_key)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(drafts)
    }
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
    fn branch_base_never_stacks_alternative_suffixes() {
        assert_eq!(branch_base("Letter"), "Letter");
        assert_eq!(branch_base("Letter — Alternative 1"), "Letter");
        assert_eq!(branch_base("Letter — Alternative 2"), "Letter");
        assert_eq!(
            branch_base("Letter — Alternative 1 — Alternative 2"),
            "Letter"
        );
        assert_eq!(branch_base("Letter – Alternative 3"), "Letter");
        assert_eq!(branch_base("Letter - Alternative 4"), "Letter");
        assert_eq!(
            branch_base("Letter — Alternative notes"),
            "Letter — Alternative notes"
        );
        assert_eq!(branch_base(" — Alternative 1"), " — Alternative 1");
    }

    #[test]
    fn branching_snapshots_source_and_creates_unique_inheriting_siblings() {
        let (root, _store, workspace) = open_temp();
        fs::create_dir_all(root.path().join("Essays")).unwrap();
        let original = workspace
            .create("Letter", "Essays", "Say what needs saying", "First draft")
            .unwrap();
        workspace.position(&original.id, 4, 12.5).unwrap();
        let source = workspace.draft(&original.id).unwrap().unwrap();

        let first = workspace.branch(&source, "First draft").unwrap();
        assert_eq!(first.path, "Essays/Letter — Alternative 1.md");
        assert_eq!(first.family, source.family);
        assert_eq!(first.parent.as_deref(), Some(source.id.as_str()));
        assert_eq!(first.goal, "Say what needs saying");
        assert_eq!(first.cursor, 4);
        assert_eq!(first.scroll, 12.5);
        assert_eq!(
            fs::read_to_string(root.path().join("Essays/Letter — Alternative 1.md")).unwrap(),
            "First draft"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("Essays/Letter.md")).unwrap(),
            "First draft"
        );

        // Exactly one immutable snapshot holds the branched text.
        let snapshots: Vec<String> = fs::read_dir(root.path().join(".matilde/snapshots"))
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert_eq!(snapshots, vec!["First draft".to_string()]);

        // Branching the branch still uses the original base name and counts up.
        let second = workspace.branch(&first, "Branch two text").unwrap();
        assert_eq!(second.path, "Essays/Letter — Alternative 2.md");
        assert_eq!(second.family, source.family);
        assert_eq!(second.parent.as_deref(), Some(first.id.as_str()));

        let third = workspace.branch(&source, "Branch three text").unwrap();
        assert_eq!(third.path, "Essays/Letter — Alternative 3.md");

        // An existing file on disk reserves its name even without metadata.
        fs::write(
            root.path().join("Essays/Letter — Alternative 4.md"),
            "external",
        )
        .unwrap();
        let fourth = workspace.branch(&source, "Branch four text").unwrap();
        assert_eq!(fourth.path, "Essays/Letter — Alternative 5.md");
        assert_eq!(
            fs::read_to_string(root.path().join("Essays/Letter — Alternative 4.md")).unwrap(),
            "external"
        );

        let family = workspace.family_drafts(&source.family).unwrap();
        assert_eq!(family.len(), 5);
        assert_eq!(family[0].id, source.id);
    }

    #[test]
    fn branching_records_snapshot_rows_and_avoids_existing_files() {
        let (root, _store, workspace) = open_temp();
        let source = workspace.create("Note", "", "", "Body").unwrap();
        let original_path = root.path().join("Note — Alternative 1.md");
        let before = workspace.all_drafts().unwrap().len();

        fs::write(&original_path, "occupied").unwrap();
        let branch = workspace.branch(&source, "New body").unwrap();
        assert_eq!(branch.path, "Note — Alternative 2.md");
        assert_eq!(fs::read_to_string(&original_path).unwrap(), "occupied");
        let snapshot_row = workspace
            .db
            .query_row(
                "SELECT source, child, path, created FROM snapshots WHERE child = ?1",
                params![branch.id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(snapshot_row.0, source.id);
        assert_eq!(snapshot_row.1, branch.id);
        assert!(snapshot_row.2.starts_with(".matilde/snapshots/"));
        assert!(root.path().join(&snapshot_row.2).exists());
        assert!(snapshot_row.3.ends_with('Z'));
        assert_eq!(workspace.all_drafts().unwrap().len(), before + 1);
    }
}
