//! Device-local preferences shared by every window: appearance, writing typography, spell
//! checking and the chosen notes folder. Stored once beside the per-workspace store folders
//! (rune-preferences.json), never inside the workspace, so the Markdown folder stays portable
//! and the Mac app's own defaults stay untouched.
//!
//! Reading is tolerant: a missing file, missing fields, unknown fields or a bad value fall back
//! to the calm defaults instead of blocking launch. Writing is atomic.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::model::State;
use crate::windows::Change;

pub const PREFERENCES_FILE: &str = "rune-preferences.json";

pub const DEFAULT_TEXT_SIZE: f32 = 19.0;
pub const DEFAULT_LINE_SPACING: f32 = 9.0;
pub const DEFAULT_SPELLCHECK: bool = true;
pub const TEXT_SIZE_RANGE: (f32, f32) = (16.0, 26.0);
pub const LINE_SPACING_RANGE: (f32, f32) = (2.0, 12.0);

/// Label sizes at the default 19-point writing size, scaled together with it.
const TITLE_SIZE: f32 = 31.0;
const TITLE_LINE_HEIGHT: f32 = 38.0;
const GOAL_SIZE: f32 = 15.5;
const GOAL_LINE_HEIGHT: f32 = 22.0;
const BODY_LINE_HEIGHT: f32 = 28.0;
const COMPARISON_BODY_SIZE: f32 = 18.0;
const COMPARISON_LINE_HEIGHT: f32 = 27.0;
const COMPARISON_TITLE_SIZE: f32 = 26.0;
const COMPARISON_TITLE_LINE_HEIGHT: f32 = 32.0;
const COMPARISON_GOAL_SIZE: f32 = 14.5;
const COMPARISON_GOAL_LINE_HEIGHT: f32 = 21.0;

/// Light, dark, or following the system paper. Stored as system / light / dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" => Appearance::Light,
            "dark" => Appearance::Dark,
            _ => Appearance::System,
        }
    }

    /// The session theme override used by the view: None follows the system.
    pub fn theme_override(self) -> Option<bool> {
        match self {
            Appearance::System => None,
            Appearance::Light => Some(false),
            Appearance::Dark => Some(true),
        }
    }

}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    pub appearance: Appearance,
    pub text_size: f32,
    pub line_spacing: f32,
    pub spellcheck: bool,
    /// During a focus session, soften every paragraph but the one being written.
    pub soften_paragraphs: bool,
    /// The global shortcut that drops a slip of paper over other apps.
    pub slip_shortcut: bool,
    /// Who reads a note back: a natural voice, used once it is downloaded, or the Mac's own.
    pub reading_voice: String,
    /// The chosen notes folder, resolved when it was picked or first opened.
    pub workspace: Option<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            text_size: DEFAULT_TEXT_SIZE,
            line_spacing: DEFAULT_LINE_SPACING,
            spellcheck: DEFAULT_SPELLCHECK,
            soften_paragraphs: false,
            slip_shortcut: true,
            reading_voice: crate::voice::DEFAULT_VOICE.to_string(),
            workspace: None,
        }
    }
}

impl Preferences {
    /// Clamp out-of-range or non-finite values so every window can rely on them.
    pub fn sanitized(mut self) -> Self {
        self.text_size = clamp_step(self.text_size, TEXT_SIZE_RANGE, DEFAULT_TEXT_SIZE);
        self.line_spacing = clamp_step(self.line_spacing, LINE_SPACING_RANGE, DEFAULT_LINE_SPACING);
        if self.workspace.as_deref().is_some_and(|path| path.trim().is_empty()) {
            self.workspace = None;
        }
        self
    }

