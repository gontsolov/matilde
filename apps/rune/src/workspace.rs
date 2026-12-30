//! Workspace loading, Markdown file operations, and the external SQLite store.
//!
//! This is compatible with MatildeKit's `Workspace.swift` and
//! `WorkspaceStore.swift`: the live database lives outside the workspace folder in
//! Application Support (macOS) or `$XDG_DATA_HOME` (Linux), keyed by the workspace ID
//! in `.matilde/workspace.json`, and shares the core schema (`drafts`, `draft_dates`,
//! `state`, `snapshots`).

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use uuid::Uuid;

pub const WORKSPACE_IDENTITY: &str = "workspace.json";
pub const STORE_RECORD: &str = "store.json";
pub const DATABASE_NAME: &str = "workspace.sqlite";
pub const MIGRATED_NAME: &str = "workspace.sqlite.migrated";
pub const INCOMING_PREFIX: &str = "workspace.sqlite.incoming-";
pub const SIDECAR_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

pub const WELCOME_TITLE: &str = "Your next great piece starts here";
pub const WELCOME_GOAL: &str = "Find something worth saying.";
pub const WELCOME_TEXT: &str = r#"Welcome to Matilde. A little room to think clearly, follow an idea, and write something you're proud of.

## Try another direction
Branch a draft to explore a different opening, a bolder argument, or a completely different ending. Your original stays yours. Both versions stay editable.

## Keep the loose bits
Open Stash from the tray at the top right, or press ⇧⌘J. Add a bullet with an idea you want to try, then tuck it away. Branch this page and open Stash again—your notes come with you. Every draft shares the same stash.

## See both at once
Choose Compare Draft from the View menu to read two versions side by side. Both stay editable.

## Keep your hands on the words
Markdown turns into formatting as you write: headings, **bold**, *italics*, lists, and `---` for a quiet break. Use ⌘B and ⌘I for emphasis.

Paste an image onto the page, or paste a URL over selected words to link them. Use ⌘K to add or edit a link.

## Your words, your files
Changes save automatically. Your writing lives in ordinary Markdown files on your Mac.

---

Try it: branch this page with ⇧⌘B and rewrite the opening. Or press ⌘N for a fresh page.

Start messy. Follow the interesting bit. Make it yours."#;

#[derive(Debug)]
pub enum WorkspaceError {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    Message(String),
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorkspaceError::Io(error) => write!(f, "{error}"),
            WorkspaceError::Sqlite(error) => write!(f, "{error}"),
            WorkspaceError::Message(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for WorkspaceError {}

impl From<io::Error> for WorkspaceError {
    fn from(error: io::Error) -> Self {
        WorkspaceError::Io(error)
    }
}

impl From<rusqlite::Error> for WorkspaceError {
    fn from(error: rusqlite::Error) -> Self {
        WorkspaceError::Sqlite(error)
    }
}

pub type Result<T> = std::result::Result<T, WorkspaceError>;

pub(crate) fn message(text: impl Into<String>) -> WorkspaceError {
    WorkspaceError::Message(text.into())
}

#[derive(Clone, Debug)]
pub struct Draft {
    pub id: String,
    pub path: String,
    pub family: String,
    #[allow(dead_code)]
    pub parent: Option<String>,
    pub goal: String,
    #[allow(dead_code)]
    pub cursor: i64,
    #[allow(dead_code)]
    pub scroll: f64,
    pub created_at: Option<f64>,
    pub edited_at: Option<f64>,
}

impl Draft {
    /// The draft title is the Markdown file's stem.
    pub fn title(&self) -> String {
        Path::new(&self.path)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Untitled")
            .to_string()
    }

    /// The draft's folder relative to the workspace root (`""` for the top level).
    pub fn folder(&self) -> String {
        Path::new(&self.path)
            .parent()
            .and_then(|parent| parent.to_str())
            .map(|parent| parent.replace('\\', "/"))
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The store database already existed.
    Existing,
    /// Copied from `.matilde/workspace.sqlite` in this workspace.
    MigratedLegacy,
    /// Copied from a `workspace.sqlite.migrated` left by another Mac that migrated first.
    ImportedMigratedCopy,
    /// The workspace folder is a copy of another workspace; its data was seeded from that store.
    Forked,
    /// No earlier data: a new, empty database.
    Fresh,
    /// Migration failed; the old in-workspace database stays live for this session.
    LegacyFallback,
}

#[derive(Clone, Debug)]
pub struct WorkspaceStore {
    #[allow(dead_code)]
    pub workspace_id: String,
    #[allow(dead_code)]
    pub directory: PathBuf,
    pub database_path: PathBuf,
    #[allow(dead_code)]
    pub origin: Origin,
}

/// The default workspace folder (`~/Documents/Matilde`, or `MATILDE_WORKSPACE`).
pub fn default_workspace_root() -> PathBuf {
    let override_path = std::env::var_os("MATILDE_WORKSPACE");
    workspace_root_for(override_path.as_deref(), crate::platform::home_dir().as_deref())
}

pub fn workspace_root_for(override_path: Option<&OsStr>, home: Option<&Path>) -> PathBuf {
    if let Some(path) = override_path.filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    home.unwrap_or_else(|| Path::new("."))
        .join("Documents")
        .join("Matilde")
}

/// The base directory holding per-workspace store folders.
pub fn default_store_base() -> PathBuf {
    let override_dir = std::env::var_os("MATILDE_STORE_DIRECTORY");
    if override_dir.as_ref().is_none_or(|directory| directory.is_empty())
        && let Some(data) = crate::platform::windows_data_dir()
    {
        return data.join("workspaces");
    }
    let xdg = std::env::var_os("XDG_DATA_HOME");
    store_base_for(
        override_dir.as_deref(),
        crate::platform::home_dir().as_deref(),
        xdg.as_deref(),
        cfg!(target_os = "macos"),
    )
}

pub fn store_base_for(
    override_dir: Option<&OsStr>,
    home: Option<&Path>,
    xdg_data_home: Option<&OsStr>,
    macos: bool,
) -> PathBuf {
    if let Some(directory) = override_dir.filter(|directory| !directory.is_empty()) {
        return PathBuf::from(directory);
    }
    let home = home.unwrap_or_else(|| Path::new("."));
    if macos {
        return home
            .join("Library")
            .join("Application Support")
            .join("Matilde")
            .join("workspaces");
    }
    if let Some(xdg) = xdg_data_home.filter(|xdg| !xdg.is_empty()) {
        return PathBuf::from(xdg).join("matilde").join("workspaces");
    }
    home.join(".local")
        .join("share")
        .join("matilde")
        .join("workspaces")
}

pub fn new_id() -> String {
    Uuid::new_v4().hyphenated().to_string().to_uppercase()
}

pub fn unix_seconds(time: SystemTime) -> f64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs_f64(),
        Err(error) => -error.duration().as_secs_f64(),
    }
}

pub fn now_seconds() -> f64 {
    if let Some(seconds) = crate::film::fixed_now() {
        return seconds as f64;
    }
    unix_seconds(SystemTime::now())
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| message(error.to_string()))?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| message("The file has no parent folder."))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let temporary = parent.join(format!(".{name}.tmp-{}", Uuid::new_v4()));
    fs::write(&temporary, bytes)?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

