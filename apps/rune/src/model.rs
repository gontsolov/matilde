//! Application state: notes loaded from the Markdown workspace, debounced autosave,
//! and external-change detection.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::SystemTime;

use chrono::{DateTime, Datelike, Local, TimeZone};
use rune::{TextEdit, Tx, WakeKey};

use crate::assist::AssistRuntime;
use crate::feedback::{FeedbackResult, FeedbackState, SAVED_NOTICE, SENT_NOTICE};
use crate::comments::{UserComment, seed_sample_comments};
use crate::comparison::Comparison;
use crate::library::LibraryState;
use crate::prefs::Preferences;
use crate::settings::SettingsDraft;
use crate::assist::WritingReview;
use crate::exchange::{self, ExportDocument, ExportFormat, ExportOptions, NoteExport, PageSize};
use crate::sessions::{SessionController, WritingWeek, word_count};
use crate::slash::SlashState;
use crate::stash::StashState;
use crate::sync::ui::SyncManager;
use crate::windows::{self, Change};
use crate::workspace::{Draft, ScanResult, Workspace, WorkspaceError, now_seconds, unix_seconds};

/// Save debounce, matching the macOS app's ~650 ms autosave cadence.
pub const AUTOSAVE_DEBOUNCE: f64 = 0.65;
const EXTERNAL_CHECK_INTERVAL: f64 = 1.0;
const LABEL_REFRESH_INTERVAL: f64 = 60.0;

const AUTOSAVE_WAKE: WakeKey = WakeKey::new(1);
const EXTERNAL_WAKE: WakeKey = WakeKey::new(2);
const LABEL_WAKE: WakeKey = WakeKey::new(3);
const COMPARISON_WAKE: WakeKey = WakeKey::new(4);
const ASSIST_WAKE: WakeKey = WakeKey::new(5);
const STASH_WAKE: WakeKey = WakeKey::new(6);
const SLIPS_WAKE: WakeKey = WakeKey::new(14);
const SYNC_WAKE: WakeKey = WakeKey::new(7);
const SESSION_WAKE: WakeKey = WakeKey::new(8);
const FEEDBACK_WAKE: WakeKey = WakeKey::new(9);
const NOTICE_WAKE: WakeKey = WakeKey::new(10);

/// A short message at the bottom of the page that leaves by itself.
pub struct Notice {
    pub message: String,
    pub error: bool,
    /// When it leaves, on the app's own clock; set once it has been seen.
    until: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Welcome,
    Home,
    Editor,
}

#[derive(Clone)]
pub struct Comment {
    #[allow(dead_code)]
    pub author: String,
    pub is_matilde: bool,
    pub quote: String,
    pub messages: Vec<(String, String)>, // (speaker, text)
}

pub struct Note {
    /// Runtime identity used for element keys ("title-1", ...).
    pub id: usize,
    /// Workspace draft ID (empty for sample/headless notes).
    pub draft_id: String,
    /// Workspace-relative path, e.g. "Essays/My note.md".
    pub path: String,
    pub folder: String,
    pub family: String,
    #[allow(dead_code)]
    pub parent: Option<String>,
    pub title: TextEdit,
    pub goal: TextEdit,
    pub body: TextEdit,
    /// Relative edited label shown in Home and the sidebar.
    pub edited: String,
    pub edited_at: Option<f64>,
    pub comments: Vec<Comment>,
    pub private_comments: Vec<UserComment>,
    pub archived_comments: Vec<UserComment>,
    pub reviews: Vec<WritingReview>,
    last_body_before: Option<String>,
    saved_title: String,
    saved_goal: String,
    saved_body: String,
    observed_title: String,
    observed_goal: String,
    pub(crate) observed_body: String,
    disk_mtime: Option<SystemTime>,
    disk_len: u64,
    pub untitled: bool,
}