    /// Tolerant parse: missing or unknown fields keep their default, and a wrong type for one
    /// field never discards the rest of the file.
    pub fn from_json(bytes: &[u8]) -> Self {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return Self::default();
        };
        let Some(object) = value.as_object() else {
            return Self::default();
        };
        let mut prefs = Self::default();
        if let Some(appearance) = object.get("appearance").and_then(|value| value.as_str()) {
            prefs.appearance = Appearance::parse(appearance);
        }
        let number = |camel: &str, snake: &str| {
            object
                .get(camel)
                .or_else(|| object.get(snake))
                .and_then(|value| value.as_f64())
                .map(|value| value as f32)
        };
        if let Some(text_size) = number("textSize", "text_size") {
            prefs.text_size = text_size;
        }
        if let Some(line_spacing) = number("lineSpacing", "line_spacing") {
            prefs.line_spacing = line_spacing;
        }
        if let Some(spellcheck) = object
            .get("spellcheck")
            .or_else(|| object.get("spellCheck"))
            .and_then(|value| value.as_bool())
        {
            prefs.spellcheck = spellcheck;
        }
        if let Some(soften) = object.get("softenParagraphs").and_then(|value| value.as_bool()) {
            prefs.soften_paragraphs = soften;
        }
        if let Some(slip) = object.get("slipShortcut").and_then(|value| value.as_bool()) {
            prefs.slip_shortcut = slip;
        }
        if let Some(voice) = object.get("readingVoice").and_then(|value| value.as_str()) {
            prefs.reading_voice = crate::voice::sanitized(voice);
        }
        if let Some(workspace) = object.get("workspace").and_then(|value| value.as_str()) {
            if !workspace.trim().is_empty() {
                prefs.workspace = Some(workspace.to_string());
            }
        }
        prefs.sanitized()
    }

    pub fn to_json(&self) -> String {
        let mut bytes = serde_json::to_vec_pretty(self).unwrap_or_else(|_| b"{}".to_vec());
        bytes.push(b'\n');
        String::from_utf8(bytes).unwrap_or_else(|_| "{}".into())
    }

    pub fn load(path: &Path) -> Self {
        fs::read(path)
            .map(|bytes| Self::from_json(&bytes))
            .unwrap_or_default()
    }

    /// Atomic write beside the per-workspace store folders.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(PREFERENCES_FILE);
        let temporary = path.with_file_name(format!(".{name}.tmp-{}", uuid::Uuid::new_v4()));
        if let Err(error) = fs::write(&temporary, self.to_json().as_bytes()) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        if let Err(error) = fs::rename(&temporary, path) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        Ok(())
    }

    // ---- Typography -------------------------------------------------------

    /// Scale factor for every piece of writing: 1.0 at the default 19-point size.
    pub fn scale(&self) -> f32 {
        self.text_size / DEFAULT_TEXT_SIZE
    }

    /// A base line height at the default 19-point size, scaled by text size and stretched by the
    /// line spacing preference (which adds or removes points around the default 9).
    pub fn leading(&self, base_line_height: f32) -> f32 {
        let adjusted = base_line_height + (self.line_spacing - DEFAULT_LINE_SPACING);
        (adjusted.max(self.text_size * 0.9)) * self.scale()
    }

    pub fn title_size(&self) -> f32 {
        TITLE_SIZE * self.scale()
    }

    pub fn title_leading(&self) -> f32 {
        self.leading(TITLE_LINE_HEIGHT)
    }

    pub fn goal_size(&self) -> f32 {
        GOAL_SIZE * self.scale()
    }

    pub fn goal_leading(&self) -> f32 {
        self.leading(GOAL_LINE_HEIGHT)
    }

    pub fn body_size(&self) -> f32 {
        self.text_size
    }

    pub fn body_leading(&self) -> f32 {
        self.leading(BODY_LINE_HEIGHT)
    }

    pub fn comparison_body_size(&self) -> f32 {
        COMPARISON_BODY_SIZE * self.scale()
    }

    pub fn comparison_body_leading(&self) -> f32 {
        self.leading(COMPARISON_LINE_HEIGHT)
    }

    pub fn comparison_title_size(&self) -> f32 {
        COMPARISON_TITLE_SIZE * self.scale()
    }

    pub fn comparison_title_leading(&self) -> f32 {
        self.leading(COMPARISON_TITLE_LINE_HEIGHT)
    }

    pub fn comparison_goal_size(&self) -> f32 {
        COMPARISON_GOAL_SIZE * self.scale()
    }

    pub fn comparison_goal_leading(&self) -> f32 {
        self.leading(COMPARISON_GOAL_LINE_HEIGHT)
    }
}

fn clamp_step(value: f32, range: (f32, f32), default: f32) -> f32 {
    if !value.is_finite() {
        return default;
    }
    value.round().clamp(range.0, range.1)
}

/// A short, readable folder label: the home folder becomes ~, deeper folders keep their tail.
pub fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) {
        let home = PathBuf::from(home);
        if let Ok(rest) = path.strip_prefix(&home) {
            if rest.as_os_str().is_empty() {
                return "~".into();
            }
            return format!("~/{}", rest.to_string_lossy());
        }
    }
    raw.into_owned()
}