impl WorkspaceStore {
    pub fn prepare(root: &Path, metadata: &Path, base: &Path) -> Result<Self> {
        let mut id = identity(metadata)?;
        let mut fork_source: Option<PathBuf> = None;

        if let Some(previous) = store_record(&base.join(&id)) {
            let recorded_root = previous.get("root").and_then(|value| value.as_str());
            if let Some(recorded_root) = recorded_root {
                let root_str = root.to_string_lossy();
                if recorded_root != root_str {
                    let recorded_metadata = Path::new(recorded_root).join(".matilde");
                    if read_identity(&recorded_metadata).as_deref() == Some(id.as_str()) {
                        // Another folder on this machine still carries this ID: this
                        // folder is a copy. Give it its own ID and store.
                        fork_source = Some(base.join(&id).join(DATABASE_NAME));
                        id = new_id();
                        write_json(
                            &metadata.join(WORKSPACE_IDENTITY),
                            &serde_json::json!({ "id": id }),
                        )?;
                    }
                }
            }
        }

        let directory = base.join(&id);
        fs::create_dir_all(&directory)?;
        remove_incoming(&directory);
        let database = directory.join(DATABASE_NAME);
        let legacy = metadata.join(DATABASE_NAME);
        let workspace_id = id.clone();

        let store = |origin: Origin, path: PathBuf| -> Result<WorkspaceStore> {
            if origin != Origin::LegacyFallback {
                write_json(
                    &directory.join(STORE_RECORD),
                    &serde_json::json!({ "id": workspace_id, "root": root.to_string_lossy() }),
                )?;
            }
            Ok(WorkspaceStore {
                workspace_id: workspace_id.clone(),
                directory: directory.clone(),
                database_path: path,
                origin,
            })
        };

        if database.exists() {
            // Finish an interrupted migration, or set aside a database an older
            // Matilde created inside the workspace after migration. Renamed, never deleted.
            if legacy.exists() {
                retire_logged(&legacy);
            }
            return store(Origin::Existing, database);
        }

        if legacy.exists() {
            match copy_verified(&legacy, &database, false) {
                Ok(()) => {
                    retire_logged(&legacy);
                    return store(Origin::MigratedLegacy, database);
                }
                Err(error) => {
                    eprintln!(
                        "Matilde: could not move the workspace database to the store; using it in place for now: {error}"
                    );
                    return store(Origin::LegacyFallback, legacy);
                }
            }
        }

        if let Some(fork_source) = fork_source.filter(|source| source.exists()) {
            match copy_verified(&fork_source, &database, false) {
                Ok(()) => return store(Origin::Forked, database),
                Err(error) => {
                    eprintln!(
                        "Matilde: could not copy the database of the original workspace: {error}"
                    );
                }
            }
        }

        // Another Mac sharing this folder migrated first: start from its last copy,
        // which stays in place.
        if let Some(migrated) = newest_migrated_copy(metadata) {
            match copy_verified(&migrated, &database, true) {
                Ok(()) => return store(Origin::ImportedMigratedCopy, database),
                Err(error) => {
                    eprintln!(
                        "Matilde: could not import {}: {error}",
                        migrated
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("migrated copy")
                    );
                }
            }
        }

        store(Origin::Fresh, database)
    }
}

fn store_record(directory: &Path) -> Option<serde_json::Map<String, serde_json::Value>> {
    let value = read_json(&directory.join(STORE_RECORD))?;
    value.as_object().cloned()
}

/// Read the workspace ID, creating it on first use.
pub fn identity(metadata: &Path) -> Result<String> {
    if let Some(id) = read_identity(metadata) {
        return Ok(id);
    }
    let id = new_id();
    write_json(
        &metadata.join(WORKSPACE_IDENTITY),
        &serde_json::json!({ "id": id }),
    )?;
    Ok(id)
}

/// Only a well-formed UUID is accepted, since the ID names a store folder.
pub fn read_identity(metadata: &Path) -> Option<String> {
    let value = read_json(&metadata.join(WORKSPACE_IDENTITY))?;
    let raw = value.get("id")?.as_str()?;
    let uuid = Uuid::parse_str(raw).ok()?;
    Some(uuid.hyphenated().to_string().to_uppercase())
}

fn retire_logged(legacy: &Path) {
    if let Err(error) = retire(legacy) {
        eprintln!("Matilde: could not rename the old workspace database: {error}");
    }
}

fn retire(legacy: &Path) -> Result<()> {
    let folder = legacy
        .parent()
        .ok_or_else(|| message("The legacy database has no folder."))?;
    let mut target = folder.join(MIGRATED_NAME);
    if target.exists() {
        let stamp = chrono::Local::now().format("%Y-%m-%dT%H-%M-%S");
        let suffix = &Uuid::new_v4().hyphenated().to_string()[..8];
        target = folder.join(format!("{MIGRATED_NAME}-{stamp}-{suffix}"));
    }
    fs::rename(legacy, &target)?;
    for suffix in SIDECAR_SUFFIXES {
        let sidecar = sidecar_path(legacy, suffix);
        if sidecar.exists() {
            let _ = fs::rename(&sidecar, sidecar_path(&target, suffix));
        }
    }
    Ok(())
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn newest_migrated_copy(metadata: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(metadata).ok()?;
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(MIGRATED_NAME) {
            continue;
        }
        if SIDECAR_SUFFIXES.iter().any(|suffix| name.ends_with(suffix)) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(UNIX_EPOCH);
        candidates.push((modified, entry.path()));
    }
    candidates
        .into_iter()
        .max_by(|left, right| left.0.cmp(&right.0))
        .map(|(_, path)| path)
}