impl Note {
    /// Stable family key: sample notes without workspace families stand alone.
    pub fn family_key(&self) -> String {
        if self.family.is_empty() {
            format!("note-{}", self.id)
        } else {
            self.family.clone()
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.title.text.trim() != self.saved_title
            || self.goal.text != self.saved_goal
            || self.body.text != self.saved_body
    }

    /// Returns true when the user edited any field since the last poll.
    pub fn observe_changes(&mut self) -> bool {
        let mut changed = false;
        if self.title.text != self.observed_title {
            self.observed_title = self.title.text.clone();
            changed = true;
        }
        if self.goal.text != self.observed_goal {
            self.observed_goal = self.goal.text.clone();
            changed = true;
        }
        if self.body.text != self.observed_body {
            self.last_body_before = Some(self.observed_body.clone());
            self.observed_body = self.body.text.clone();
            changed = true;
        }
        changed
    }

    fn sync_saved_to_current(&mut self) {
        self.saved_title = self.title.text.trim().to_string();
        self.saved_goal = self.goal.text.clone();
        self.saved_body = self.body.text.clone();
        self.observed_title = self.title.text.clone();
        self.observed_goal = self.goal.text.clone();
        self.observed_body = self.body.text.clone();
    }

    /// Keep the caret and undo history of fields whose text is the same after a fresh read.
    fn keep_editing_state(&mut self, old: Note, keep_comments: bool) {
        if self.title.text == old.title.text {
            self.title = old.title;
        }
        if self.goal.text == old.goal.text {
            self.goal = old.goal;
        }
        if self.body.text == old.body.text {
            self.body = old.body;
            if keep_comments {
                self.private_comments = old.private_comments;
                self.archived_comments = old.archived_comments;
                self.reviews = old.reviews;
            }
        }
    }

    fn refresh_disk_stamp(&mut self, workspace: &Workspace) {
        let stamp = workspace
            .url(&self.path)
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

    fn from_draft(
        id: usize,
        draft: Draft,
        title: String,
        body: String,
        untitled: bool,
        now: f64,
    ) -> Self {
        let goal = draft.goal.clone();
        Self {
            id,
            draft_id: draft.id.clone(),
            path: draft.path.clone(),
            folder: draft.folder(),
            family: draft.family.clone(),
            parent: draft.parent.clone(),
            title: TextEdit::new(title.clone()),
            goal: TextEdit::new(goal.clone()),
            body: body_edit(&body),
            edited: relative_time(draft.edited_at, now),
            edited_at: draft.edited_at,
            comments: Vec::new(),
            private_comments: Vec::new(),
            archived_comments: Vec::new(),
            reviews: Vec::new(),
            last_body_before: None,
            saved_title: title.clone(),
            saved_goal: goal.clone(),
            saved_body: body.clone(),
            observed_title: title,
            observed_goal: goal,
            observed_body: body,
            disk_mtime: None,
            disk_len: 0,
            untitled,
        }
    }

    fn sample_new(id: usize) -> Self {
        Self {
            id,
            draft_id: String::new(),
            path: String::new(),
            folder: String::new(),
            family: String::new(),
            parent: None,
            title: TextEdit::new(""),
            goal: TextEdit::new(""),
            body: body_edit(""),
            edited: "Just now".into(),
            edited_at: None,
            comments: Vec::new(),
            private_comments: Vec::new(),
            archived_comments: Vec::new(),
            reviews: Vec::new(),
            last_body_before: None,
            saved_title: String::new(),
            saved_goal: String::new(),
            saved_body: String::new(),
            observed_title: String::new(),
            observed_goal: String::new(),
            observed_body: String::new(),
            disk_mtime: None,
            disk_len: 0,
            untitled: true,
        }
    }

    fn observed_changed_since_saved(&self) -> bool {
        self.observed_title != self.title.text
            || self.observed_goal != self.goal.text
            || self.observed_body != self.body.text
    }

    fn sync_observed_to_current(&mut self) {
        self.observed_title = self.title.text.clone();
        self.observed_goal = self.goal.text.clone();
        self.observed_body = self.body.text.clone();
    }
}

/// Window-point anchor for the sidebar note right-click context menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidebarContextMenu {
    pub note_index: usize,
    pub x: f32,
    pub y: f32,
}

pub struct State {
    pub screen: Screen,
    pub active: usize,
    pub notes: Vec<Note>,
    pub folders: Vec<String>,
    pub collapsed_folders: HashSet<String>,
    pub hover_folder: Option<String>,
    pub sidebar_focused: bool,
    pub sidebar_context_menu: Option<SidebarContextMenu>,
    pub switcher_open: bool,
    pub assist_menu_open: bool,
    pub more_menu_open: bool,
    /// Export is unfolded in that menu.
    pub more_export_open: bool,
    pub toolbar_dimmed: bool,
    /// The note's own title has scrolled out of view, so the top bar shows it.
    pub title_scrolled: bool,
    /// How far the top bar's title has come in, 0 to 1; follows the scroll exactly.
    pub title_progress: rune::Live<f32>,
    pub outline: crate::outline::OutlineState,
    pub gaps: crate::gaps::GapState,
    pub place: crate::place::Place,
    pub paper_motion: crate::paper_motion::PaperMotion,
    /// The window opening or crumpling with the app.
    pub door: crate::door::Door,
    pub ribbons: crate::ribbon::Ribbons,
    pub finished: crate::finished::Finished,
    pub first_page: crate::first_page::FirstPage,
    pub note_links: crate::note_links::NoteLinks,
    pub pill: crate::assist::PillTiming,
    pub proof: crate::proof::ProofState,
    pub comparison: Option<Comparison>,
    pub sidebar_open: bool,
    #[allow(dead_code)]
    pub margin_open: bool,
    pub palette_open: bool,
    pub palette_query: TextEdit,
    /// Highlighted row of the command palette (index into the flattened notes + actions list).
    pub palette_selection: usize,
    #[allow(dead_code)]
    pub reply_draft: TextEdit,
    pub assist: AssistRuntime,
    pub stash: StashState,
    /// Loose slips shared by every window (`slip.rs`).
    pub slips: crate::slip::Slips,
    /// Some text while a headless `slip` scene previews the sheet over a neutral backdrop.
    pub slip_scene: Option<String>,
    pub workspace: Option<Workspace>,
    pub next_id: usize,
    pub theme_override: Option<bool>,
    /// Device-local preferences: appearance, writing typography, spellcheck, notes folder.
    pub prefs: Preferences,
    /// Spelling while typing, driven by the preferences.
    pub spellcheck: bool,
    /// Where this session writes rune-preferences.json; None in headless samples and tests.
    pub prefs_path: Option<std::path::PathBuf>,
    /// Pending writing and appearance edits inside the Settings dialog.
    pub settings: SettingsDraft,
    /// Anonymous counts, for those who said yes.
    pub usage: crate::usage::Usage,
    /// Library dialogs, the folder context menu and sidebar drag/drop state.
    pub library: LibraryState,
    /// The folder Start writing opens (~/Documents/Matilde or MATILDE_WORKSPACE); production
    /// launch sets it so headless samples never touch a real home folder by accident.
    pub default_root: Option<std::path::PathBuf>,
    pub autosave_due: Option<f64>,
    pub next_external_check: f64,
    /// A folder listing that differed from the loaded notes at the last check.
    pub outside_listing: Option<(Vec<String>, Vec<String>)>,
    pub next_label_refresh: f64,
    pub sync: SyncManager,
    pub session: SessionController,
    /// Sentence versions of the active note (local to this workspace's database).
    pub versions: crate::versions::VersionsState,
    pub slash: SlashState,
    pub feedback: FeedbackState,
    pub share: crate::margin_links::ShareState,
    pub whats_new: crate::whats_new::WhatsNewState,
    pub notice: Option<Notice>,
    /// Find in the note: bar state, matches and the current match.
    pub find: crate::find::FindState,
    /// Local Markdown images: decoded pixels and their placeholder states.
    pub images: crate::images::ImageState,
    /// The link dialog opened by ⌘K over selected words.
    pub links: crate::links::LinkState,
    /// This window's key among the open windows (empty in headless runs).
    pub window: String,
    window_title: String,
}

pub fn body_edit(text: &str) -> TextEdit {
    TextEdit::new(text).with_return_inserts_newline(true)
}

fn body_edit_owned(text: String) -> TextEdit {
    TextEdit::new(text).with_return_inserts_newline(true)
}

/// Title shown for a note whose inline title is empty (or only whitespace).
pub fn note_title_label(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Relative edited timestamps matching the macOS app's sidebar format.
pub fn relative_time(edited_at: Option<f64>, now: f64) -> String {
    let Some(timestamp) = edited_at else {
        return String::new();
    };
    let elapsed = (now - timestamp).max(0.0);
    if elapsed < 60.0 {
        return "Just now".into();
    }
    if elapsed < 3600.0 {
        return format!("{}m ago", (elapsed / 60.0).floor() as i64);
    }
    let Some(date) = local_datetime(timestamp) else {
        return format!("{}h ago", (elapsed / 3600.0).floor() as i64);
    };
    let Some(now_date) = local_datetime(now) else {
        return format!("{}h ago", (elapsed / 3600.0).floor() as i64);
    };
    if date.date_naive() == now_date.date_naive() {
        return format!("{}h ago", (elapsed / 3600.0).floor() as i64);
    }
    let today = now_date.date_naive();
    if let Some(yesterday) = today.pred_opt() {
        if date.date_naive() == yesterday {
            return "Yesterday".into();
        }
    }
    if elapsed < 7.0 * 86400.0 {
        return weekday_name(date.weekday()).into();
    }
    if date.year() == now_date.year() {
        return format!("{} {}", date.day(), month_abbreviation(date.month()));
    }
    format!(
        "{} {} {}",
        date.day(),
        month_abbreviation(date.month()),
        date.year()
    )
}

fn local_datetime(timestamp: f64) -> Option<DateTime<Local>> {
    let seconds = timestamp.floor() as i64;
    let nanos = ((timestamp - timestamp.floor()).clamp(0.0, 0.999_999_999) * 1e9) as u32;
    Local.timestamp_opt(seconds, nanos).single()
}

fn weekday_name(weekday: chrono::Weekday) -> &'static str {
    use chrono::Weekday::*;
    match weekday {
        Mon => "Monday",
        Tue => "Tuesday",
        Wed => "Wednesday",
        Thu => "Thursday",
        Fri => "Friday",
        Sat => "Saturday",
        Sun => "Sunday",
    }
}

fn month_abbreviation(month: u32) -> &'static str {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    MONTHS
        .get(month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("")
}

impl State {
    /// Deterministic sample data for headless snapshots and development scenes. It never
    /// touches the user's real workspace or store.
    pub fn default() -> Self {
        let mut notes = vec![
            sample_note(
                0,
                "Why I Love Berlin in November",
                "Capture the quiet shift in the city without sounding nostalgic",
                "Most people tell you to visit Berlin in June, when the canals smell like sunscreen and every park turns into a living room. They aren't wrong, exactly — they just miss the version of the city that feels *most honest*.\n\n## When the light leaves at four\n\nIn November the streets stop performing. Cafés fog up from the inside. You can walk from Kreuzberg to Mitte without hearing a single Bluetooth speaker, and the **yellow U-Bahn trains** look like warm lanterns cutting across the canal.\n\n> Writing gets easier when the weather stops asking you to be somewhere else.\n\nA few small rituals that keep the month bright:\n\n- Walk along the Landwehrkanal before the streetlights click on\n- Keep a real notebook beside the mug\n- [x] Draft the opening without editing\n- [ ] Tighten the closing paragraph",
                "5 minutes ago",
                vec![
                    Comment {
                        author: "Matilde".into(),
                        is_matilde: true,
                        quote: "the streets stop performing".into(),
                        messages: vec![(
                            "Matilde".into(),
                            "Strong turn of phrase — it earns the contrast with June. Do you want one concrete sensory detail in the café sentence to anchor it?".into(),
                        )],
                    },
                    Comment {
                        author: "Note to self".into(),
                        is_matilde: false,
                        quote: "yellow U-Bahn trains look like warm lanterns".into(),
                        messages: vec![(
                            "You".into(),
                            "Keep this image — maybe tie it back to the closing line.".into(),
                        )],
                    },
                ],
            ),
            sample_note(
                1,
                "On Writing Without Slop",
                "Explain why AI should challenge a draft, never replace the writer",
                "A good editor never grabs the pen out of your hand. They sit across the table, tap a paragraph in the margin, and ask what you *actually* meant.\n\n## The cost of smooth sentences\n\nWhen a machine writes three smooth paragraphs for you, **the draft gets longer while your thinking gets thinner**. The sentences look finished before the idea has even survived a single honest question.\n\n1. Start from a messy paragraph in your own voice\n2. Ask for pushback, not replacement prose\n3. Keep every rewrite behind an explicit choice",
                "2 hours ago",
                vec![Comment {
                    author: "Matilde".into(),
                    is_matilde: true,
                    quote: "the draft gets longer while your thinking gets thinner".into(),
                    messages: vec![(
                        "Matilde".into(),
                        "Clear thesis. Consider leading with this sentence or echoing it at the end so the piece lands on a single beat.".into(),
                    )],
                }],
            ),
            sample_note(
                2,
                "Notes on Quiet Tools",
                "Sketch design principles for software that respects attention",
                "Software rarely trusts silence. Every toolbar wants a badge, every empty space wants a prompt, and every save wants a toast.\n\nA notebook doesn't congratulate you for opening it. It just lies flat on the desk with good paper and waits. Even plain \u{60}Markdown\u{60} files stay readable twenty years later — see [matilde.page](https://matilde.page) for the full philosophy.",
                "Yesterday",
                Vec::new(),
            ),
        ];
        seed_sample_comments(&mut notes);

        Self {
            screen: Screen::Home,
            active: 0,
            notes,
            folders: vec![String::new()],
            collapsed_folders: HashSet::new(),
            hover_folder: None,
            sidebar_focused: false,
            sidebar_context_menu: None,
            switcher_open: false,
            assist_menu_open: false,
            more_menu_open: false,
            more_export_open: false,
            toolbar_dimmed: false,
            title_scrolled: false,
            title_progress: rune::Live::new(0.0),
            outline: Default::default(),
            gaps: Default::default(),
            place: Default::default(),
            paper_motion: Default::default(),
            door: Default::default(),
            ribbons: Default::default(),
            finished: Default::default(),
            first_page: Default::default(),
            note_links: Default::default(),
            pill: Default::default(),
            proof: crate::proof::ProofState::default(),
            comparison: None,
            sidebar_open: true,
            margin_open: true,
            palette_open: false,
            palette_query: TextEdit::new(""),
            palette_selection: 0,
            reply_draft: TextEdit::new(""),
            assist: AssistRuntime::new(),
            stash: StashState::default(),
            slips: crate::slip::Slips::default(),
            slip_scene: None,
            workspace: None,
            next_id: 3,
            theme_override: None,
            prefs: Preferences::default(),
            spellcheck: true,
            prefs_path: None,
            settings: SettingsDraft::default(),
            usage: crate::usage::Usage::default(),
            library: LibraryState::default(),
            default_root: None,
            autosave_due: None,
            next_external_check: 0.0,
            outside_listing: None,
            next_label_refresh: 0.0,
            sync: SyncManager::default(),
            window: String::new(),
            window_title: String::new(),
            session: SessionController::default(),
            versions: crate::versions::VersionsState::default(),
            slash: SlashState::default(),
            feedback: FeedbackState::default(),
            share: crate::margin_links::ShareState::default(),
            whats_new: crate::whats_new::WhatsNewState::default(),
            notice: None,
            find: crate::find::FindState::default(),
            images: crate::images::ImageState::default(),
            links: crate::links::LinkState::default(),
        }
    }

    pub fn empty() -> Self {
        Self {
            screen: Screen::Home,
            active: 0,
            notes: Vec::new(),
            folders: vec![String::new()],
            collapsed_folders: HashSet::new(),
            hover_folder: None,
            sidebar_focused: false,
            sidebar_context_menu: None,
            switcher_open: false,
            assist_menu_open: false,
            more_menu_open: false,
            more_export_open: false,
            toolbar_dimmed: false,
            title_scrolled: false,
            title_progress: rune::Live::new(0.0),
            outline: Default::default(),
            gaps: Default::default(),
            place: Default::default(),
            paper_motion: Default::default(),
            door: Default::default(),
            ribbons: Default::default(),
            finished: Default::default(),
            first_page: Default::default(),
            note_links: Default::default(),
            pill: Default::default(),
            proof: crate::proof::ProofState::default(),
            comparison: None,
            sidebar_open: true,
            margin_open: true,
            palette_open: false,
            palette_query: TextEdit::new(""),
            palette_selection: 0,
            reply_draft: TextEdit::new(""),
            assist: AssistRuntime::new(),
            stash: StashState::default(),
            slips: crate::slip::Slips::default(),
            slip_scene: None,
            workspace: None,
            next_id: 0,
            theme_override: None,
            prefs: Preferences::default(),
            spellcheck: true,
            prefs_path: None,
            settings: SettingsDraft::default(),
            usage: crate::usage::Usage::default(),
            library: LibraryState::default(),
            default_root: None,
            autosave_due: None,
            next_external_check: 0.0,
            outside_listing: None,
            next_label_refresh: 0.0,
            sync: SyncManager::default(),
            window: String::new(),
            window_title: String::new(),
            session: SessionController::default(),
            versions: crate::versions::VersionsState::default(),
            slash: SlashState::default(),
            feedback: FeedbackState::default(),
            share: crate::margin_links::ShareState::default(),
            whats_new: crate::whats_new::WhatsNewState::default(),
            notice: None,
            find: crate::find::FindState::default(),
            images: crate::images::ImageState::default(),
            links: crate::links::LinkState::default(),
        }
    }