/// The device-local preferences file beside the per-workspace store folders.
pub fn default_path() -> PathBuf {
    crate::workspace::default_store_base().join(PREFERENCES_FILE)
}

/// A MATILDE_WORKSPACE override, when set, always wins over the saved folder.
pub fn env_workspace_override() -> Option<PathBuf> {
    std::env::var_os("MATILDE_WORKSPACE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Which folder launch should open: an explicit MATILDE_WORKSPACE, the saved notes folder,
/// the default ~/Documents/Matilde when it already exists, or an existing Matilde workspace
/// recorded in the store. None means this is a first launch, so the welcome screen is shown.
pub fn startup_workspace(
    env_workspace: Option<&std::ffi::OsStr>,
    saved_workspace: Option<&str>,
    home: Option<&Path>,
    store_base: &Path,
) -> Option<PathBuf> {
    if let Some(path) = env_workspace.filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    if let Some(path) = saved_workspace.filter(|value| !value.trim().is_empty()) {
        let path = PathBuf::from(path);
        if path.is_dir() {
            return Some(path);
        }
    }
    let default = home
        .unwrap_or_else(|| Path::new("."))
        .join("Documents")
        .join("Matilde");
    if default.is_dir() {
        return Some(default);
    }
    existing_store_workspace(store_base)
}

/// A workspace folder Matilde already recorded in the store (for example chosen in the macOS
/// app before Rune existed), so its owner never sees the first-launch screen.
fn existing_store_workspace(store_base: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(store_base).ok()?;
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let directory = entry.path();
        if !directory.is_dir() {
            continue;
        }
        let Ok(bytes) = fs::read(directory.join(crate::workspace::STORE_RECORD)) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        let Some(root) = value.get("root").and_then(|value| value.as_str()) else {
            continue;
        };
        let root = PathBuf::from(root);
        if !root.is_dir() {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(latest, _)| modified > *latest) {
            best = Some((modified, root));
        }
    }
    best.map(|(_, root)| root)
}

impl State {
    /// The workspace store base for this session: the folder holding this window's preferences
    /// file (and, in production, the per-workspace store folders).
    pub fn store_base(&self) -> PathBuf {
        self.prefs_path
            .as_ref()
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(crate::workspace::default_store_base)
    }

    /// Adopt loaded preferences: typography, spelling and appearance apply to this window.
    pub fn set_prefs(&mut self, prefs: Preferences) {
        self.prefs = prefs.sanitized();
        self.theme_override = self.prefs.appearance.theme_override();
        self.spellcheck = self.prefs.spellcheck;
    }

    /// Persist the current preferences, when this session has a preference file (tests and
    /// headless samples have none and never touch the real store).
    pub fn save_prefs(&self) {
        let Some(path) = self.prefs_path.as_ref() else {
            return;
        };
        if let Err(error) = self.prefs.save(path) {
            eprintln!("Matilde: could not save preferences: {error}");
        }
    }

    /// Change appearance everywhere and keep it for the next launch.
    pub fn set_appearance(&mut self, appearance: Appearance) {
        if self.prefs.appearance == appearance && self.theme_override == appearance.theme_override() {
            return;
        }
        self.prefs.appearance = appearance;
        self.theme_override = appearance.theme_override();
        self.save_prefs();
        self.post_change(Change::Preferences(self.prefs.clone()));
    }

    /// Keep the choice for the next focus session, in every window.
    pub fn toggle_soften_paragraphs(&mut self) {
        self.prefs.soften_paragraphs = !self.prefs.soften_paragraphs;
        self.save_prefs();
        self.post_change(Change::Preferences(self.prefs.clone()));
    }

    /// Flip between light and dark paper from a view that knows the currently drawn theme.
    pub fn toggle_appearance(&mut self, dark_now: bool) {
        self.set_appearance(if dark_now { Appearance::Light } else { Appearance::Dark });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use tempfile::tempdir;

    #[test]
    fn missing_file_gives_calm_defaults() {
        let prefs = Preferences::load(Path::new("/nonexistent/matilde/rune-preferences.json"));
        assert_eq!(prefs, Preferences::default());
        assert_eq!(prefs.text_size, 19.0);
        assert_eq!(prefs.line_spacing, 9.0);
        assert!(prefs.spellcheck);
        assert!(!prefs.soften_paragraphs);
        assert_eq!(prefs.appearance, Appearance::System);
        assert_eq!(prefs.workspace, None);
    }

    #[test]
    fn unknown_fields_and_bad_values_keep_the_rest() {
        let prefs = Preferences::from_json(
            br#"{"appearance":"sepia","textSize":"big","lineSpacing":12,"spellcheck":false,"workspace":"/tmp/notes","future":1}"#,
        );
        assert_eq!(prefs.appearance, Appearance::System);
        assert_eq!(prefs.text_size, 19.0);
        assert_eq!(prefs.line_spacing, 12.0);
        assert!(!prefs.spellcheck);
        assert_eq!(prefs.workspace.as_deref(), Some("/tmp/notes"));
    }

    #[test]
    fn out_of_range_values_are_clamped_and_round_trip() {
        let prefs = Preferences {
            appearance: Appearance::Dark,
            text_size: 99.0,
            line_spacing: 0.0,
            spellcheck: false,
            soften_paragraphs: true,
            slip_shortcut: false,
            reading_voice: "george".into(),
            workspace: Some("/tmp/notes".into()),
        }
        .sanitized();
        assert_eq!(prefs.text_size, 26.0);
        assert_eq!(prefs.line_spacing, 2.0);

        let dir = tempdir().unwrap();
        let path = dir.path().join("nested").join(PREFERENCES_FILE);
        prefs.save(&path).unwrap();
        let loaded = Preferences::load(&path);
        assert_eq!(loaded, prefs);
        assert_eq!(loaded.appearance, Appearance::Dark);
        assert!(!loaded.slip_shortcut);
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn typography_scales_proportionally_with_text_size_and_spacing() {
        let defaults = Preferences::default();
        assert_eq!(defaults.scale(), 1.0);
        assert_eq!(defaults.title_size(), 31.0);
        assert_eq!(defaults.title_leading(), 38.0);
        assert_eq!(defaults.body_size(), 19.0);
        assert_eq!(defaults.body_leading(), 28.0);
        assert_eq!(defaults.comparison_body_leading(), 27.0);

        let larger = Preferences { text_size: 26.0, line_spacing: 12.0, ..Preferences::default() };
        assert!(larger.title_size() > defaults.title_size());
        assert!(larger.body_leading() > defaults.body_leading());
        assert!(larger.comparison_body_leading() > defaults.comparison_body_leading());
        let ratio = larger.title_size() / larger.body_size();
        assert!((ratio - 31.0 / 19.0).abs() < 1e-4);
    }

    #[test]
    fn appearance_maps_to_the_session_theme() {
        assert_eq!(Appearance::System.theme_override(), None);
        assert_eq!(Appearance::Light.theme_override(), Some(false));
        assert_eq!(Appearance::Dark.theme_override(), Some(true));
    }

    #[test]
    fn existing_users_skip_the_welcome_screen() {
        let home = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = home.path().join("Documents").join("Matilde");
        fs::create_dir_all(&workspace).unwrap();

        let env = OsStr::new("/tmp/env-notes");
        assert_eq!(
            startup_workspace(Some(env), Some("/tmp/saved"), Some(home.path()), store.path()),
            Some(PathBuf::from("/tmp/env-notes"))
        );
        assert_eq!(
            startup_workspace(None, Some("/tmp/missing"), Some(home.path()), store.path()),
            Some(workspace.clone())
        );
        assert_eq!(
            startup_workspace(None, Some(workspace.to_str().unwrap()), Some(home.path()), store.path()),
            Some(workspace.clone())
        );

        // No default folder, but a store record still points at an existing workspace.
        fs::remove_dir_all(&workspace).unwrap();
        let recorded = tempdir().unwrap();
        let id = store.path().join("ABC");
        fs::create_dir_all(&id).unwrap();
        fs::write(id.join(crate::workspace::STORE_RECORD), format!("{{\"root\":\"{}\"}}", recorded.path().display())).unwrap();
        assert_eq!(
            startup_workspace(None, None, Some(home.path()), store.path()),
            Some(recorded.path().to_path_buf())
        );

        // A truly fresh machine has no workspace yet.
        let fresh = tempdir().unwrap();
        assert_eq!(startup_workspace(None, None, Some(home.path()), fresh.path()), None);
    }
}