fn remove_incoming(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(INCOMING_PREFIX) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Copy `source` into a temporary file beside `destination`, verify it, then rename
/// it into place. `destination` only ever appears complete.
pub fn copy_verified(source: &Path, destination: &Path, read_only: bool) -> Result<()> {
    let folder = destination
        .parent()
        .ok_or_else(|| message("The destination database has no folder."))?;
    let incoming = folder.join(format!("{INCOMING_PREFIX}{}", Uuid::new_v4()));
    let clean_up = || {
        let _ = fs::remove_file(&incoming);
        for suffix in SIDECAR_SUFFIXES {
            let _ = fs::remove_file(sidecar_path(&incoming, suffix));
        }
    };

    let result = (|| -> Result<()> {
        let mut expected: Vec<(String, i64)> = Vec::new();
        {
            let flags = if read_only {
                OpenFlags::SQLITE_OPEN_READ_ONLY
            } else {
                OpenFlags::SQLITE_OPEN_READ_WRITE
            };
            let from = Connection::open_with_flags(source, flags)?;
            from.busy_timeout(Duration::from_secs(3))?;
            from.backup(
                rusqlite::MAIN_DB,
                &incoming,
                None::<fn(rusqlite::backup::Progress)>,
            )?;
            for table in tables(&from)? {
                expected.push((table.clone(), table_count(&from, &table)?));
            }
        }
        {
            let to = Connection::open_with_flags(&incoming, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            to.busy_timeout(Duration::from_secs(3))?;
            let mode: String =
                to.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
            if !mode.eq_ignore_ascii_case("delete") {
                return Err(message("The copied database could not leave WAL mode."));
            }
        }

        // Reopen the closed copy: it must open in rollback-journal mode, pass the
        // integrity check and hold exactly the rows of the source.
        {
            let check = Connection::open_with_flags(&incoming, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let mode: String = check.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
            if !mode.eq_ignore_ascii_case("delete") {
                return Err(message("The copied database is still in WAL mode."));
            }
            let integrity: String =
                check.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            if integrity != "ok" {
                return Err(message("The copied database failed its integrity check."));
            }
            let mut actual: Vec<(String, i64)> = Vec::new();
            for table in tables(&check)? {
                actual.push((table.clone(), table_count(&check, &table)?));
            }
            if actual != expected {
                return Err(message("The copied database is incomplete."));
            }
        }

        for suffix in ["-wal", "-shm"] {
            let _ = fs::remove_file(sidecar_path(&incoming, suffix));
        }
        if sidecar_path(&incoming, "-journal").exists() {
            return Err(message("The copied database was not closed cleanly."));
        }
        fs::rename(&incoming, destination)?;
        Ok(())
    })();

    if result.is_err() {
        clean_up();
    }
    result
}

fn tables(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut statement = connection.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    )?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut names = Vec::new();
    for row in rows {
        names.push(row?);
    }
    Ok(names)
}

fn table_count(connection: &Connection, table: &str) -> rusqlite::Result<i64> {
    let quoted = format!("\"{}\"", table.replace('"', "\"\""));
    connection.query_row(&format!("SELECT count(*) FROM {quoted}"), [], |row| {
        row.get(0)
    })
}

pub struct Workspace {
    pub(crate) root: PathBuf,
    pub(crate) db: Connection,
    #[allow(dead_code)]
    store: WorkspaceStore,
}

pub struct ScanResult {
    pub drafts: Vec<Draft>,
    pub folders: Vec<String>,
}

impl Workspace {
    /// Open (creating when needed) a workspace at `root` with its store under `store_base`.
    pub fn open(root: &Path, store_base: &Path) -> Result<Self> {
        fs::create_dir_all(root)?;
        let root = crate::platform::canonicalize(root)?;
        let info = fs::metadata(&root)?;
        if !info.is_dir() {
            return Err(message("The workspace path is not a folder."));
        }

        let metadata = root.join(".matilde");
        if let Ok(existing) = fs::symlink_metadata(&metadata) {
            if existing.file_type().is_symlink() {
                return Err(message("The .matilde folder cannot be a symbolic link."));
            }
            if !existing.is_dir() {
                return Err(message("The .matilde path is not a folder."));
            }
        }
        fs::create_dir_all(metadata.join("snapshots"))?;

        let store = WorkspaceStore::prepare(&root, &metadata, store_base)?;
        let db = Connection::open(&store.database_path)?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = DELETE;
             CREATE TABLE IF NOT EXISTS drafts (id TEXT PRIMARY KEY, path TEXT UNIQUE NOT NULL, family TEXT NOT NULL, parent TEXT, goal TEXT NOT NULL DEFAULT '', cursor INTEGER NOT NULL DEFAULT 0, scroll REAL NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS snapshots (id TEXT PRIMARY KEY, source TEXT NOT NULL, child TEXT NOT NULL, path TEXT NOT NULL, created TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             PRAGMA user_version = 1;
             CREATE TABLE IF NOT EXISTS draft_dates (id TEXT PRIMARY KEY, created REAL NOT NULL, edited REAL NOT NULL);",
        )?;
        Ok(Self { root, db, store })
    }

    #[allow(dead_code)]
    pub fn open_default() -> Result<Self> {
        Self::open(&default_workspace_root(), &default_store_base())
    }

    #[allow(dead_code)]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[allow(dead_code)]
    pub fn store(&self) -> &WorkspaceStore {
        &self.store
    }

    #[allow(dead_code)]
    pub fn workspace_id(&self) -> &str {
        &self.store.workspace_id
    }

    #[allow(dead_code)]
    pub fn origin(&self) -> Origin {
        self.store.origin
    }

    /// Resolve a workspace-relative path, rejecting traversal, `.matilde`, and symlinks.
    pub fn url(&self, relative: &str) -> Result<PathBuf> {
        if relative.is_empty() || relative.starts_with('/') || relative.contains('\\') {
            return Err(message(
                "Files must stay inside the workspace and outside .matilde.",
            ));
        }
        let mut current = self.root.clone();
        for component in relative.split('/') {
            if component.is_empty()
                || component == "."
                || component == ".."
                || component == ".matilde"
            {
                return Err(message(
                    "Files must stay inside the workspace and outside .matilde.",
                ));
            }
            current.push(crate::platform::disk_name(component).as_ref());
            match fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(message(
                        "Symbolic links inside the workspace are not supported.",
                    ));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }

        // Resolve the deepest existing ancestor so a missing target file still gets a
        // boundary check on its parent folder.
        let mut probe: &Path = &current;
        loop {
            if probe.exists() {
                let canonical = crate::platform::canonicalize(probe)?;
                if !canonical.starts_with(&self.root) {
                    return Err(message(
                        "Files must stay inside the workspace and outside .matilde.",
                    ));
                }
                break;
            }
            match probe.parent() {
                Some(parent) => probe = parent,
                None => break,
            }
        }
        Ok(current)
    }

    /// Recursively scan Markdown files, registering newly seen files as drafts.
    pub fn scan(&self) -> Result<ScanResult> {
        let mut paths: Vec<String> = Vec::new();
        let mut folders: Vec<String> = vec![String::new()];
        self.walk(&self.root, &mut paths, &mut folders)?;

        let known: std::collections::HashSet<String> = self
            .all_raw_drafts()?
            .into_iter()
            .map(|draft| draft.path)
            .collect();
        for path in &paths {
            if !known.contains(path) {
                let id = new_id();
                self.db.execute(
                    "INSERT INTO drafts (id, path, family) VALUES (?1, ?2, ?3)",
                    params![id, path, id],
                )?;
            }
        }

        let visible: std::collections::HashSet<&str> = paths.iter().map(String::as_str).collect();
        let mut drafts = self.all_drafts()?;
        drafts.retain(|draft| visible.contains(draft.path.as_str()));
        drafts.sort_by(|left, right| natural_cmp(&left.path, &right.path));
        folders.sort();
        Ok(ScanResult { drafts, folders })
    }

    /// What is in the folder right now: note paths and folders. Only looks; `scan` also gives
    /// new files their place in the database.
    pub fn listing(&self) -> Result<(Vec<String>, Vec<String>)> {
        let mut paths = Vec::new();
        let mut folders = vec![String::new()];
        self.walk(&self.root, &mut paths, &mut folders)?;
        paths.sort();
        folders.sort();
        Ok((paths, folders))
    }

    fn walk(
        &self,
        directory: &Path,
        paths: &mut Vec<String>,
        folders: &mut Vec<String>,
    ) -> Result<()> {
        let mut entries: Vec<fs::DirEntry> =
            fs::read_dir(directory)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let canonical = crate::platform::canonicalize(&path)?;
            if !canonical.starts_with(&self.root) {
                continue;
            }
            let Ok(relative) = path.strip_prefix(&self.root) else {
                continue;
            };
            let relative = relative
                .components()
                .map(|component| crate::platform::note_name(&component.as_os_str().to_string_lossy()))
                .collect::<Vec<_>>()
                .join("/");
            if meta.is_dir() {
                folders.push(relative);
                self.walk(&path, paths, folders)?;
            } else if meta.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .map(|extension| extension.eq_ignore_ascii_case("md"))
                    .unwrap_or(false)
            {
                paths.push(relative);
            }
        }
        Ok(())
    }

    pub(crate) fn all_raw_drafts(&self) -> Result<Vec<Draft>> {
        let mut statement = self
            .db
            .prepare("SELECT id, path, family, parent, goal, cursor, scroll FROM drafts")?;
        let rows = statement.query_map([], |row| {
            Ok(Draft {
                id: row.get(0)?,
                path: row.get(1)?,
                family: row.get(2)?,
                parent: row.get(3)?,
                goal: row.get(4)?,
                cursor: row.get(5)?,
                scroll: row.get(6)?,
                created_at: None,
                edited_at: None,
            })
        })?;
        let mut drafts = Vec::new();
        for row in rows {
            drafts.push(row?);
        }
        Ok(drafts)
    }

    #[allow(dead_code)]
    pub fn all_drafts(&self) -> Result<Vec<Draft>> {
        self.all_raw_drafts()?
            .into_iter()
            .map(|draft| self.dated(draft))
            .collect()
    }

    pub fn draft(&self, id: &str) -> Result<Option<Draft>> {
        let raw = self
            .all_raw_drafts()?
            .into_iter()
            .find(|draft| draft.id == id);
        raw.map(|draft| self.dated(draft)).transpose()
    }

    pub fn draft_with_path(&self, path: &str) -> Result<Option<Draft>> {
        let raw = self
            .all_raw_drafts()?
            .into_iter()
            .find(|draft| draft.path == path);
        raw.map(|draft| self.dated(draft)).transpose()
    }

    pub(crate) fn dated(&self, mut draft: Draft) -> Result<Draft> {
        // A stale metadata row for a path that is no longer valid (for example a file
        // replaced by a symlink) must not break loading the rest of the workspace.
        let meta = self
            .url(&draft.path)
            .ok()
            .and_then(|file| fs::metadata(file).ok());
        let modified = meta.as_ref().and_then(|meta| meta.modified().ok());
        let created = meta
            .as_ref()
            .and_then(|meta| meta.created().ok())
            .or(modified);
        if let (Some(created), Some(modified)) = (created, modified) {
            self.db.execute(
                "INSERT OR IGNORE INTO draft_dates VALUES (?1, ?2, ?3)",
                params![draft.id, unix_seconds(created), unix_seconds(modified)],
            )?;
        }
        if let Some((created, edited)) = self
            .db
            .query_row(
                "SELECT created, edited FROM draft_dates WHERE id = ?1",
                params![draft.id],
                |row| Ok((row.get::<_, f64>(0)?, row.get::<_, f64>(1)?)),
            )
            .optional()?
        {
            draft.created_at = Some(created);
            draft.edited_at = Some(edited);
        }
        if let Some(modified) = modified {
            let modified = unix_seconds(modified);
            if draft
                .edited_at
                .map(|edited| modified > edited)
                .unwrap_or(true)
            {
                draft.edited_at = Some(modified);
            }
        }
        Ok(draft)
    }

    pub fn read(&self, draft: &Draft) -> Result<String> {
        let path = self.url(&draft.path)?;
        Ok(fs::read_to_string(path)?)
    }

    /// Write the draft's Markdown file atomically. Unchanged text is left alone so it
    /// does not reset the file's age.
    pub fn save(&self, draft: &Draft, text: &str) -> Result<bool> {
        self.dated(draft.clone())?;
        let path = self.url(&draft.path)?;
        if let Ok(existing) = fs::read_to_string(&path) {
            if existing == text {
                return Ok(false);
            }
        }
        write_atomic(&path, text.as_bytes())?;
        Ok(true)
    }

    pub fn valid_name(name: &str) -> Result<String> {
        let trimmed = name.trim();
        let invalid_character = trimmed.chars().any(|character| {
            character.is_control() || matches!(character, '\u{0085}' | '\u{2028}' | '\u{2029}')
        });
        if trimmed.is_empty()
            || trimmed.starts_with('.')
            || trimmed.contains('/')
            || trimmed.contains(':')
            || trimmed.contains('\\')
            || invalid_character
        {
            return Err(message(
                "Use a name without slashes, colons, or a leading dot.",
            ));
        }
        Ok(trimmed.to_string())
    }

    pub fn file_path(&self, name: &str, folder: &str) -> Result<String> {
        let name = Self::valid_name(name)?;
        let filename = if name.to_lowercase().ends_with(".md") {
            name
        } else {
            format!("{name}.md")
        };
        if folder.is_empty() {
            Ok(filename)
        } else {
            Ok(format!("{folder}/{filename}"))
        }
    }

    pub fn create(&self, name: &str, folder: &str, goal: &str, text: &str) -> Result<Draft> {
        let path = self.file_path(name, folder)?;
        let file = self.url(&path)?;
        if fs::symlink_metadata(&file).is_ok() {
            return Err(message("A file with that name already exists."));
        }
        if let Some(parent) = file.parent() {
            if !parent.exists() {
                return Err(message("The destination folder no longer exists."));
            }
        }
        write_atomic(&file, text.as_bytes())?;
        let id = new_id();
        let inserted = (|| -> Result<()> {
            self.db.execute("BEGIN IMMEDIATE", [])?;
            let result = self.db.execute(
                "INSERT INTO drafts (id, path, family, goal) VALUES (?1, ?2, ?3, ?4)",
                params![id, path, id, goal],
            );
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
        if let Err(error) = inserted {
            let _ = fs::remove_file(&file);
            return Err(error);
        }
        let draft = Draft {
            id: id.clone(),
            path,
            family: id,
            parent: None,
            goal: goal.to_string(),
            cursor: 0,
            scroll: 0.0,
            created_at: None,
            edited_at: None,
        };
        self.dated(draft)
    }

    /// Create a unique `Untitled.md` (numbering collisions as `Untitled 2.md`, …).
    pub fn create_untitled(&self, folder: &str) -> Result<Draft> {
        let mut name = "Untitled".to_string();
        let mut number = 2;
        loop {
            let path = self.file_path(&name, folder)?;
            let file = self.url(&path)?;
            if fs::symlink_metadata(&file).is_err() && self.draft_with_path(&path)?.is_none() {
                break;
            }
            name = format!("Untitled {number}");
            number += 1;
        }
        let draft = self.create(&name, folder, "", "")?;
        self.set_state(&format!("untitled:{}", draft.id), "true")?;
        Ok(draft)
    }

    /// Rename the Markdown file safely, updating metadata in one transaction.
    pub fn rename(&self, draft: &Draft, name: &str) -> Result<Draft> {
        let path = self.file_path(name, &draft.folder())?;
        if path == draft.path {
            return Ok(draft.clone());
        }
        let mut current = self.dated(draft.clone())?;
        let old = self.url(&draft.path)?;
        let new = self.url(&path)?;
        if fs::symlink_metadata(&new).is_ok() {
            return Err(message("A file with that name already exists."));
        }
        fs::rename(&old, &new)?;
        let updated = (|| -> Result<()> {
            self.db.execute("BEGIN IMMEDIATE", [])?;
            let result = self
                .db
                .execute(
                    "UPDATE drafts SET path = ?1 WHERE id = ?2",
                    params![path, draft.id],
                )
                .and_then(|_| {
                    self.db.execute(
                        "UPDATE draft_dates SET edited = ?1 WHERE id = ?2",
                        params![now_seconds(), draft.id],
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
        if let Err(error) = updated {
            let _ = fs::rename(&new, &old);
            return Err(error);
        }
        current.path = path;
        current.edited_at = Some(now_seconds());
        Ok(current)
    }

    pub fn goal(&self, draft: &Draft, text: &str) -> Result<Draft> {
        let mut current = self.dated(draft.clone())?;
        let existing: Option<String> = self
            .db
            .query_row(
                "SELECT goal FROM drafts WHERE id = ?1",
                params![draft.id],
                |row| row.get(0),
            )
            .optional()?;
        if existing.as_deref() == Some(text) {
            current.goal = text.to_string();
            return Ok(current);
        }
        self.db.execute("BEGIN IMMEDIATE", [])?;
        let result = self
            .db
            .execute(
                "UPDATE drafts SET goal = ?1 WHERE id = ?2",
                params![text, draft.id],
            )
            .and_then(|_| {
                self.db.execute(
                    "UPDATE draft_dates SET edited = ?1 WHERE id = ?2",
                    params![now_seconds(), draft.id],
                )
            });
        match result {
            Ok(_) => {
                self.db.execute("COMMIT", [])?;
            }
            Err(error) => {
                let _ = self.db.execute("ROLLBACK", []);
                return Err(error.into());
            }
        }
        current.goal = text.to_string();
        current.edited_at = Some(now_seconds());
        Ok(current)
    }

    pub fn position(&self, draft_id: &str, cursor: i64, scroll: f64) -> Result<()> {
        self.db.execute(
            "UPDATE drafts SET cursor = ?1, scroll = ?2 WHERE id = ?3",
            params![cursor, scroll, draft_id],
        )?;
        Ok(())
    }

    pub fn state(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT value FROM state WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Saved values whose key starts with `prefix`, by the rest of the key.
    pub fn states_starting_with(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let mut statement = self
            .db
            .prepare("SELECT substr(key, length(?1) + 1), value FROM state WHERE substr(key, 1, length(?1)) = ?1")?;
        let rows = statement.query_map(params![prefix], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_state(&self, key: &str, value: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO state (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Seed the welcome document once for an empty workspace. Existing files win.
    pub fn welcome_document(&self) -> Result<Option<Draft>> {
        let scan = self.scan()?;
        if !scan.drafts.is_empty() {
            if self.state("welcomeSeeded")?.is_none() {
                self.set_state("welcomeSeeded", "true")?;
            }
            return Ok(None);
        }
        if self.state("welcomeSeeded")?.is_some() {
            return Ok(None);
        }
        let mut name = WELCOME_TITLE.to_string();
        let mut number = 2;
        loop {
            let path = self.file_path(&name, "")?;
            if fs::symlink_metadata(self.url(&path)?).is_err() {
                break;
            }
            name = format!("{WELCOME_TITLE} {number}");
            number += 1;
        }
        let draft = self.create(&name, "", WELCOME_GOAL, &crate::platform::welcome_text(WELCOME_TEXT))?;
        self.set_state("welcomeDraft", &draft.id)?;
        self.set_state("welcomeSeeded", "true")?;
        Ok(Some(draft))
    }
}

/// Finder-like natural comparison (case-insensitive, numeric runs count up).
pub fn natural_cmp(left: &str, right: &str) -> Ordering {
    let a: Vec<char> = left.chars().collect();
    let b: Vec<char> = right.chars().collect();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let start_i = i;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            let start_j = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let num_a: String = a[start_i..i].iter().collect();
            let num_b: String = b[start_j..j].iter().collect();
            let trimmed_a = num_a.trim_start_matches('0');
            let trimmed_b = num_b.trim_start_matches('0');
            let ordered = trimmed_a
                .len()
                .cmp(&trimmed_b.len())
                .then_with(|| trimmed_a.cmp(trimmed_b));
            if ordered != Ordering::Equal {
                return ordered;
            }
            continue;
        }
        let lower_a = a[i].to_lowercase().next().unwrap_or(a[i]);
        let lower_b = b[j].to_lowercase().next().unwrap_or(b[j]);
        let ordered = lower_a.cmp(&lower_b);
        if ordered != Ordering::Equal {
            return ordered;
        }
        i += 1;
        j += 1;
    }
    a.len().cmp(&b.len()).then_with(|| left.cmp(right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;
    use tempfile::tempdir;

    fn open_temp() -> (tempfile::TempDir, tempfile::TempDir, Workspace) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        (root, store, workspace)
    }

    fn column_names(connection: &Connection, table: &str) -> Vec<String> {
        let mut statement = connection
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        let rows = statement
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap();
        rows.map(|row| row.unwrap()).collect()
    }

    fn copy_dir(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    #[test]
    fn resolves_default_workspace_and_store_locations() {
        let home = Path::new("/Users/filip");
        assert_eq!(
            workspace_root_for(None, Some(home)),
            home.join("Documents/Matilde")
        );
        assert_eq!(
            workspace_root_for(Some(OsStr::new("/tmp/ws")), Some(home)),
            PathBuf::from("/tmp/ws")
        );
        assert_eq!(
            store_base_for(None, Some(home), None, true),
            home.join("Library/Application Support/Matilde/workspaces")
        );
        assert_eq!(
            store_base_for(None, Some(home), None, false),
            home.join(".local/share/matilde/workspaces")
        );
        assert_eq!(
            store_base_for(None, Some(home), Some(OsStr::new("/xdg")), false),
            PathBuf::from("/xdg/matilde/workspaces")
        );
        assert_eq!(
            store_base_for(
                Some(OsStr::new("/override")),
                Some(home),
                Some(OsStr::new("/xdg")),
                true
            ),
            PathBuf::from("/override")
        );
    }

    #[test]
    fn workspace_creation_places_sqlite_outside_workspace_and_reuses_id() {
        let (root_dir, store_dir, workspace) = open_temp();
        let id = workspace.workspace_id().to_string();
        assert!(Uuid::parse_str(&id).is_ok());
        assert_eq!(
            read_identity(&root_dir.path().join(".matilde")).unwrap(),
            id
        );
        let expected_database = store_dir.path().join(&id).join("workspace.sqlite");
        assert_eq!(workspace.store().database_path, expected_database);
        assert!(expected_database.exists());
        assert!(!root_dir.path().join(".matilde/workspace.sqlite").exists());
        assert!(root_dir.path().join(".matilde/snapshots").is_dir());
        assert_eq!(workspace.origin(), Origin::Fresh);

        let record: serde_json::Value = serde_json::from_slice(
            &fs::read(store_dir.path().join(&id).join("store.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(record["id"], id);
        assert_eq!(
            record["root"].as_str().unwrap(),
            workspace.root().to_str().unwrap()
        );

        let connection = Connection::open(&expected_database).unwrap();
        assert_eq!(
            column_names(&connection, "drafts"),
            vec!["id", "path", "family", "parent", "goal", "cursor", "scroll"]
        );
        assert_eq!(
            column_names(&connection, "snapshots"),
            vec!["id", "source", "child", "path", "created"]
        );
        assert_eq!(column_names(&connection, "state"), vec!["key", "value"]);
        assert_eq!(
            column_names(&connection, "draft_dates"),
            vec!["id", "created", "edited"]
        );
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 1);

        let reopened = Workspace::open(root_dir.path(), store_dir.path()).unwrap();
        assert_eq!(reopened.workspace_id(), id);
        assert_eq!(reopened.origin(), Origin::Existing);
    }

    #[test]
    fn seeds_welcome_document_once_and_never_overwrites_existing_files() {
        let (root_dir, _store_dir, workspace) = open_temp();
        let welcome = workspace
            .welcome_document()
            .unwrap()
            .expect("welcome seeded");
        assert_eq!(welcome.title(), WELCOME_TITLE);
        assert_eq!(welcome.goal, WELCOME_GOAL);
        let welcome_path = root_dir.path().join(format!("{WELCOME_TITLE}.md"));
        assert_eq!(fs::read_to_string(&welcome_path).unwrap(), crate::platform::welcome_text(WELCOME_TEXT));
        assert_eq!(
            workspace.state("welcomeSeeded").unwrap().as_deref(),
            Some("true")
        );
        assert_eq!(
            workspace.state("welcomeDraft").unwrap().as_deref(),
            Some(welcome.id.as_str())
        );

        // Second call does nothing, even after the file is deleted.
        assert!(workspace.welcome_document().unwrap().is_none());
        fs::remove_file(&welcome_path).unwrap();
        assert!(workspace.welcome_document().unwrap().is_none());
        assert!(!welcome_path.exists());

        // A workspace that already has writing gets no welcome document and keeps its file.
        let existing_root = tempdir().unwrap();
        let existing_store = tempdir().unwrap();
        fs::write(existing_root.path().join("Existing.md"), "Keep me intact").unwrap();
        let existing = Workspace::open(existing_root.path(), existing_store.path()).unwrap();
        assert!(existing.welcome_document().unwrap().is_none());
        assert_eq!(
            fs::read_to_string(existing_root.path().join("Existing.md")).unwrap(),
            "Keep me intact"
        );
        assert_eq!(
            existing.state("welcomeSeeded").unwrap().as_deref(),
            Some("true")
        );
        assert_eq!(existing.scan().unwrap().drafts.len(), 1);
        assert!(
            !existing_root
                .path()
                .join(format!("{WELCOME_TITLE}.md"))
                .exists()
        );
    }

    #[test]
    fn scan_loads_markdown_recursively_and_skips_hidden_folders_and_symlinks() {
        let (root_dir, _store_dir, workspace) = open_temp();
        fs::create_dir_all(root_dir.path().join("Essays/Deep")).unwrap();
        fs::create_dir_all(root_dir.path().join(".hidden")).unwrap();
        fs::create_dir_all(root_dir.path().join(".assets")).unwrap();
        fs::create_dir_all(root_dir.path().join(".git")).unwrap();
        fs::write(root_dir.path().join("Root.md"), "root").unwrap();
        fs::write(root_dir.path().join("Essays/One.md"), "one").unwrap();
        fs::write(root_dir.path().join("Essays/Deep/Two.MD"), "two").unwrap();
        fs::write(root_dir.path().join("Essays/ignore.txt"), "text").unwrap();
        fs::write(root_dir.path().join(".hidden/Secret.md"), "secret").unwrap();
        fs::write(root_dir.path().join(".assets/Image.md"), "asset").unwrap();
        fs::write(root_dir.path().join(".git/History.md"), "git").unwrap();

        #[cfg(unix)]
        let outside = {
            let outside = tempdir().unwrap();
            fs::write(outside.path().join("Outside.md"), "outside").unwrap();
            std::os::unix::fs::symlink(
                outside.path().join("Outside.md"),
                root_dir.path().join("Link.md"),
            )
            .unwrap();
            std::os::unix::fs::symlink(outside.path(), root_dir.path().join("LinkDir")).unwrap();
            outside
        };

        let scan = workspace.scan().unwrap();
        let paths: Vec<&str> = scan
            .drafts
            .iter()
            .map(|draft| draft.path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec!["Essays/Deep/Two.MD", "Essays/One.md", "Root.md"]
        );
        assert_eq!(scan.folders, vec!["", "Essays", "Essays/Deep"]);

        let first_ids: Vec<String> = scan.drafts.iter().map(|draft| draft.id.clone()).collect();
        let second = workspace.scan().unwrap();
        assert_eq!(second.drafts.len(), 3);
        assert_eq!(
            second
                .drafts
                .iter()
                .map(|draft| draft.id.clone())
                .collect::<Vec<_>>(),
            first_ids
        );
        assert_eq!(workspace.all_drafts().unwrap().len(), 3);

        assert!(workspace.url("../escape.md").is_err());
        assert!(workspace.url(".matilde/workspace.json").is_err());
        assert!(workspace.url("/etc/passwd").is_err());
        assert_eq!(
            workspace.url("Essays/One.md").unwrap(),
            workspace.root().join("Essays/One.md")
        );
        #[cfg(unix)]
        {
            assert!(workspace.url("Link.md").is_err());
            assert!(workspace.url("LinkDir/Outside.md").is_err());
            drop(outside);
        }
    }

    #[test]
    fn create_save_goal_and_state_match_matildekit_metadata() {
        let (root_dir, store_dir, workspace) = open_temp();
        let draft = workspace
            .create("First", "", "Old goal", "hello world")
            .unwrap();
        assert_eq!(draft.path, "First.md");
        assert_eq!(draft.goal, "Old goal");
        assert_eq!(
            fs::read_to_string(root_dir.path().join("First.md")).unwrap(),
            "hello world"
        );

        // Saving unchanged text leaves the file untouched; changed text is written silently.
        assert!(!workspace.save(&draft, "hello world").unwrap());
        assert!(workspace.save(&draft, "updated text").unwrap());
        assert_eq!(workspace.read(&draft).unwrap(), "updated text");

        // Creating over an existing file never overwrites it.
        assert!(workspace.create("First", "", "", "overwrite").is_err());
        assert_eq!(
            fs::read_to_string(root_dir.path().join("First.md")).unwrap(),
            "updated text"
        );
        assert!(workspace.create("../Escape", "", "", "").is_err());
        assert!(workspace.create(".hidden", "", "", "").is_err());
        assert!(workspace.create("Bad/Name", "", "", "").is_err());

        // Goals persist, and unchanged goals are a no-op.
        let updated = workspace.goal(&draft, "New goal").unwrap();
        assert_eq!(updated.goal, "New goal");
        assert_eq!(workspace.goal(&draft, "New goal").unwrap().goal, "New goal");
        workspace.set_state("lastKey", "value").unwrap();
        assert_eq!(
            workspace.state("lastKey").unwrap().as_deref(),
            Some("value")
        );

        workspace.position(&draft.id, 12, 34.5).unwrap();
        drop(workspace);

        let reopened = Workspace::open(root_dir.path(), store_dir.path()).unwrap();
        let stored = reopened.draft(&draft.id).unwrap().unwrap();
        assert_eq!(stored.goal, "New goal");
        assert_eq!(stored.cursor, 12);
        assert_eq!(stored.scroll, 34.5);
        assert!(stored.edited_at.unwrap() > 0.0);
        assert_eq!(reopened.state("lastKey").unwrap().as_deref(), Some("value"));
    }

    #[test]
    fn rename_moves_file_updates_database_and_handles_collisions() {
        let (root_dir, _store_dir, workspace) = open_temp();
        let first = workspace.create("First", "", "goal", "first body").unwrap();
        let second = workspace.create("Second", "", "", "second body").unwrap();

        let renamed = workspace.rename(&first, "Renamed").unwrap();
        assert_eq!(renamed.path, "Renamed.md");
        assert!(!root_dir.path().join("First.md").exists());
        assert_eq!(
            fs::read_to_string(root_dir.path().join("Renamed.md")).unwrap(),
            "first body"
        );
        let stored = workspace.draft(&first.id).unwrap().unwrap();
        assert_eq!(stored.path, "Renamed.md");
        assert_eq!(stored.family, first.family);

        // Collision: refuse, leave both files and the database untouched.
        let error = workspace.rename(&stored, "Second").unwrap_err();
        assert!(error.to_string().contains("already exists"));
        assert_eq!(
            fs::read_to_string(root_dir.path().join("Second.md")).unwrap(),
            "second body"
        );
        assert_eq!(
            fs::read_to_string(root_dir.path().join("Renamed.md")).unwrap(),
            "first body"
        );
        assert_eq!(
            workspace.draft(&first.id).unwrap().unwrap().path,
            "Renamed.md"
        );

        // An explicit .md suffix is not doubled, and the same title is a no-op.
        let third = workspace.rename(&stored, "Third.md").unwrap();
        assert_eq!(third.path, "Third.md");
        let same = workspace.rename(&third, "Third").unwrap();
        assert_eq!(same.path, "Third.md");

        // Invalid titles never move the file.
        for invalid in ["", ".hidden", "../escape", "Bad/Name", "Bad:Name"] {
            assert!(workspace.rename(&third, invalid).is_err());
        }
        assert_eq!(
            fs::read_to_string(root_dir.path().join("Third.md")).unwrap(),
            "first body"
        );
        assert_eq!(
            workspace.draft(&second.id).unwrap().unwrap().path,
            "Second.md"
        );
    }

    #[test]
    fn untitled_notes_are_collision_safe() {
        let (root_dir, _store_dir, workspace) = open_temp();
        let first = workspace.create_untitled("").unwrap();
        assert_eq!(first.path, "Untitled.md");
        assert_eq!(
            workspace
                .state(&format!("untitled:{}", first.id))
                .unwrap()
                .as_deref(),
            Some("true")
        );

        let second = workspace.create_untitled("").unwrap();
        assert_eq!(second.path, "Untitled 2.md");

        // A file that exists only on disk still reserves its name.
        fs::write(root_dir.path().join("Untitled 3.md"), "external").unwrap();
        let third = workspace.create_untitled("").unwrap();
        assert_eq!(third.path, "Untitled 4.md");
        assert_eq!(
            fs::read_to_string(root_dir.path().join("Untitled 3.md")).unwrap(),
            "external"
        );

        fs::create_dir_all(root_dir.path().join("Ideas")).unwrap();
        let in_folder = workspace.create_untitled("Ideas").unwrap();
        assert_eq!(in_folder.path, "Ideas/Untitled.md");
    }

    #[test]
    fn migrates_legacy_database_with_matildekit_schema() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let metadata = root.path().join(".matilde");
        fs::create_dir_all(&metadata).unwrap();
        let legacy_path = metadata.join("workspace.sqlite");
        {
            let connection = Connection::open(&legacy_path).unwrap();
            connection
                .execute_batch(
                    "PRAGMA foreign_keys = ON;
                     PRAGMA journal_mode = DELETE;
                     CREATE TABLE drafts (id TEXT PRIMARY KEY, path TEXT UNIQUE NOT NULL, family TEXT NOT NULL, parent TEXT, goal TEXT NOT NULL DEFAULT '', cursor INTEGER NOT NULL DEFAULT 0, scroll REAL NOT NULL DEFAULT 0);
                     CREATE TABLE snapshots (id TEXT PRIMARY KEY, source TEXT NOT NULL, child TEXT NOT NULL, path TEXT NOT NULL, created TEXT NOT NULL);
                     CREATE TABLE state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                     PRAGMA user_version = 1;
                     CREATE TABLE draft_dates (id TEXT PRIMARY KEY, created REAL NOT NULL, edited REAL NOT NULL);",
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO drafts (id, path, family, parent, goal, cursor, scroll) VALUES (?1, ?2, ?3, NULL, ?4, 7, 42.5)",
                    params!["draft-1", "Existing.md", "draft-1", "Finish the essay"],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO state (key, value) VALUES ('welcomeSeeded', 'true')",
                    [],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO draft_dates (id, created, edited) VALUES (?1, ?2, ?3)",
                    params!["draft-1", 100.0_f64, 200.0_f64],
                )
                .unwrap();
        }
        fs::write(root.path().join("Existing.md"), "Existing writing").unwrap();

        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        assert_eq!(workspace.origin(), Origin::MigratedLegacy);
        assert!(!legacy_path.exists());
        assert!(metadata.join("workspace.sqlite.migrated").exists());
        assert!(workspace.store().database_path.starts_with(store.path()));
        assert!(workspace.store().database_path.exists());

        let scan = workspace.scan().unwrap();
        assert_eq!(scan.drafts.len(), 1);
        assert_eq!(scan.drafts[0].id, "draft-1");
        assert_eq!(scan.drafts[0].goal, "Finish the essay");
        assert_eq!(scan.drafts[0].cursor, 7);
        assert_eq!(scan.drafts[0].scroll, 42.5);
        assert!(scan.drafts[0].edited_at.unwrap() >= 200.0);
        assert_eq!(workspace.read(&scan.drafts[0]).unwrap(), "Existing writing");
        assert_eq!(
            workspace.state("welcomeSeeded").unwrap().as_deref(),
            Some("true")
        );
        assert!(workspace.welcome_document().unwrap().is_none());
    }

    #[test]
    fn copied_workspace_folder_gets_its_own_store() {
        let first_root = tempdir().unwrap();
        let second_root = tempdir().unwrap();
        let store = tempdir().unwrap();

        let original = Workspace::open(first_root.path(), store.path()).unwrap();
        let original_id = original.workspace_id().to_string();
        let draft = original
            .create("Original", "", "A goal", "Shared writing")
            .unwrap();
        drop(original);

        copy_dir(first_root.path(), second_root.path());
        let copy = Workspace::open(second_root.path(), store.path()).unwrap();
        assert_eq!(copy.origin(), Origin::Forked);
        assert_ne!(copy.workspace_id(), original_id);
        assert_eq!(
            read_identity(&second_root.path().join(".matilde")).unwrap(),
            copy.workspace_id()
        );
        let scan = copy.scan().unwrap();
        assert_eq!(scan.drafts.len(), 1);
        assert_eq!(scan.drafts[0].id, draft.id);
        assert_eq!(scan.drafts[0].goal, "A goal");
        assert_eq!(copy.read(&scan.drafts[0]).unwrap(), "Shared writing");
    }

    #[test]
    fn natural_compare_orders_numeric_names() {
        let mut names = vec!["Note 10.md", "Note 2.md", "note 1.md", "Untitled 2.md"];
        names.sort_by(|left, right| natural_cmp(left, right));
        assert_eq!(
            names,
            vec!["note 1.md", "Note 2.md", "Note 10.md", "Untitled 2.md"]
        );
    }
}