    /// Production launch: open the chosen, default or already existing Matilde workspace and
    /// seed its welcome document when empty. A machine with no workspace yet opens on the
    /// welcome screen instead, and nothing is created until Start writing.
    pub fn launch() -> Self {
        let prefs_path = crate::prefs::default_path();
        let prefs = crate::prefs::Preferences::load(&prefs_path);
        let store_base = crate::workspace::default_store_base();
        crate::usage::note_first_launch(&store_base, prefs_path.exists());
        let home = crate::platform::home_dir();
        let env_workspace = std::env::var_os("MATILDE_WORKSPACE");
        let root = crate::prefs::startup_workspace(
            env_workspace.as_deref(),
            prefs.workspace.as_deref(),
            home.as_deref(),
            &store_base,
        );
        let mut prefs = prefs;
        // A chosen folder that is gone for now (an unplugged disk, a renamed folder) is never
        // swapped for another one, and the choice is kept for when it comes back.
        let missing = prefs
            .workspace
            .clone()
            .filter(|path| env_workspace.is_none() && !std::path::Path::new(path).is_dir());
        let root = if missing.is_some() { None } else { root };
        let mut state = match root {
            Some(root) => match crate::welcome::load_workspace(&root, &store_base) {
                Ok(state) => {
                    if env_workspace.is_none() {
                        prefs.workspace = Some(root.to_string_lossy().into_owned());
                    }
                    state
                }
                Err(error) => {
                    eprintln!("Matilde: could not open the workspace: {error}");
                    let mut state = crate::welcome::welcome_state();
                    state.set_error_notice(format!("Could not open the notes folder: {error}"));
                    state.first_page.look_for_folder();
                    state
                }
            },
            None => {
                let mut state = crate::welcome::welcome_state();
                if let Some(path) = missing {
                    let shown = crate::prefs::display_path(std::path::Path::new(&path));
                    state.set_error_notice(format!("Your notes folder {shown} can\u{2019}t be found."));
                    state.first_page.look_for_folder();
                }
                state
            }
        };
        state.prefs_path = Some(prefs_path.clone());
        state.default_root = Some(crate::workspace::default_workspace_root());
        state.set_prefs(prefs);
        if state.prefs_path.is_some() && state.workspace.is_some() {
            state.save_prefs();
        }
        state
    }

    /// Load notes from an already-open workspace (used by launch and tests).
    pub fn loaded(workspace: Workspace) -> Result<Self, WorkspaceError> {
        let ScanResult { drafts, folders } = workspace.scan()?;
        let now = now_seconds();
        let mut notes = Vec::new();
        for draft in drafts {
            match note_for_draft(notes.len(), &workspace, draft, now) {
                Ok(note) => notes.push(note),
                Err(error) => {
                    eprintln!("Matilde: could not read note: {error}");
                    continue;
                }
            }
        }
        notes.sort_by(newest_first);
        for (index, note) in notes.iter_mut().enumerate() {
            note.id = index;
        }
        let mut state = Self::empty();
        state.next_id = notes.len();
        state.notes = notes;
        state.folders = folders;
        state.ribbons.load(&workspace);
        state.finished.load(&workspace);
        state.note_links.load(&workspace);
        state.workspace = Some(workspace);
        state.load_assist_config();
        state.versions_bind_active();
        Ok(state)
    }

    /// Keep the notes ordered newest-first (for Home's three cards and the sidebar),
    /// following the selected note by its stable runtime ID.
    pub fn resort_notes(&mut self) {
        if self.notes.len() < 2 {
            return;
        }
        let active_id = self.notes.get(self.active).map(|note| note.id);
        self.notes.sort_by(newest_first);
        if let Some(active_id) = active_id {
            if let Some(index) = self.notes.iter().position(|note| note.id == active_id) {
                self.active = index;
            }
        }
    }

    pub fn open_note(&mut self, index: usize) {
        if let Some(id) = self.notes.get(index).map(|note| note.id) {
            self.palette_open = false;
            self.find.open = false;
            self.sidebar_context_menu = None;
            let draft_id = self.notes[index].draft_id.clone();
            if self.focus_note_elsewhere(&draft_id) {
                return;
            }
            self.close_margin();
            self.leave_link_menu();
        self.flush_active();
            self.close_comparison();
            self.settle_links(true);
            // Take in what another window just did to this note before showing it.
            self.apply_window_changes(0.0);
            // Saving re-sorts the list, so find the note again.
            let Some(index) = self.index_of(id) else { return };
            self.active = index;
            self.screen = Screen::Editor;
            self.used();
            self.palette_open = false;
            self.switcher_open = false;
            self.assist_menu_open = false;
            self.more_menu_open = false;
        self.session.menu_open = false;
            self.sidebar_context_menu = None;
            self.toolbar_dimmed = false;
            self.assist_bind_active();
            self.stash_bind_active();
            if let Some(workspace) = &self.workspace {
                self.ribbons.load(workspace);
            }
            self.return_to_place();
            self.ribbons.opening(&self.notes[index]);
            let family = self.notes[index].family_key();
            self.finished.moved_on(Some(&family));
            self.versions_bind_active();
            crate::keep_going::ensure_for_active(self);
            if let Some(session) = self.session.active.as_mut() {
                session.resume(now_seconds());
            }
            self.publish_window();
        }
    }

    fn index_of(&self, id: usize) -> Option<usize> {
        self.notes.iter().position(|note| note.id == id)
    }

    pub fn go_home(&mut self) {
        self.close_margin();
        self.leave_link_menu();
        self.flush_active();
        self.settle_links(true);
        self.assist_cancel_job(true);
        self.assist.idle_deadline = None;
        self.stash.is_open = false;
        self.close_comparison();
        self.screen = Screen::Home;
        self.finished.moved_on(None);
        if let Some(workspace) = &self.workspace {
            self.ribbons.load(workspace);
        }
        self.palette_open = false;
        self.find.open = false;
        self.switcher_open = false;
        self.assist_menu_open = false;
        self.more_menu_open = false;
        self.session.menu_open = false;
        self.sidebar_context_menu = None;
        self.toolbar_dimmed = false;
        if let Some(session) = self.session.active.as_mut() {
            session.pause(now_seconds());
        }
        self.publish_window();
    }

    pub fn create_note(&mut self, tx: &mut Tx) {
        let under = self.paper_under();
        if let Some(id) = self.create_note_now() {
            self.count_usage(crate::usage::Counted::Created);
            self.play_new_sheet(id, under);
            // The page or Home it covers lies beneath at once, instead of leaving on top of it.
            tx.instant();
            tx.focus(format!("title-{id}"), false);
            tx.scroll_to_y("sidebar-list", 0.0);
        }
    }

    /// Create a new note inside a folder from the sidebar hover control.
    pub fn create_note_in_folder(&mut self, folder: &str, tx: &mut Tx) {
        let under = self.paper_under();
        if let Some(id) = self.create_note_in(folder) {
            self.count_usage(crate::usage::Counted::Created);
            self.play_new_sheet(id, under);
            // The page or Home it covers lies beneath at once, instead of leaving on top of it.
            tx.instant();
            tx.focus(format!("title-{id}"), false);
        }
    }

    /// Create a new note immediately (a unique Untitled.md on disk) and select it.
    /// Returns the new note's runtime ID, so the caller can focus its inline title.
    pub fn create_note_now(&mut self) -> Option<usize> {
        self.create_note_in("")
    }

    pub fn create_note_in(&mut self, folder: &str) -> Option<usize> {
        self.leave_link_menu();
        self.flush_active();
        self.close_comparison();
        let id = self.next_id;
        let now = now_seconds();
        let note = if let Some(workspace) = self.workspace.as_ref() {
            match workspace.create_untitled(folder) {
                Ok(draft) => match note_for_draft(id, workspace, draft, now) {
                    Ok(note) => note,
                    Err(error) => {
                        eprintln!("Matilde: could not create a note: {error}");
                        return None;
                    }
                },
                Err(error) => {
                    eprintln!("Matilde: could not create a note: {error}");
                    return None;
                }
            }
        } else {
            let mut note = Note::sample_new(id);
            note.folder = folder.to_string();
            note
        };
        self.next_id = id + 1;
        self.notes.insert(0, note);
        self.active = 0;
        self.screen = Screen::Editor;
        self.palette_open = false;
        self.switcher_open = false;
        self.assist_menu_open = false;
        self.more_menu_open = false;
        self.session.menu_open = false;
        self.toolbar_dimmed = false;
        self.reveal_folder(folder);
        self.finished.moved_on(None);
        if self.finished.filter == crate::finished::Filter::Finished {
            self.finished.show(crate::finished::Filter::All);
        }
        self.assist_bind_active();
        self.stash_bind_active();
        self.versions_bind_active();
        self.announce_new_note();
        Some(id)
    }

    /// Collapse or expand a folder in the sidebar (session-only state).
    pub fn toggle_folder(&mut self, folder: &str) {
        let key = folder.to_string();
        if !self.collapsed_folders.remove(&key) {
            self.collapsed_folders.insert(key);
        }
    }

    /// Expand `folder` and every folder it sits in, so its rows are in the sidebar.
    pub fn reveal_folder(&mut self, folder: &str) {
        let prefix = |collapsed: &str| {
            collapsed == folder || folder.strip_prefix(collapsed).is_some_and(|rest| rest.starts_with('/'))
        };
        self.collapsed_folders.retain(|collapsed| !prefix(collapsed));
    }

    /// The folders with a row in the sidebar, in order: the top level first, then every folder
    /// directly followed by its subfolders. Folders inside a collapsed one are left out.
    pub fn sidebar_folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = self
            .folders
            .iter()
            .filter(|folder| {
                !folder
                    .match_indices('/')
                    .any(|(at, _)| self.is_folder_collapsed(&folder[..at]))
            })
            .cloned()
            .collect();
        if let Some(listed) = self.listed_families() {
            let homes: HashSet<&str> = listed
                .iter()
                .filter_map(|family| self.family_main_index(family))
                .map(|index| self.notes[index].folder.as_str())
                .collect();
            folders.retain(|folder| {
                folder.is_empty()
                    || homes.iter().any(|home| {
                        home.strip_prefix(folder.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                    })
            });
        }
        // By name part, so "Essays 2" never lands between "Essays" and "Essays/Drafts".
        folders.sort_by_cached_key(|folder| {
            folder
                .split('/')
                .map(|part| (part.to_lowercase(), part.to_string()))
                .collect::<Vec<_>>()
        });
        folders
    }

    pub fn is_folder_collapsed(&self, folder: &str) -> bool {
        self.collapsed_folders.contains(folder)
    }

    /// Every note index that shares the family key, in sidebar order.
    pub fn family_indices(&self, family_key: &str) -> Vec<usize> {
        self.notes
            .iter()
            .enumerate()
            .filter(|(_, note)| note.family_key() == family_key)
            .map(|(index, _)| index)
            .collect()
    }

    /// The draft whose row represents a family in the sidebar.
    pub fn family_main_index(&self, family_key: &str) -> Option<usize> {
        let members = self.family_indices(family_key);
        members
            .iter()
            .copied()
            .find(|&index| {
                let note = &self.notes[index];
                !note.draft_id.is_empty()
                    && note.draft_id == note.family
                    && note.family == family_key
            })
            .or_else(|| {
                members
                    .iter()
                    .copied()
                    .find(|&index| self.notes[index].parent.is_none())
            })
            .or_else(|| members.first().copied())
    }

    /// Families shown inside one folder: (main note index, branch count).
    pub fn families_in_folder(&self, folder: &str) -> Vec<(usize, usize)> {
        let mut families: Vec<String> = Vec::new();
        for note in &self.notes {
            let key = note.family_key();
            if !families.contains(&key) {
                families.push(key);
            }
        }
        let listed = self.listed_families();
        let mut rows = Vec::new();
        for family in families {
            if listed.as_ref().is_some_and(|listed| !listed.contains(&family)) {
                continue;
            }
            let Some(main) = self.family_main_index(&family) else {
                continue;
            };
            if self.notes[main].folder != folder {
                continue;
            }
            let count = self.family_indices(&family).len();
            rows.push((main, count));
        }
        rows
    }

    /// Move the active family's notes in this folder to another folder. Draft IDs,
    /// metadata and snapshots stay intact; existing files are never overwritten.
    pub fn move_active_to_folder(&mut self, folder: &str) -> bool {
        self.move_note_to_folder(self.active, folder)
    }

    /// Move the family containing `index` in its current folder to `folder`.
    pub fn move_note_to_folder(&mut self, index: usize, folder: &str) -> bool {
        let Some(id) = self.notes.get(index).map(|note| note.id) else {
            return false;
        };
        self.flush_active();
        let Some(note) = self.notes.iter().find(|note| note.id == id) else {
            return false;
        };
        let family = note.family_key();
        let from = note.folder.clone();
        if from == folder {
            return false;
        }
        let Some(workspace) = self.workspace.as_ref() else {
            return false;
        };
        let drafts = match workspace.movable_note(&family, &from) {
            Ok(drafts) => drafts,
            Err(error) => {
                eprintln!("Matilde: could not read notes to move: {error}");
                return false;
            }
        };
        if drafts.is_empty() {
            return false;
        }
        let before = self.note_paths();
        let moves = match workspace.move_drafts_native(&drafts, folder) {
            Ok(moves) => moves,
            Err(error) => {
                eprintln!("Matilde: could not move note: {error}");
                return false;
            }
        };
        for note in &mut self.notes {
            if let Some(path) = moves.get(&note.draft_id) {
                note.path = path.clone();
                note.folder = folder.to_string();
            }
        }
        for draft_id in moves.keys() {
            self.post_change(Change::Note(draft_id.clone()));
        }
        self.notes_moved(&before, true);
        self.settle_links(true);
        self.reveal_folder(folder);
        self.sidebar_context_menu = None;
        true
    }

    /// Move the active note's Markdown file to native Trash. Children survive and stay
    /// in the workspace; snapshots are untouched.
    pub fn trash_active(&mut self) -> bool {
        self.trash_note(self.active)
    }

    /// Move the note at `index` to native Trash without requiring it to be active first.
    /// Children survive and stay in the workspace; snapshots are untouched.
    pub fn trash_note(&mut self, index: usize) -> bool {
        if index >= self.notes.len() {
            return false;
        }
        self.sidebar_context_menu = None;
        if self.trash_elsewhere(&self.notes[index].draft_id) {
            return true;
        }
        let removing_active = index == self.active;
        // Saving re-sorts the list, so follow the note rather than its row.
        let mut index = index;
        if removing_active {
            self.flush_active();
            self.close_comparison();
            index = self.active;
        } else if self
            .comparison
            .as_ref()
            .is_some_and(|c| c.draft_id == self.notes[index].draft_id)
        {
            self.close_comparison();
        }
        let draft_id = self.notes[index].draft_id.clone();
        if draft_id.is_empty() {
            return false;
        }
        let Some(workspace) = self.workspace.as_ref() else {
            return false;
        };
        let draft = match workspace.draft(&draft_id) {
            Ok(Some(draft)) => draft,
            Ok(None) => return false,
            Err(error) => {
                eprintln!("Matilde: could not load note for Trash: {error}");
                return false;
            }
        };
        if let Err(error) = workspace.trash_draft(&draft) {
            eprintln!("Matilde: could not move note to Trash: {error}");
            return false;
        }
        let shown = removing_active && self.screen == Screen::Editor;
        let offset = self.place.offset_of(self.notes[index].id);
        self.remember_path(&draft.path, &draft_id);
        let removed = self.notes.remove(index);
        for note in &mut self.notes {
            if note.parent.as_deref() == Some(draft_id.as_str()) {
                note.parent = draft.parent.clone();
            }
        }
        self.switcher_open = false;
        self.assist_menu_open = false;
        self.more_menu_open = false;
        self.session.menu_open = false;
        self.sidebar_context_menu = None;
        self.toolbar_dimmed = false;
        if self.notes.is_empty() {
            self.active = 0;
            self.screen = Screen::Home;
            self.assist_bind_active();
            self.stash_bind_active();
            self.versions_bind_active();
        } else if removing_active {
            self.active = index.min(self.notes.len() - 1);
            if windows::holder(&self.window, &self.notes[self.active].draft_id).is_some() {
                self.screen = Screen::Home;
            }
            self.assist_bind_active();
            self.stash_bind_active();
            self.versions_bind_active();
        } else if index < self.active {
            self.active -= 1;
        }
        if shown {
            self.play_discard(removed, offset);
        }
        self.post_change(Change::Note(draft_id));
        self.publish_window();
        true
    }

    /// Snapshot the active draft, create a uniquely named sibling branch, and open it.
    pub fn branch_active(&mut self) -> Option<usize> {
        self.branch_note(self.active)
    }

    /// Snapshot the draft at `index`, create a uniquely named sibling branch, and open it.
    pub fn branch_note(&mut self, index: usize) -> Option<usize> {
        let id = self.notes.get(index)?.id;
        self.flush_active();
        self.close_comparison();
        let index = self.index_of(id)?;
        let draft_id = self.notes.get(index)?.draft_id.clone();
        if draft_id.is_empty() {
            return None;
        }
        let body = self.notes[index].body.text.clone();
        let workspace = self.workspace.as_ref()?;
        let source = workspace.draft(&draft_id).ok().flatten()?;
        let child = match workspace.branch(&source, &body) {
            Ok(child) => child,
            Err(error) => {
                eprintln!("Matilde: could not branch draft: {error}");
                return None;
            }
        };
        let id = self.next_id;
        let now = now_seconds();
        let note = match note_for_draft(id, workspace, child, now) {
            Ok(note) => note,
            Err(error) => {
                eprintln!("Matilde: could not open new branch: {error}");
                return None;
            }
        };
        let folder = note.folder.clone();
        self.next_id = id + 1;
        self.notes.insert(0, note);
        self.active = 0;
        self.screen = Screen::Editor;
        self.palette_open = false;
        self.switcher_open = false;
        self.assist_menu_open = false;
        self.more_menu_open = false;
        self.session.menu_open = false;
        self.sidebar_context_menu = None;
        self.toolbar_dimmed = false;
        self.reveal_folder(&folder);
        self.return_to_place();
        self.assist_bind_active();
        self.stash_bind_active();
        self.versions_bind_active();
        self.announce_new_note();
        Some(id)
    }

    fn announce_new_note(&mut self) {
        self.post_change(Change::Note(self.notes[self.active].draft_id.clone()));
        self.publish_window();
    }

    /// Absolute filesystem path for the note at `index`, when backed by a workspace.
    pub fn note_full_path(&self, index: usize) -> Option<String> {
        let note = self.notes.get(index)?;
        let workspace = self.workspace.as_ref()?;
        let path = workspace.url(&note.path).ok()?;
        Some(path.to_string_lossy().into_owned())
    }

    /// Reveal the note's Markdown file in Finder or File Explorer.
    #[cfg(any(target_os = "macos", windows))]
    pub fn reveal_note(&self, index: usize, _tx: &mut rune::Tx) {
        let Some(path) = self.note_full_path(index) else {
            return;
        };
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg("-R").arg(&path).spawn();
        #[cfg(windows)]
        let _ = _tx.reveal_path(&path);
    }

    /// Synchronously write pending edits for the active note. Returns true when something
    /// changed on disk or in the metadata store.
    pub fn flush_active(&mut self) -> bool {
        self.autosave_due = None;
        self.stash_flush();
        self.keep_place();
        if self.active >= self.notes.len() {
            return false;
        }
        let Some(workspace) = self.workspace.as_ref() else {
            let note = &mut self.notes[self.active];
            note.sync_saved_to_current();
            return false;
        };
        let note = &mut self.notes[self.active];
        if !note.is_dirty() {
            if note.observed_changed_since_saved() {
                note.sync_observed_to_current();
            }
            return false;
        }
        let path = note.path.clone();
        match flush_note(workspace, note) {
            Ok(()) => {
                let draft_id = note.draft_id.clone();
                if note.path != path {
                    let before = HashMap::from([(draft_id.clone(), path)]);
                    self.notes_moved(&before, true);
                }
                self.resort_notes();
                self.post_change(Change::Note(draft_id));
                true
            }
            Err(error) => {
                eprintln!("Matilde: could not save note: {error}");
                false
            }
        }
    }

    /// Save every note and say whether all of them are safely on disk. Used before leaving a
    /// notes folder, where anything unsaved would be dropped with this window's state.
    pub fn flush_everything(&mut self) -> Result<(), String> {
        self.flush_active();
        self.flush_comparison();
        if let Some(comparison) = self.comparison.as_ref() {
            if comparison.has_unsaved_text() {
                return Err("Your last changes in the compared draft could not be saved.".into());
            }
        }
        self.close_comparison();
        let before = self.note_paths();
        let Some(workspace) = self.workspace.as_ref() else { return Ok(()) };
        for note in &mut self.notes {
            if note.is_dirty() {
                flush_note(workspace, note)
                    .map_err(|error| format!("Your last changes could not be saved: {error}"))?;
            }
        }
        self.notes_moved(&before, true);
        self.settle_links(true);
        Ok(())
    }

    /// Observe edits at logical time now; resets the debounce deadline when anything
    /// changed since the last observation. Returns the new deadline to arm a wake for.
    pub fn observe_edits_at(&mut self, now: f64) -> Option<f64> {
        let mut observed = false;
        // Writing on the page quiets the toolbar and puts its menus away. The review's line is
        // written inside such a menu, which has to stay.
        let on_page = self.notes.iter().any(|note| {
            note.title.text != note.observed_title || note.body.text != note.observed_body
        });
        for note in &mut self.notes {
            if note.observe_changes() {
                observed = true;
            }
        }
        let pending: Vec<(usize, String, String)> = self
            .notes
            .iter_mut()
            .enumerate()
            .filter_map(|(index, note)| {
                note.last_body_before
                    .take()
                    .map(|old| (index, old, note.body.text.clone()))
            })
            .collect();
        for (index, old, new) in pending {
            self.track_note_anchors(index, &old, &new);
        }
        crate::keep_going::advance(self);
        crate::versions::settle(self);
        let _ = self.observe_assist_changes(now);
        if observed {
            if on_page {
                self.toolbar_dimmed = true;
                self.assist_menu_open = false;
                self.more_menu_open = false;
                self.session.menu_open = false;
            }
            let due = now + AUTOSAVE_DEBOUNCE;
            self.autosave_due = Some(due);
            Some(due)
        } else {
            None
        }
    }

    /// Flush the active note once the debounce deadline has elapsed.
    pub fn flush_if_due(&mut self, now: f64) -> bool {
        if let Some(due) = self.autosave_due {
            if now >= due {
                self.autosave_due = None;
                return self.flush_active();
            }
        }
        false
    }

    /// Reload clean notes whose Markdown files changed on disk. Dirty notes keep their
    /// unsaved edits.
    pub fn check_external_changes(&mut self) -> bool {
        let Some(workspace) = self.workspace.as_ref() else {
            return false;
        };
        let now = now_seconds();
        let mut changed = false;
        let mut reloaded: Vec<(usize, String, String)> = Vec::new();
        // Each window looks after the note it has open; the lead window after the rest.
        let lead = windows::is_lead(&self.window);
        let open = (self.screen == Screen::Editor).then_some(self.active);
        for (index, note) in self.notes.iter_mut().enumerate() {
            if note.draft_id.is_empty()
                || (open != Some(index)
                    && (!lead || windows::holder(&self.window, &note.draft_id).is_some()))
            {
                continue;
            }
            let Ok(path) = workspace.url(&note.path) else {
                continue;
            };
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let mtime = meta.modified().ok();
            let len = meta.len();
            if note.disk_mtime == mtime && note.disk_len == len {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            if content == note.saved_body {
                note.disk_mtime = mtime;
                note.disk_len = len;
                continue;
            }
            if note.is_dirty() {
                // Protect unsaved local edits; local content wins on the next save.
                continue;
            }
            let old_body = note.observed_body.clone();
            note.body = body_edit_owned(content.clone());
            note.saved_body = content.clone();
            note.observed_body = content.clone();
            reloaded.push((index, old_body, content));
            note.observed_title = note.title.text.clone();
            note.observed_goal = note.goal.text.clone();
            note.disk_mtime = mtime;
            note.disk_len = len;
            if let Some(time) = mtime {
                note.edited_at = Some(unix_seconds(time));
            }
            note.edited = relative_time(note.edited_at, now);
            changed = true;
        }
        for (index, old_body, new_body) in reloaded {
            self.track_note_anchors(index, &old_body, &new_body);
            self.post_change(Change::Note(self.notes[index].draft_id.clone()));
        }
        if changed {
            self.resort_notes();
        }
        changed
    }

    /// Pick up notes and folders added, moved or removed outside this app. The same difference
    /// has to show twice in a row: another app may have written a file but not yet recorded it,
    /// and registering it in between would give the note a second identity.
    pub fn check_outside_files(&mut self) -> bool {
        if !windows::is_lead(&self.window) || self.notes.iter().any(Note::is_dirty) {
            self.outside_listing = None;
            return false;
        }
        let Some(Ok(listing)) = self.workspace.as_ref().map(Workspace::listing) else {
            self.outside_listing = None;
            return false;
        };
        let mut paths: Vec<&str> = self
            .notes
            .iter()
            .filter(|note| !note.draft_id.is_empty())
            .map(|note| note.path.as_str())
            .collect();
        paths.sort_unstable();
        let mut folders: Vec<&str> = self.folders.iter().map(String::as_str).collect();
        folders.sort_unstable();
        if listing.0 == paths && listing.1 == folders {
            self.outside_listing = None;
            return false;
        }
        if self.outside_listing.as_ref() != Some(&listing) {
            self.outside_listing = Some(listing);
            return false;
        }
        self.outside_listing = None;
        self.refresh_library();
        self.post_change(Change::Library);
        true
    }

    pub fn refresh_edited_labels(&mut self) -> bool {
        let now = now_seconds();
        let mut changed = false;
        for note in &mut self.notes {
            if note.edited_at.is_some() {
                let fresh = relative_time(note.edited_at, now);
                if fresh != note.edited {
                    note.edited = fresh;
                    changed = true;
                }
            }
        }
        changed
    }

    // MARK: Sync, sessions and exchange

    /// The workspace root and store base for the sync worker's own connection.
    pub fn workspace_store_paths(&self) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        let workspace = self.workspace.as_ref()?;
        let store_base = workspace.store().directory.parent()?.to_path_buf();
        Some((workspace.root().to_path_buf(), store_base))
    }

    /// Rebuild the notes from the workspace after the sync engine applied remote records.
    pub fn reload_from_workspace(&mut self) {
        self.close_comparison();
        self.refresh_library();
    }

    /// Read the whole workspace again. The open note stays open, with its caret and undo
    /// history when its text is unchanged.
    pub fn refresh_library(&mut self) {
        self.flush_active();
        let before = self.note_paths();
        let Some(workspace) = self.workspace.as_ref() else { return };
        self.note_links.load(workspace);
        let Ok(scan) = workspace.scan() else { return };
        let now = now_seconds();
        let active_id = self.notes.get(self.active).map(|note| note.draft_id.clone());
        let mut known: HashMap<String, Note> =
            self.notes.drain(..).map(|note| (note.draft_id.clone(), note)).collect();
        let mut notes = Vec::new();
        for draft in scan.drafts {
            let old = known.remove(&draft.id);
            let open = active_id.as_deref() == Some(draft.id.as_str());
            let id = old.as_ref().map_or(self.next_id, |note| note.id);
            match note_for_draft(id, workspace, draft, now) {
                Ok(mut note) => {
                    match old {
                        Some(old) => note.keep_editing_state(old, open && self.assist_in_use()),
                        None => self.next_id += 1,
                    }
                    notes.push(note);
                }
                Err(error) => eprintln!("Matilde: could not read note: {error}"),
            }
        }
        notes.sort_by(newest_first);
        self.notes = notes;
        self.folders = scan.folders;
        self.settle_active(active_id);
        self.notes_moved(&before, false);
    }

    /// Read one note again after another window changed, made or removed it.
    pub fn refresh_note(&mut self, draft_id: &str) {
        let Some(workspace) = self.workspace.as_ref() else { return };
        self.finished.load(workspace);
        self.note_links.load(workspace);
        let before = self.note_paths();
        let index = self.notes.iter().position(|note| note.draft_id == draft_id);
        if index.is_some_and(|index| self.notes[index].is_dirty()) {
            // Words typed here are saved first; they are newer than what was announced.
            return;
        }
        let active_id = self.notes.get(self.active).map(|note| note.draft_id.clone());
        let Ok(draft) = workspace.draft(draft_id) else { return };
        let id = index.map_or(self.next_id, |index| self.notes[index].id);
        let note = draft.and_then(|draft| note_for_draft(id, workspace, draft, now_seconds()).ok());
        let in_use = active_id.as_deref() == Some(draft_id) && self.assist_in_use();
        match (index, note) {
            (Some(index), Some(mut note)) => {
                let old = self.notes.remove(index);
                note.keep_editing_state(old, in_use);
                self.notes.push(note);
            }
            (None, Some(note)) => {
                self.next_id += 1;
                self.notes.push(note);
            }
            (Some(index), None) => {
                self.notes.remove(index);
                for note in &mut self.notes {
                    if note.parent.as_deref() == Some(draft_id) {
                        note.parent = None;
                    }
                }
            }
            (None, None) => return,
        }
        self.notes.sort_by(newest_first);
        self.settle_active(active_id);
        self.notes_moved(&before, false);
    }

    /// Point `active` at the same note after the list was rebuilt, or go Home if it is gone.
    fn settle_active(&mut self, draft_id: Option<String>) {
        let found = draft_id
            .and_then(|id| self.notes.iter().position(|note| note.draft_id == id));
        match found {
            Some(index) => self.active = index,
            None => {
                self.active = self.active.min(self.notes.len().saturating_sub(1));
                self.screen = Screen::Home;
                self.assist_bind_active();
                self.stash_bind_active();
                self.versions_bind_active();
            }
        }
    }

    /// An open card or a running request belongs to the comments in memory.
    fn assist_in_use(&self) -> bool {
        self.assist.open_margin.is_some() || self.assist.is_running()
    }

    /// The name in the Window menu and Mission Control.
    fn window_title_label(&self) -> String {
        match self.notes.get(self.active) {
            Some(note) if self.screen == Screen::Editor => note_title_label(&note.title.text),
            _ => "Matilde".into(),
        }
    }

    /// Start a focus session on the open note (word count starts at the current text). The
    /// sidebar and the comments step aside until it ends.
    pub fn start_writing_session(&mut self, tx: &mut Tx) {
        self.close_margin();
        self.flush_active();
        let Some(note) = self.notes.get(self.active) else { return };
        let words = word_count(&note.body.text);
        let id = if note.draft_id.is_empty() { format!("note-{}", note.id) } else { note.draft_id.clone() };
        let title = note_title_label(&note.title.text);
        let body = format!("body-{}", note.id);
        self.session.start(now_seconds(), &id, &title, words);
        crate::keep_going::begin(self);
        self.session.restore_sidebar = self.sidebar_open;
        self.sidebar_open = false;
        self.sidebar_focused = false;
        tx.focus(body, false);
    }

    /// Bring back what the focus session set aside, once it is over.
    fn settle_after_session(&mut self) {
        if self.session.is_active() {
            return;
        }
        self.session.menu_open = false;
        self.session.margin_revealed = false;
        if std::mem::take(&mut self.session.restore_sidebar) {
            self.sidebar_open = true;
        }
    }

    /// End the active focus session and keep it in the history when it was real writing.
    pub fn end_writing_session(&mut self, _tx: &mut Tx) {
        let now = now_seconds();
        if let Some(record) = self.session.finish(now) {
            if let Some(workspace) = self.workspace.as_ref() {
                if let Err(error) = workspace.save_writing_session(&record) {
                    eprintln!("Matilde: could not save the focus session: {error}");
                }
            }
        }
        self.settle_after_session();
    }

    /// Record the open note's word count for the running session; true when the UI changed.
    pub fn tick_writing_session(&mut self, now: f64) -> bool {
        if self.session.active.is_none() {
            return false;
        }
        let Some(note) = self.notes.get(self.active) else { return false };
        let words = word_count(&note.body.text);
        let id = if note.draft_id.is_empty() { format!("note-{}", note.id) } else { note.draft_id.clone() };
        let title = note_title_label(&note.title.text);
        if let Some(record) = self.session.tick(now, &id, &title, words) {
            if let Some(workspace) = self.workspace.as_ref() {
                let _ = workspace.save_writing_session(&record);
            }
        }
        crate::keep_going::advance(self);
        self.settle_after_session();
        true
    }

    /// Open the weekly aggregation around today.
    pub fn open_writing_week(&mut self) {
        let now = now_seconds();
        self.session.week = match self.workspace.as_ref() {
            Some(workspace) => workspace.writing_week(now, chrono::Weekday::Mon).ok(),
            None => Some(WritingWeek::containing(now, &[], chrono::Weekday::Mon)),
        };
        self.session.open_week();
    }

    /// Export the active note to bytes and a suggested file name.
    pub fn export_active(&mut self, format: ExportFormat) -> Option<(Vec<u8>, String)> {
        self.flush_active();
        let note = self.notes.get(self.active)?;
        let title = note_title_label(&note.title.text);
        let goal = note.goal.text.clone();
        let body = note.body.text.clone();
        // What the writer is going for stays between them and the review.
        let options = ExportOptions { include_title: true, include_goal: false };
        let file_name = NoteExport::file_name(&title, format);
        let (root, folder) = match self.workspace.as_ref() {
            Some(workspace) => (workspace.root().to_path_buf(), note.folder.clone()),
            None => (std::path::PathBuf::new(), String::new()),
        };
        let bytes = match format {
            ExportFormat::Markdown => {
                let (visible, _assets) = NoteExport::visible_assets(&crate::note_links::words_only(&body).0);
                NoteExport::markdown(&visible, &goal, options).into_bytes()
            }
            ExportFormat::Word => {
                let document = ExportDocument::from_note(&title, &goal, &body, options);
                let image = |reference: &str| NoteExport::image_data(reference, &root, &folder);
                exchange::docx_data(&document, PageSize::default_page(), &image, now_seconds() as i64)
            }
            ExportFormat::Pdf => {
                let document = ExportDocument::from_note(&title, &goal, &body, options);
                let image = |reference: &str| NoteExport::image_data(reference, &root, &folder);
                exchange::pdf_data(&document, PageSize::default_page(), &image)
            }
        };
        Some((bytes, file_name))
    }

    /// Import Markdown files or folders into the workspace without overwriting anything.
    pub fn import_paths(&mut self, paths: &[std::path::PathBuf]) -> Option<exchange::ImportSummary> {
        self.flush_active();
        let workspace = self.workspace.as_ref()?;
        let summary = match exchange::import_items(workspace, paths, "") {
            Ok(summary) => summary,
            Err(error) => {
                self.set_error_notice(format!("Could not import: {error}"));
                return None;
            }
        };
        self.set_notice(match summary.detail() {
            Some(detail) => format!("{} {}", summary.message(), detail),
            None => summary.message(),
        });
        let first = summary.first_draft_id.clone();
        self.reload_from_workspace();
        self.post_change(Change::Library);
        if let Some(id) = first {
            if let Some(index) = self.notes.iter().position(|note| note.draft_id == id) {
                self.open_note(index);
                self.screen = Screen::Editor;
            }
        }
        Some(summary)
    }

    /// Open the feedback dialog from the sidebar, the command palette or a shortcut.
    pub fn open_feedback(&mut self) {
        self.palette_open = false;
        self.assist_menu_open = false;
        self.more_menu_open = false;
        self.session.menu_open = false;
        self.feedback.present();
    }

    /// Re-derive the slash menu state from the active body's text and caret.
    pub fn sync_slash(&mut self) {
        let body = self.notes.get(self.active).map(|note| &note.body);
        self.slash.sync(body);
        self.sync_link_menu();
    }

    /// Make a note of this name beside the open one, without leaving the page. Gives its path.
    pub fn create_linked_note(&mut self, name: &str, folder: &str) -> Option<String> {
        let id = self.next_id;
        let name = exchange::safe_name(name);
        let note = if let Some(workspace) = self.workspace.as_ref() {
            let made = workspace.available_path(&name, folder, &std::collections::HashSet::new()).and_then(|path| {
                let stem = path.rsplit('/').next().unwrap_or(&path);
                let draft = workspace.create(stem.strip_suffix(".md").unwrap_or(stem), folder, "", "")?;
                note_for_draft(id, workspace, draft, now_seconds())
            });
            match made {
                Ok(note) => note,
                Err(error) => {
                    eprintln!("Matilde: could not create a note: {error}");
                    return None;
                }
            }
        } else {
            let mut note = Note::sample_new(id);
            note.title = TextEdit::new(name.clone());
            note.folder = folder.to_string();
            note
        };
        self.next_id = id + 1;
        let path = if note.path.is_empty() { format!("{name}.md") } else { note.path.clone() };
        let draft_id = note.draft_id.clone();
        self.notes.push(note);
        self.resort_notes();
        self.post_change(Change::Note(draft_id));
        self.count_usage(crate::usage::Counted::Created);
        Some(path)
    }

    /// Write new addresses into a note's links. The note was not edited by the writer, so its
    /// date and place in the list stay.
    pub(crate) fn write_relinked(&mut self, index: usize, edits: &[(std::ops::Range<usize>, String)]) {
        let note = &mut self.notes[index];
        let was_dirty = note.is_dirty();
        let observed = note.observed_body.clone();
        let before = note.body.text.clone();
        crate::note_links::replace_all(&mut note.body, edits);
        let after = note.body.text.clone();
        note.observed_body = after.clone();
        if observed != before {
            self.track_note_anchors(index, &observed, &before);
        }
        self.track_note_anchors(index, &before, &after);
        let note = &mut self.notes[index];
        if was_dirty || note.draft_id.is_empty() {
            return;
        }
        let Some(workspace) = self.workspace.as_ref() else { return };
        let Ok(Some(draft)) = workspace.draft(&note.draft_id) else { return };
        if workspace.save(&draft, &after).is_err() {
            return;
        }
        note.saved_body = after;
        // A moment later than before, so other apps still notice the change.
        if let (Some(modified), Ok(path)) = (note.disk_mtime, workspace.url(&note.path))
            && let Ok(file) = fs::OpenOptions::new().write(true).open(path)
        {
            let _ = file.set_modified(modified + std::time::Duration::from_millis(1));
        }
        note.refresh_disk_stamp(workspace);
        let draft_id = note.draft_id.clone();
        self.post_change(Change::Note(draft_id));
    }

    pub fn set_notice(&mut self, message: impl Into<String>) {
        self.notice = Some(Notice { message: message.into(), error: false, until: None });
    }

    pub fn set_error_notice(&mut self, message: impl Into<String>) {
        self.notice = Some(Notice { message: message.into(), error: true, until: None });
    }

    /// Start the notice's clock the first time it is seen, and take it away when time is up.
    fn expire_notice(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(notice) = self.notice.as_mut() else { return false };
        let stay = if notice.error { 7.0 } else { 3.5 };
        let until = *notice.until.get_or_insert(now + stay);
        if now >= until {
            self.notice = None;
            return true;
        }
        tx.wake_at_key(NOTICE_WAKE, until);
        false
    }

    #[allow(dead_code)]
    pub fn submit_reply(&mut self) {
        let msg = self.reply_draft.text.trim().to_string();
        if msg.is_empty() {
            return;
        }
        if let Some(note) = self.notes.get_mut(self.active) {
            if let Some(first) = note.comments.first_mut() {
                first.messages.push(("You".into(), msg));
            } else {
                note.comments.push(Comment {
                    author: "Note to self".into(),
                    is_matilde: false,
                    quote: "Draft margin".into(),
                    messages: vec![("You".into(), msg)],
                });
            }
        }
        self.reply_draft = TextEdit::new("");
    }
}

fn flush_note(workspace: &Workspace, note: &mut Note) -> Result<(), WorkspaceError> {
    if note.draft_id.is_empty() {
        note.sync_saved_to_current();
        return Ok(());
    }
    let Some(mut draft) = workspace.draft(&note.draft_id)? else {
        return Err(WorkspaceError::Message(
            "The note is no longer in the workspace database.".into(),
        ));
    };

    let body_text = note.body.text.clone();
    let goal_text = note.goal.text.clone();
    let title_text = note.title.text.trim().to_string();

    if body_text != note.saved_body {
        workspace.save(&draft, &body_text)?;
        note.saved_body = body_text;
    }

    if goal_text != note.saved_goal || draft.goal != goal_text {
        draft = workspace.goal(&draft, &goal_text)?;
        note.saved_goal = goal_text;
    }

    if title_text != note.saved_title {
        if title_text.is_empty() {
            // Like the macOS app, an empty headline keeps the existing filename.
            note.saved_title.clear();
        } else {
            match workspace.rename(&draft, &title_text) {
                Ok(renamed) => {
                    draft = renamed;
                    note.path = draft.path.clone();
                    note.saved_title = title_text;
                    if note.untitled {
                        note.untitled = false;
                        let _ =
                            workspace.set_state(&format!("untitled:{}", note.draft_id), "false");
                    }
                }
                Err(error) => {
                    eprintln!("Matilde: could not rename note: {error}");
                    // Do not overwrite existing files or retry every debounce. Until the
                    // title changes again, keep the current filename.
                    note.saved_title = title_text;
                }
            }
        }
    }

    note.sync_observed_to_current();
    let now = now_seconds();
    if let Ok(Some(updated)) = workspace.draft(&note.draft_id) {
        let folder = updated.folder();
        note.path = updated.path;
        note.folder = folder;
        note.edited_at = updated.edited_at;
    }
    note.edited = relative_time(note.edited_at, now);
    note.refresh_disk_stamp(workspace);
    Ok(())
}

fn note_for_draft(
    id: usize,
    workspace: &Workspace,
    draft: Draft,
    now: f64,
) -> Result<Note, WorkspaceError> {
    let body = workspace.read(&draft)?;
    let untitled = workspace
        .state(&format!("untitled:{}", draft.id))?
        .as_deref()
        == Some("true");
    let title = if untitled {
        String::new()
    } else {
        draft.title()
    };
    let mut note = Note::from_draft(id, draft, title, body, untitled, now);
    note.refresh_disk_stamp(workspace);
    let (private_comments, archived_comments, reviews) =
        crate::comments::load_note_comments(workspace, &note.draft_id, &note.body.text);
    note.private_comments = private_comments;
    note.archived_comments = archived_comments;
    note.reviews = reviews;
    Ok(note)
}

fn newest_first(left: &Note, right: &Note) -> std::cmp::Ordering {
    let left_time = left.edited_at.unwrap_or(0.0);
    let right_time = right.edited_at.unwrap_or(0.0);
    right_time
        .partial_cmp(&left_time)
        .unwrap_or(std::cmp::Ordering::Equal)
        .then_with(|| left.draft_id.cmp(&right.draft_id))
        .then_with(|| left.id.cmp(&right.id))
}

/// Per-frame poll hook: detects edits, debounces autosave, checks for external changes,
/// and refreshes relative timestamps. Returns true when visible state changed.
pub fn poll_state(state: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut redraw = state.apply_window_changes(now);
    state.publish_window();
    state.used_at_launch();
    let title = state.window_title_label();
    if title != state.window_title {
        tx.set_title(title.clone());
        state.window_title = title;
    }
    state.sync_slash();
    crate::place::arrive(state, tx);
    crate::ribbon::arrive(state, tx);
    crate::finished::tick(state, now, tx);
    if crate::first_page::tick(state, now, tx) {
        redraw = true;
    }
    if state.settle_links(false) | crate::note_links::tick(state, now, tx) {
        redraw = true;
    }
    if crate::assist::tick_pill(state, now, tx) {
        redraw = true;
    }
    if crate::door::tick(state, now, tx) {
        redraw = true;
    }
    if crate::paper_motion::tick(state, now, tx) {
        redraw = true;
    }
    state.versions_bind_active();
    if let Some(result) = state.feedback.poll() {
        redraw = true;
        match result {
            FeedbackResult::Sent => {
                state.feedback.finish_sent();
                state.set_notice(SENT_NOTICE);
            }
            FeedbackResult::Saved => {
                state.feedback.finish_sent();
                state.set_notice(SAVED_NOTICE);
            }
            FeedbackResult::Failed(error) => state.feedback.fail(error),
        }
    }
    if state.feedback.busy {
        tx.wake_at_key(FEEDBACK_WAKE, now + 0.12);
    }
    if state.poll_share(now, tx) {
        redraw = true;
    }
    if crate::find::refresh(state, tx) {
        redraw = true;
    }
    if crate::proof::poll(state, now, tx) {
        redraw = true;
    }
    if crate::images::poll(state, now, tx) {
        redraw = true;
    }
    if let Some(pane) = state.links.focus_after_close.take()
        && let Some(key) = pane.body_key(state)
    {
        tx.focus(key, false);
    }
    if let Some(due) = state.observe_edits_at(now) {
        tx.wake_at_key(AUTOSAVE_WAKE, due);
    }
    let _ = state.observe_assist_changes(now);
    if state.poll_assist(now) {
        redraw = true;
    }
    if state.poll_stash(now) {
        redraw = true;
    }
    crate::slip::publish_context(state);
    if state.poll_slips(now) {
        redraw = true;
    }
    if state.workspace.is_some() {
        tx.wake_at_key(SLIPS_WAKE, state.slips.next_check.max(now + 0.1));
    }
    if let Some(delay) = state.assist_wake_delay(now) {
        tx.wake_after_key(ASSIST_WAKE, delay);
    }
    if let Some(deadline) = state.stash_wake_deadline() {
        tx.wake_at_key(STASH_WAKE, deadline);
    }
    if state.expire_notice(now, tx) {
        redraw = true;
    }
    if state.workspace.is_none() {
        return redraw;
    }

    if state.flush_if_due(now) {
        redraw = true;
        state.sync.note_local_edit(now);
    }
    if let Some(due) = state.observe_comparison_edits(now) {
        tx.wake_at_key(COMPARISON_WAKE, due);
    }
    if state.flush_comparison_if_due(now) {
        redraw = true;
    }

    if now >= state.next_external_check {
        state.next_external_check = now + EXTERNAL_CHECK_INTERVAL;
        tx.wake_at_key(EXTERNAL_WAKE, state.next_external_check);
        if state.check_external_changes() {
            redraw = true;
        }
        if state.check_outside_files() {
            redraw = true;
        }
        if state.check_comparison_external() {
            redraw = true;
        }
    }
    if now >= state.next_label_refresh {
        state.next_label_refresh = now + LABEL_REFRESH_INTERVAL;
        tx.wake_at_key(LABEL_WAKE, state.next_label_refresh);
        if state.refresh_edited_labels() {
            redraw = true;
        }
    }

    // Sync: drain worker results, auto-sync, and poll while a job is in flight.
    let paths = state.workspace_store_paths();
    let account = state.sync.signed_in;
    let reload = state.sync.poll(now, &paths, windows::is_lead(&state.window));
    if state.sync.signed_in != account {
        state.post_change(Change::SyncAccount);
    }
    if reload {
        state.reload_from_workspace();
        state.post_change(Change::Library);
        redraw = true;
    }
    if state.sync.busy {
        tx.wake_at_key(SYNC_WAKE, now + 0.12);
    }

    // Focus session: tick the clock/word tally and keep a once-a-second wake armed.
    if state.session.is_active() {
        tx.wake_at_key(SESSION_WAKE, now + 1.0);
        if state.tick_writing_session(now_seconds()) {
            redraw = true;
        }
    }

    redraw
}

fn sample_note(
    id: usize,
    title: &str,
    goal: &str,
    body: &str,
    edited: &str,
    comments: Vec<Comment>,
) -> Note {
    Note {
        id,
        draft_id: String::new(),
        path: String::new(),
        folder: String::new(),
        family: String::new(),
        parent: None,
        title: TextEdit::new(title),
        goal: TextEdit::new(goal),
        body: body_edit(body),
        edited: edited.into(),
        edited_at: None,
        comments,
        private_comments: Vec::new(),
        archived_comments: Vec::new(),
        reviews: Vec::new(),
        last_body_before: None,
        saved_title: title.trim().to_string(),
        saved_goal: goal.to_string(),
        saved_body: body.to_string(),
        observed_title: title.to_string(),
        observed_goal: goal.to_string(),
        observed_body: body.to_string(),
        disk_mtime: None,
        disk_len: 0,
        untitled: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};
    use std::fs;
    use std::time::Duration;
    use tempfile::tempdir;

    #[test]
    fn relative_time_matches_matilde_format() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 29, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp() as f64;
        assert_eq!(relative_time(None, now), "");
        assert_eq!(relative_time(Some(now - 10.0), now), "Just now");
        assert_eq!(relative_time(Some(now - 300.0), now), "5m ago");
        assert_eq!(relative_time(Some(now - 7200.0), now), "2h ago");
        let yesterday = Local
            .with_ymd_and_hms(2026, 12, 28, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp() as f64;
        assert_eq!(relative_time(Some(yesterday), now), "Yesterday");
        let saturday = Local
            .with_ymd_and_hms(2026, 12, 26, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp() as f64;
        assert_eq!(relative_time(Some(saturday), now), "Saturday");
        let older = Local
            .with_ymd_and_hms(2026, 11, 20, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp() as f64;
        assert_eq!(relative_time(Some(older), now), "20 Nov");
        let last_year = Local
            .with_ymd_and_hms(2025, 12, 29, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp() as f64;
        assert_eq!(relative_time(Some(last_year), now), "29 Dec 2025");
    }

    #[test]
    fn sample_state_is_deterministic_and_never_opens_a_workspace() {
        let state = State::default();
        assert!(state.workspace.is_none());
        assert_eq!(state.notes.len(), 3);
        assert_eq!(state.notes[0].title.text, "Why I Love Berlin in November");
        assert_eq!(state.notes[0].edited, "5 minutes ago");
        assert_eq!(state.notes[1].edited, "2 hours ago");
        assert_eq!(state.notes[2].edited, "Yesterday");
        assert_eq!(state.notes[0].comments.len(), 2);
        assert!(state.notes[2].body.text.contains("Markdown"));
        assert_eq!(state.folders, vec![String::new()]);
        let other = State::default();
        assert_eq!(state.notes[0].body.text, other.notes[0].body.text);
        assert_eq!(state.notes[0].goal.text, other.notes[0].goal.text);
    }

    #[test]
    fn title_label_falls_back_when_empty() {
        assert_eq!(note_title_label("  "), "Untitled");
        assert_eq!(note_title_label("  My note  "), "My note");
    }

    #[test]
    fn exports_leave_out_what_the_writer_is_going_for() {
        let mut state = State::default();
        state.notes[0].goal = TextEdit::new("Convince a skeptic");
        let (bytes, _) = state.export_active(ExportFormat::Markdown).unwrap();
        assert!(!String::from_utf8(bytes).unwrap().contains("Convince a skeptic"));
    }

    #[test]
    fn loading_sorts_newest_first_and_flush_persists_title_goal_and_body() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let first = workspace
            .create("First", "", "Old goal", "old body")
            .unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let second = workspace.create("Second", "", "", "second body").unwrap();

        let mut state = State::loaded(workspace).unwrap();
        assert_eq!(state.notes.len(), 2);
        assert_eq!(state.notes[0].draft_id, second.id);
        let index = state
            .notes
            .iter()
            .position(|note| note.draft_id == first.id)
            .unwrap();
        state.active = index;
        state.screen = Screen::Editor;
        state.notes[index].title = TextEdit::new("Renamed note");
        state.notes[index].goal = TextEdit::new("Finish the draft");
        state.notes[index].body = TextEdit::new("fresh body");
        assert!(state.notes[index].is_dirty());

        assert!(state.flush_active());
        assert_eq!(
            fs::read_to_string(root.path().join("Renamed note.md")).unwrap(),
            "fresh body"
        );
        assert!(!root.path().join("First.md").exists());
        let index = state
            .notes
            .iter()
            .position(|note| note.draft_id == first.id)
            .unwrap();
        assert_eq!(state.notes[index].path, "Renamed note.md");
        assert!(!state.notes[index].is_dirty());
        drop(state);

        let reopened = Workspace::open(root.path(), store.path()).unwrap();
        let draft = reopened.draft(&first.id).unwrap().unwrap();
        assert_eq!(draft.path, "Renamed note.md");
        assert_eq!(draft.goal, "Finish the draft");
        let reloaded = State::loaded(reopened).unwrap();
        let note = reloaded
            .notes
            .iter()
            .find(|note| note.draft_id == first.id)
            .unwrap();
        assert_eq!(note.title.text, "Renamed note");
        assert_eq!(note.goal.text, "Finish the draft");
        assert_eq!(note.body.text, "fresh body");
    }

    #[test]
    fn debounced_autosave_and_note_switch_flush() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let first = workspace.create("First", "", "", "one").unwrap();
        let second = workspace.create("Second", "", "", "two").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        let first_index = state
            .notes
            .iter()
            .position(|note| note.draft_id == first.id)
            .unwrap();

        state.active = first_index;
        state.notes[first_index].body = TextEdit::new("debounced edit");
        let due = state.observe_edits_at(10.0).unwrap();
        assert!((due - 10.65).abs() < 1e-9);
        assert!(!state.flush_if_due(10.64));
        assert_eq!(
            fs::read_to_string(root.path().join("First.md")).unwrap(),
            "one"
        );
        assert!(state.flush_if_due(10.66));
        assert_eq!(
            fs::read_to_string(root.path().join("First.md")).unwrap(),
            "debounced edit"
        );
        let first_index = state
            .notes
            .iter()
            .position(|note| note.draft_id == first.id)
            .unwrap();
        let second_index = state
            .notes
            .iter()
            .position(|note| note.draft_id == second.id)
            .unwrap();
        state.active = first_index;

        // Continued typing resets the debounce; an unchanged poll does not.
        state.notes[first_index].body = TextEdit::new("typed again");
        let due_again = state.observe_edits_at(20.0).unwrap();
        assert!((due_again - 20.65).abs() < 1e-9);
        assert!(state.observe_edits_at(20.3).is_none());
        assert!(!state.flush_if_due(20.5));

        // Switching notes flushes synchronously without waiting for the timer.
        state.open_note(second_index);
        assert_eq!(state.active, second_index);
        assert_eq!(
            fs::read_to_string(root.path().join("First.md")).unwrap(),
            "typed again"
        );
    }

    #[test]
    fn creating_a_note_writes_unique_untitled_files_immediately() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let mut state = State::loaded(workspace).unwrap();
        assert!(state.notes.is_empty());

        assert!(state.create_note_now().is_some());
        assert_eq!(state.screen, Screen::Editor);
        assert_eq!(state.notes.len(), 1);
        assert_eq!(state.notes[0].path, "Untitled.md");
        assert_eq!(state.notes[0].title.text, "");
        assert!(state.notes[0].untitled);
        assert!(root.path().join("Untitled.md").exists());

        assert!(state.create_note_now().is_some());
        assert_eq!(state.notes.len(), 2);
        assert_eq!(state.notes[0].path, "Untitled 2.md");
        assert!(root.path().join("Untitled 2.md").exists());
    }

    #[test]
    fn external_edits_reload_clean_notes_and_protect_dirty_notes() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        workspace.create("Note", "", "", "original").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        assert_eq!(state.notes.len(), 1);
        assert_eq!(state.notes[0].body.text, "original");

        // Clean note: an external edit reloads automatically.
        std::thread::sleep(Duration::from_millis(20));
        fs::write(root.path().join("Note.md"), "changed outside").unwrap();
        assert!(state.check_external_changes());
        assert_eq!(state.notes[0].body.text, "changed outside");
        assert!(!state.notes[0].is_dirty());
        assert!(!state.check_external_changes());

        // Dirty note: unsaved local writing is protected from an external edit.
        state.notes[0].body = TextEdit::new("local unsaved");
        std::thread::sleep(Duration::from_millis(20));
        fs::write(root.path().join("Note.md"), "another external edit").unwrap();
        assert!(!state.check_external_changes());
        assert_eq!(state.notes[0].body.text, "local unsaved");

        // The local flush wins and settles the disk stamp.
        assert!(state.flush_active());
        assert_eq!(
            fs::read_to_string(root.path().join("Note.md")).unwrap(),
            "local unsaved"
        );
        assert!(!state.check_external_changes());
        assert!(!state.notes[0].is_dirty());
    }
    #[test]
    fn files_added_and_removed_outside_appear_after_a_steady_check() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        workspace.create("Note", "", "", "original").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        assert!(!state.check_outside_files());
        let note_id = state.notes[0].draft_id.clone();

        fs::create_dir(root.path().join("Essays")).unwrap();
        fs::write(root.path().join("Essays/Berlin.md"), "A city").unwrap();
        assert!(!state.check_outside_files(), "a first sighting only waits");
        assert_eq!(state.notes.len(), 1);
        assert!(state.check_outside_files());
        assert_eq!(state.notes.len(), 2);
        assert!(state.folders.iter().any(|folder| folder == "Essays"));
        assert_eq!(state.notes[state.active].draft_id, note_id, "the open note stays open");
        assert!(!state.check_outside_files());

        // Unsaved words come first; the folder is looked at again once they are saved.
        fs::remove_file(root.path().join("Essays/Berlin.md")).unwrap();
        state.notes[state.active].body = TextEdit::new("unsaved words");
        assert!(!state.check_outside_files());
        assert!(!state.check_outside_files());
        assert_eq!(state.notes[state.active].body.text, "unsaved words");
        assert!(state.flush_active());
        assert!(!state.check_outside_files());
        assert!(state.check_outside_files());
        assert_eq!(state.notes.len(), 1);
        assert_eq!(state.notes[0].draft_id, note_id);
        assert!(!state.check_outside_files());
    }

    #[test]
    fn folders_branching_and_moves_work_through_state() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        workspace.create_folder("Essays", "").unwrap();
        let note = workspace.create("Draft", "", "Goal", "body").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        assert_eq!(state.notes.len(), 1);
        assert_eq!(state.families_in_folder("").len(), 1);
        assert!(!state.sidebar_focused);

        // Branching opens the new sibling while the sidebar keeps one family row.
        let branch_runtime = state.branch_active().unwrap();
        let branch_draft = state.notes[state.active].draft_id.clone();
        assert_eq!(state.notes[state.active].id, branch_runtime);
        assert_eq!(state.notes.len(), 2);
        assert_eq!(state.family_indices(&note.family).len(), 2);
        let rows = state.families_in_folder("");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, 2);
        assert!(root.path().join("Draft — Alternative 1.md").exists());
        assert_eq!(
            state.notes[state.active].parent.as_deref(),
            Some(note.id.as_str())
        );

        // Moving the family row moves every branch in that folder, keeping IDs.
        assert!(state.move_active_to_folder("Essays"));
        for item in &state.notes {
            assert!(item.path.starts_with("Essays/"));
            assert_eq!(item.folder, "Essays");
        }
        assert_eq!(state.families_in_folder("Essays").len(), 1);

        // Folder expansion is session-only, and creating in a folder lands there.
        state.toggle_folder("Essays");
        assert!(state.is_folder_collapsed("Essays"));
        state.toggle_folder("Essays");
        assert!(!state.is_folder_collapsed("Essays"));
        let created = state.create_note_in("Essays").unwrap();
        assert_eq!(state.notes[state.active].id, created);
        assert_eq!(state.notes[state.active].path, "Essays/Untitled.md");

        // The original draft is still addressable by its stable workspace ID.
        let original_index = state
            .notes
            .iter()
            .position(|item| item.draft_id == note.id)
            .unwrap();
        let branch_index = state
            .notes
            .iter()
            .position(|item| item.draft_id == branch_draft)
            .unwrap();
        assert_eq!(
            state.notes[original_index].family,
            state.notes[branch_index].family
        );
    }

    #[test]
    fn sidebar_context_actions_target_any_note_without_losing_active() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        std::fs::create_dir(root.path().join("Archive")).unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let first = workspace.create("First", "", "", "hello").unwrap();
        let _second = workspace.create("Second", "", "", "").unwrap();

        let mut state = State::loaded(workspace).unwrap();
        // Focus First as active, then act on the empty Second note via index.
        let first_idx = state
            .notes
            .iter()
            .position(|n| n.draft_id == first.id)
            .unwrap();
        state.open_note(first_idx);
        let second_idx = state
            .notes
            .iter()
            .position(|n| n.draft_id != first.id)
            .unwrap();

        state.sidebar_context_menu = Some(SidebarContextMenu {
            note_index: second_idx,
            x: 120.0,
            y: 180.0,
        });
        assert!(state.move_note_to_folder(second_idx, "Archive"));
        assert_eq!(state.notes[second_idx].folder, "Archive");
        assert!(state.sidebar_context_menu.is_none());
        assert_eq!(state.notes[state.active].draft_id, first.id);

        // Branching an inactive note creates a branch and opens it.
        let branched_id = state.branch_note(second_idx).unwrap();
        assert_eq!(state.notes[state.active].id, branched_id);
        assert_eq!(state.notes[state.active].folder, "Archive");
    }
}
