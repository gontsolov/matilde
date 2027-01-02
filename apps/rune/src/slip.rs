//! Slip of paper: a small sheet that lands over whatever you are doing, so a thought can be
//! jotted down and tucked away without opening Matilde.
//!
//! Slips belong to no note. They live as loose Markdown files in `.matilde/slips/` inside the
//! workspace (`<timestamp-id>.md`), are never synced, and show up in the Stash panel and on
//! Home until they are put to use or thrown away.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use rune::live::Binding;
use rune::{
    App, AppHandle, Color, Curve, Cursor, Cx, Easing, El, Icon, Key, KeyEvent, ShortcutId, TextEdit,
    Transition, Tx, WindowHandle, WindowOptions, WindowSpec, col, el, icon, row, text, text_input,
};
use uuid::Uuid;

use crate::icons;
use crate::model::State;
use crate::prefs::Preferences;
use crate::shaders;
use crate::theme::{BUTTON_MOTION, Paper, serif, ui_font};
use crate::windows::Change;
use crate::workspace::{Result, Workspace, message, now_seconds, write_atomic};

/// The slip window: a 320 × 230 pt sheet plus transparent room for its soft contact shadow.
pub const WINDOW_W: f32 = 368.0;
pub const WINDOW_H: f32 = 278.0;
pub const SHEET_W: f32 = 320.0;
pub const SHEET_H: f32 = 230.0;
/// Transparent room around the sheet for the shadow and the slight tilt.
const SLIP_MARGIN: f32 = 24.0;
/// Resting tilt of the sheet, about -1.5 degrees: a real slip laid down by hand.
pub const SHEET_TILT: f32 = -0.0262;
/// How long typing is debounced before the slip is written to disk.
pub const SLIP_DEBOUNCE: f64 = 0.4;
/// How long the sheet's tuck-away motion gets before its window hides.
const TUCK_MS: f64 = 0.12;
/// How long the sheet takes to land, and to leave. Short, so it is there as the keys come up.
const ENTER: f32 = 0.11;
const LEAVE: f32 = 0.09;

pub const PLACEHOLDER: &str = "Jot it down…";
/// The global shortcut. Every Space chord may already belong to macOS (Spotlight, Finder search,
/// input sources), which takes the key without telling us it is in use, so this one is a letter.
pub const SHORTCUT_ACCEL: &str = "ctrl+alt+n";
pub const SHORTCUT_LABEL: &str = if cfg!(target_os = "macos") { "⌃⌥N" } else { "Ctrl+Alt+N" };

const SLIP_WAKE: rune::WakeKey = rune::WakeKey::new(1);
const SLIP_CLOSE_WAKE: rune::WakeKey = rune::WakeKey::new(2);
const SLIPS_CHECK_INTERVAL: f64 = 1.0;

pub static SLIP_ICON: Icon = Icon::svg(
    "note",
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M13 20l7 -7" /><path d="M13 20v-6a1 1 0 0 1 1 -1h6v6a1 1 0 0 1 -1 1h-6" /><path d="M19 13l-6 -6" /><path d="M6 20a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2h8l4 4v2" /></svg>"##,
);

static TRASH_ICON: Icon = Icon::svg(
    "trash",
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7l16 0" /><path d="M10 11l0 6" /><path d="M14 11l0 6" /><path d="M5 7l1 12a2 2 0 0 0 2 2h8a2 2 0 0 0 2 -2l1 -12" /><path d="M9 7v-3a1 1 0 0 1 1 -1h4a1 1 0 0 1 1 1v3" /></svg>"##,
);

// ---------------------------------------------------------------------------
// Storage: loose slips in `.matilde/slips/<timestamp-id>.md`
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlipEntry {
    pub name: String,
    pub text: String,
}

impl SlipEntry {
    /// A single quiet line for Home's tiny slips.
    pub fn excerpt(&self, max_chars: usize) -> String {
        let joined = self
            .text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let mut out = String::new();
        for word in joined.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
            if out.chars().count() >= max_chars {
                break;
            }
        }
        out
    }
}

/// Whether a name is one of our loose slip files: plain ASCII, no paths, `.md` suffix.
pub fn valid_slip_name(name: &str) -> bool {
    name.len() > 3
        && name.ends_with(".md")
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
}

/// The slips folder inside `.matilde`, refusing symbolic links on the way.
pub fn slips_directory(root: &Path) -> Result<PathBuf> {
    let mut url = root.to_path_buf();
    for component in [".matilde", "slips"] {
        url.push(component);
        if let Ok(metadata) = fs::symlink_metadata(&url)
            && metadata.file_type().is_symlink()
        {
            return Err(message("Slip storage cannot contain symbolic links."));
        }
    }
    Ok(url)
}

pub fn slip_path(root: &Path, name: &str) -> Result<PathBuf> {
    if !valid_slip_name(name) {
        return Err(message("Invalid slip name."));
    }
    let url = slips_directory(root)?.join(name);
    if let Ok(metadata) = fs::symlink_metadata(&url)
        && metadata.file_type().is_symlink()
    {
        return Err(message("A slip cannot be a symbolic link."));
    }
    Ok(url)
}

/// Every loose slip, newest first. Unreadable or empty files are skipped rather than
/// blocking the list.
pub fn read_slips(root: &Path) -> Result<Vec<SlipEntry>> {
    let directory = slips_directory(root)?;
    let Ok(entries) = fs::read_dir(&directory) else {
        return Ok(Vec::new());
    };
    let mut slips = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !valid_slip_name(&name) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            continue;
        }
        if let Ok(text) = fs::read_to_string(entry.path())
            && !text.trim().is_empty()
        {
            slips.push(SlipEntry { name, text });
        }
    }
    slips.sort_by(|left, right| right.name.cmp(&left.name));
    Ok(slips)
}

pub fn save_slip(root: &Path, name: &str, text: &str) -> Result<()> {
    let url = slip_path(root, name)?;
    if let Some(parent) = url.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomic(&url, text.as_bytes())
}

/// Remove a slip whose words now live in a note.
pub fn remove_slip(root: &Path, name: &str) -> Result<()> {
    let url = slip_path(root, name)?;
    match fs::remove_file(&url) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Throw a slip away through the platform's Trash, like a removed note.
pub fn trash_slip(root: &Path, name: &str) -> Result<()> {
    trash_slip_with(root, name, crate::trash::native_trash_move)
}

pub fn trash_slip_with<F>(root: &Path, name: &str, move_file: F) -> Result<()>
where
    F: FnOnce(&Path) -> Result<()>,
{
    let url = slip_path(root, name)?;
    if fs::symlink_metadata(&url).is_err() {
        return Ok(());
    }
    move_file(&url)
}

#[allow(dead_code)]
impl Workspace {
    pub fn slips_directory(&self) -> Result<PathBuf> {
        slips_directory(&self.root)
    }

    pub fn slip_url(&self, name: &str) -> Result<PathBuf> {
        slip_path(&self.root, name)
    }

    pub fn read_slips(&self) -> Result<Vec<SlipEntry>> {
        read_slips(&self.root)
    }

    pub fn save_slip(&self, name: &str, text: &str) -> Result<()> {
        save_slip(&self.root, name, text)
    }

    pub fn remove_slip(&self, name: &str) -> Result<()> {
        remove_slip(&self.root, name)
    }

    pub fn trash_slip(&self, name: &str) -> Result<()> {
        trash_slip(&self.root, name)
    }

    pub fn trash_slip_with<F>(&self, name: &str, move_file: F) -> Result<()>
    where
        F: FnOnce(&Path) -> Result<()>,
    {
        trash_slip_with(&self.root, name, move_file)
    }
}

/// A fresh slip name: `20261229-224501-a3f9.md`.
pub fn new_slip_name() -> String {
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    let id = Uuid::new_v4().simple().to_string();
    format!("{stamp}-{}.md", &id[..4])
}

// ---------------------------------------------------------------------------
// Context & live slip window registry
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Context {
    pub root: Option<PathBuf>,
    pub theme_override: Option<bool>,
    pub spellcheck: bool,
}

impl Context {
    pub fn from_state(state: &State) -> Self {
        Self {
            root: state.workspace.as_ref().map(|workspace| workspace.root().to_path_buf()),
            theme_override: state.theme_override,
            spellcheck: state.spellcheck,
        }
    }
}

struct Live {
    app: AppHandle<SlipState>,
    window: Option<WindowHandle>,
}

thread_local! {
    static CONTEXT: RefCell<Context> = RefCell::new(Context::default());
    static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
    static SHORTCUT_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Remember where the open Matilde windows are writing, for the slip window's shortcut path.
pub fn publish_context(state: &State) {
    CONTEXT.with(|cell| {
        let mut current = cell.borrow_mut();
        let root = state.workspace.as_ref().map(|workspace| workspace.root());
        if current.root.as_deref() != root
            || current.theme_override != state.theme_override
            || current.spellcheck != state.spellcheck
        {
            *current = Context {
                root: root.map(Path::to_path_buf),
                theme_override: state.theme_override,
                spellcheck: state.spellcheck,
            };
        }
    });
}

fn context_now() -> Context {
    let hint = CONTEXT.with(|cell| cell.borrow().clone());
    if hint.root.is_some() {
        return hint;
    }
    let prefs = Preferences::load(&crate::prefs::default_path());
    let store_base = crate::workspace::default_store_base();
    let home = crate::platform::home_dir();
    let env_workspace = crate::prefs::env_workspace_override();
    let root = crate::prefs::startup_workspace(
        env_workspace.as_deref().map(|path| path.as_os_str()),
        prefs.workspace.as_deref(),
        home.as_deref(),
        &store_base,
    );
    Context {
        root,
        theme_override: prefs.appearance.theme_override(),
        spellcheck: prefs.spellcheck,
    }
}

/// The shortcut that could not be registered, when the system refused it.
pub fn shortcut_error() -> Option<String> {
    SHORTCUT_ERROR.with(|error| error.borrow().clone())
}

/// Tell the slip window that Matilde's preferences changed (the shortcut can be switched off).
pub fn shortcut_changed(prefs: &Preferences) {
    let enabled = prefs.slip_shortcut;
    let app = LIVE.with(|live| live.borrow().as_ref().map(|live| live.app.clone()));
    if let Some(app) = app {
        app.update(move |slip, _tx| {
            slip.want_shortcut = enabled;
            slip.sync_shortcut();
        });
    }
}

/// Open a fresh slip from a window that is already open (the command palette).
pub fn open_new(state: &State) -> std::result::Result<(), &'static str> {
    let context = Context::from_state(state);
    if context.root.is_none() {
        return Err("Choose a notes folder before making a slip.");
    }
    open_with(context)
}

fn open_with(context: Context) -> std::result::Result<(), &'static str> {
    let app = LIVE.with(|live| live.borrow().as_ref().map(|live| live.app.clone()));
    let Some(app) = app else {
        return Err("The slip is not available.");
    };
    app.update(move |slip, tx| slip.present(context, tx));
    Ok(())
}

/// When the last Matilde window closes, let the hidden slip window close too so the app ends
/// the way it always did instead of lingering for the shortcut alone.
pub fn main_window_closed(closing: &str) {
    if !crate::windows::other_handles(closing).is_empty() {
        return;
    }
    let app = LIVE.with(|live| live.borrow().as_ref().map(|live| live.app.clone()));
    if let Some(app) = app {
        app.update(|slip, tx| {
            slip.flush();
            tx.close_window();
        });
    }
}

/// The live slip window, opened once beside the first Matilde window. Not called by headless
/// scenes or tests, which draw the slip inside their own window.
pub fn install_live() {
    let prefs = Preferences::load(&crate::prefs::default_path());
    let want_shortcut = prefs.slip_shortcut;
    let spec = rune::AppSpec::<SlipState> {
        poll: Some(slip_poll),
        on_key: Some(slip_key),
        ..rune::AppSpec::new("Slip", (WINDOW_W, WINDOW_H), || SlipState::new(None, false), window_view)
    };
    let app = App::new(spec)
        .keep_running()
        .on_focus(slip_focus)
        .on_close(|slip: &mut SlipState, _tx: &mut Tx| {
            slip.flush();
        })
        .on_quit(|slip: &mut SlipState, _tx: &mut Tx| {
            slip.flush();
        });
    let handle = app.handle();
    let ready = handle.clone();
    let app = app.on_ready(move |window: &WindowHandle| {
        let window = window.clone();
        LIVE.with(|live| {
            if let Some(live) = live.borrow_mut().as_mut() {
                live.window = Some(window.clone());
            }
        });
        let handle = ready.clone();
        handle.update(move |slip, _tx| {
            slip.shortcut_synced = true;
            slip.sync_shortcut();
        });
    });
    let init_handle = handle.clone();
    let app = app.init(move || SlipState::new(Some(init_handle.clone()), want_shortcut));
    let options = if cfg!(target_os = "macos") {
        // A launcher panel takes keys without activating Matilde, lands on the active Space and
        // never becomes the frontmost window. AppKit's own window shadow is switched off because
        // the sheet draws its own soft contact shadow inside the transparent margin.
        WindowOptions::launcher_panel()
            .always_on_top(true)
            .macos(|mac| mac.shadow(false))
    } else {
        WindowOptions::default()
            .visible(false)
            .borderless(true)
            .transparent(true)
            .always_on_top(true)
            .resizable(false)
            .min_size((0.0, 0.0))
    };
    let window = rune::open_window(WindowSpec::from_app("slip", app).options(options));
    LIVE.with(|live| {
        *live.borrow_mut() = Some(Live { app: handle, window: Some(window) });
    });
}

// ---------------------------------------------------------------------------
// The slip window's own state
// ---------------------------------------------------------------------------

pub struct SlipState {
    me: Option<AppHandle<SlipState>>,
    text: TextEdit,
    root: Option<PathBuf>,
    /// The file this slip is saved to, once it has words.
    name: Option<String>,
    saved: String,
    due: Option<f64>,
    /// True while the sheet is tucked away (hidden); the sheet is only drawn when false.
    tucked: bool,
    close_at: Option<f64>,
    focused_once: bool,
    theme_override: Option<bool>,
    spellcheck: bool,
    want_shortcut: bool,
    shortcut_synced: bool,
    registration: Option<ShortcutId>,
    tilt: rune::Live<f32>,
}

impl SlipState {
    fn new(me: Option<AppHandle<SlipState>>, want_shortcut: bool) -> Self {
        Self {
            me,
            text: TextEdit::new("").with_return_inserts_newline(true),
            root: None,
            name: None,
            saved: String::new(),
            due: None,
            tucked: true,
            close_at: None,
            focused_once: false,
            theme_override: None,
            spellcheck: true,
            want_shortcut,
            shortcut_synced: false,
            registration: None,
            tilt: rune::Live::new(SHEET_TILT),
        }
    }

    fn sync_shortcut(&mut self) {
        if self.want_shortcut {
            if self.registration.is_none() {
                let Some(me) = self.me.as_ref() else { return };
                let shortcut = match SHORTCUT_ACCEL.parse() {
                    Ok(shortcut) => shortcut,
                    Err(_) => return,
                };
                match me.register_shortcut(shortcut, |slip: &mut SlipState, tx: &mut Tx| {
                    slip.shortcut_pressed(tx);
                }) {
                    Ok(id) => {
                        self.registration = Some(id);
                        SHORTCUT_ERROR.with(|error| *error.borrow_mut() = None);
                    }
                    Err(error) => {
                        let message = match error {
                            rune::ShortcutError::Conflict => {
                                format!("{} is already in use.", SHORTCUT_LABEL)
                            }
                            _ => crate::platform::keys("The slip shortcut is unavailable. Use ⌘K → New Slip instead.").into_owned(),
                        };
                        SHORTCUT_ERROR.with(|slot| *slot.borrow_mut() = Some(message));
                    }
                }
            }
        } else if let Some(id) = self.registration.take()
            && let Some(me) = self.me.as_ref()
        {
            let _ = me.unregister_shortcut(id);
            SHORTCUT_ERROR.with(|error| *error.borrow_mut() = None);
        }
    }

    fn shortcut_pressed(&mut self, tx: &mut Tx) {
        if !self.tucked {
            self.keep(tx);
        } else {
            let context = context_now();
            if context.root.is_some() {
                self.present(context, tx);
            }
        }
    }

    fn is_shown(&self) -> bool {
        !self.tucked
    }

    /// Show a fresh blank slip on the screen, saving any slip that is still open first.
    fn present(&mut self, context: Context, tx: &mut Tx) {
        if !self.tucked {
            self.keep(tx);
        }
        self.begin(context);
        if let Some(me) = self.me.as_ref() {
            me.open();
        }
        tx.animated();
        tx.focus("slip-editor", false);
    }

    /// Ready a blank slip to be shown: no window work, so tests can drive it directly.
    fn begin(&mut self, context: Context) {
        self.root = context.root;
        self.theme_override = context.theme_override;
        self.spellcheck = context.spellcheck;
        self.name = None;
        self.saved.clear();
        self.due = None;
        self.close_at = None;
        self.focused_once = false;
        let mut edit = TextEdit::new("").with_return_inserts_newline(true);
        edit.focused = true;
        self.text = edit;
        self.tucked = false;
        self.tilt.snap(SHEET_TILT - 0.02);
        self.tilt.set(SHEET_TILT);
        if let Some(window) = LIVE.with(|live| live.borrow().as_ref().and_then(|live| live.window.clone())) {
            place_near_top_right(&window);
        }
    }

    fn edited(&mut self, now: f64, tx: &mut Tx) {
        self.due = Some(now + SLIP_DEBOUNCE);
        tx.wake_at_key(SLIP_WAKE, now + SLIP_DEBOUNCE);
    }

    /// Write the slip to its loose file now. Empty slips leave nothing behind.
    fn flush(&mut self) -> bool {
        self.due = None;
        let Some(root) = self.root.clone() else {
            self.saved = self.text.text.clone();
            return false;
        };
        let text = self.text.text.clone();
        if text.trim().is_empty() {
            if let Some(name) = self.name.take() {
                let _ = remove_slip(&root, &name);
                self.saved.clear();
            }
            return false;
        }
        if self.name.is_none() {
            self.name = Some(new_slip_name());
        }
        let name = self.name.clone().unwrap_or_default();
        if text == self.saved {
            return false;
        }
        match save_slip(&root, &name, &text) {
            Ok(()) => {
                self.saved = text;
                crate::windows::post("slip", Change::Slips);
                true
            }
            Err(error) => {
                eprintln!("Matilde: could not save slip: {error}");
                false
            }
        }
    }

    /// Keep the slip: save its words, tuck the sheet away, then hide the window.
    fn keep(&mut self, tx: &mut Tx) {
        if self.tucked {
            return;
        }
        self.flush();
        self.tucked = true;
        let now = now_seconds();
        self.close_at = Some(now + TUCK_MS);
        tx.wake_at_key(SLIP_CLOSE_WAKE, now + TUCK_MS);
        tx.animated();
        tx.request_poll();
    }
}

fn place_near_top_right(window: &WindowHandle) {
    let displays = rune::displays();
    let Some(display) = displays.iter().find(|display| display.primary).or(displays.first()) else {
        return;
    };
    let ((x, y), (width, _height)) = display.work_area();
    let scale = if display.scale > 0.0 { display.scale } else { 1.0 };
    let margin = 18.0;
    let left = (x as f64 + width as f64 - (WINDOW_W as f64 + margin) * scale).round() as i32;
    let top = (y as f64 + margin * scale).round() as i32;
    window.set_position((left, top));
}

// ---------------------------------------------------------------------------
// Slip window callbacks
// ---------------------------------------------------------------------------

fn slip_poll(slip: &mut SlipState, now: f64, tx: &mut Tx) -> bool {
    if !slip.shortcut_synced {
        slip.shortcut_synced = true;
        slip.sync_shortcut();
    }
    if let Some(due) = slip.due {
        if now >= due {
            slip.flush();
        } else {
            tx.wake_at_key(SLIP_WAKE, due);
        }
    }
    if let Some(at) = slip.close_at {
        if now >= at {
            slip.close_at = None;
            tx.close_window();
        } else {
            tx.wake_at_key(SLIP_CLOSE_WAKE, at);
        }
    }
    false
}

fn slip_focus(slip: &mut SlipState, focused: bool, tx: &mut Tx) {
    if focused {
        slip.focused_once = true;
    } else if slip.focused_once && slip.is_shown() {
        // Clicking elsewhere keeps the slip, like Esc.
        slip.keep(tx);
    }
}

fn slip_key(slip: &mut SlipState, event: &KeyEvent, tx: &mut Tx) -> bool {
    // Some Macs switch the keyboard language with ⌘↩, so it is never the only way: Esc, the
    // shortcut again, the sheet's Keep button and clicking elsewhere all do the same.
    if event.key == Key::Enter && event.mods.cmd && !event.mods.shift {
        slip.keep(tx);
        return true;
    }
    if event.key == Key::Escape && !event.mods.cmd && !event.mods.alt && !event.mods.ctrl {
        slip.keep(tx);
        return true;
    }
    false
}

// ---------------------------------------------------------------------------
// Drawing the sheet
// ---------------------------------------------------------------------------

/// Paper tones for the slip: a slightly brighter, warmer sheet than the app's page so it reads
/// as a separate piece of paper laid on top of whatever is behind it.
struct SlipPaper {
    sheet: Color,
    edge: Color,
    fold: Color,
    contact: Color,
    ambient: Color,
}

fn slip_paper(dark: bool) -> SlipPaper {
    if dark {
        SlipPaper {
            sheet: Color::srgb_u8(45, 45, 43),
            edge: Color::srgba_u8(255, 250, 238, 26),
            fold: Color::srgb_u8(56, 55, 51),
            contact: Color::srgba_u8(0, 0, 0, 130),
            ambient: Color::srgba_u8(0, 0, 0, 90),
        }
    } else {
        SlipPaper {
            sheet: Color::srgb_u8(253, 250, 242),
            edge: Color::srgba_u8(255, 255, 252, 196),
            fold: Color::srgb_u8(236, 228, 212),
            contact: Color::srgba_u8(40, 32, 22, 64),
            ambient: Color::srgba_u8(40, 32, 22, 34),
        }
    }
}

/// The paper itself: warm textured sheet, soft two-layer contact shadow, lit top edge and a
/// small curled corner. Children sit inside the sheet's clip (padding supplies the margin for
/// dragging the window).
fn sheet_shell(p: Paper, dark: bool) -> El {
    let tones = slip_paper(dark);
    let mut sheet = el()
        .key("slip-paper-layer")
        .w_full()
        .h_full()
        .radius(2.5)
        .fill(tones.sheet)
        .clip_rounded(2.5)
        .child(shaders::paper_surface("slip-paper", tones.sheet, p.preset, true));
    // A lit top edge: a hairline of light where the sheet catches the room.
    sheet = sheet.child(
        el()
            .pin(Some(0.0), Some(0.0), Some(0.0), None)
            .h(1.0)
            .fill(tones.edge)
            .inert(),
    );
    // A tiny curled bottom-right corner, folded up toward the light.
    sheet = sheet.child(
        el()
            .key("slip-fold")
            .pin(None, None, Some(-11.0), Some(-11.0))
            .size(22.0, 22.0)
            .rotate(std::f32::consts::FRAC_PI_4)
            .radius(1.0)
            .fill(tones.fold)
            .shadow(-1.0, 5.0, tones.contact.alpha(0.75))
            .border(1.0, p.ink.alpha(0.05))
            .inert(),
    );
    sheet
}

/// The live slip's sheet, with a focused editor and a Keep button once there are words.
fn live_sheet(s: &SlipState, p: Paper, dark: bool, reduced: bool) -> El {
    let editor = text_input(&s.text, serif(16.5, 400.0, 25.5))
        .key("slip-editor")
        .label("Slip")
        .placeholder(PLACEHOLDER, p.muted.alpha(0.55))
        .return_inserts_newline(true)
        .spellcheck(s.spellcheck)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.2))
        .on_edit(|slip: &mut SlipState| &mut slip.text)
        .on_input_change(|slip: &mut SlipState, tx: &mut Tx| slip.edited(now_seconds(), tx))
        .on_input_key(|slip: &mut SlipState, event, tx| slip_key(slip, event, tx));

    let mut content = col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .pl(26.0)
        .pr(24.0)
        .pt(20.0)
        .pb(42.0)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .no_window_drag()
                .scroll(rune::ScrollSpec::default())
                .child(editor),
        );
    if !s.text.text.trim().is_empty() {
        let mut keep = keep_button(p)
            .hover(p.ink.alpha(0.09))
            .press_scale(0.97)
            .motion(BUTTON_MOTION)
            .cursor(Cursor::Pointer)
            .no_window_drag()
            .label("Keep")
            .help("Keep this slip · Esc")
            .on_press(|slip: &mut SlipState, tx: &mut Tx| slip.keep(tx));
        if !reduced {
            keep = keep.transition(Transition::opacity());
        }
        content = content.child(keep);
    }

    let tilt: Binding<f32> = if reduced {
        Binding::from(&s.tilt)
    } else {
        s.tilt.smooth_with(Curve::tween(ENTER, Easing::EASE_OUT))
    };
    let appear = if reduced {
        Transition::none()
    } else {
        Transition::opacity().combined(Transition::offset(0.0, 5.0))
    };
    wrap_sheet(sheet_shell(p, dark).child(content), tilt, appear, dark)
}

fn wrap_sheet(sheet: El, tilt: Binding<f32>, appear: Transition, dark: bool) -> El {
    let tones = slip_paper(dark);
    el()
        .key("slip-sheet")
        .w(SHEET_W)
        .h(SHEET_H)
        .live_rotation(tilt)
        .shadow(2.0, 9.0, tones.contact)
        .shadow(8.0, 24.0, tones.ambient)
        .transition(appear)
        .transition_motion(Curve::tween(ENTER, Easing::EASE_OUT), Curve::tween(LEAVE, Easing::EASE_IN))
        .window_drag()
        .child(sheet)
}

/// Keeps the slip and puts it away. The key beside it is Esc, which no input method claims.
fn keep_button(p: Paper) -> El {
    row()
        .key("slip-keep")
        .pin(None, None, Some(22.0), Some(12.0))
        .h(24.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(999.0)
        .fill(p.ink.alpha(0.05))
        .child(text("Keep").font(ui_font(11.5, 550.0)).color(p.ink.alpha(0.8)))
        .child(text("esc").font(ui_font(10.5, 450.0)).color(p.muted.alpha(0.7)))
}

/// The slip window's view: just the sheet, everything else transparent.
pub fn window_view(s: &SlipState, cx: &mut Cx<SlipState>) -> El {
    let dark = s.theme_override.unwrap_or_else(|| cx.system_dark());
    let p = Paper::of(dark);
    let reduced = cx.is_reduced_motion();
    let mut root = el()
        .key("slip-root")
        .w_full()
        .h_full()
        .padding(SLIP_MARGIN);
    if !s.tucked {
        root = root.child(live_sheet(s, p, dark, reduced));
    }
    root
}

/// A still preview of the slip sheet for the headless `slip` scene.
fn preview_sheet(text_text: &str, p: Paper, dark: bool) -> El {
    let body = if text_text.is_empty() {
        col().child(
            text(PLACEHOLDER.to_string())
                .font(serif(16.5, 400.0, 25.5))
                .color(p.muted.alpha(0.55))
                .wrap(),
        )
    } else {
        col().child(
            text(text_text.to_string())
                .font(serif(16.5, 400.0, 25.5))
                .color(p.ink)
                .wrap(),
        )
    };
    let mut content = col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .pl(26.0)
        .pr(24.0)
        .pt(20.0)
        .pb(42.0)
        .child(body.grow(1.0).min_h(0.0));
    if !text_text.is_empty() {
        content = content.child(keep_button(p));
    }
    let tones = slip_paper(dark);
    el()
        .key("slip-sheet")
        .w(SHEET_W)
        .h(SHEET_H)
        .rotate(SHEET_TILT)
        .shadow(2.0, 9.0, tones.contact)
        .shadow(8.0, 24.0, tones.ambient)
        .child(sheet_shell(p, dark).child(content))
}

/// The `slip` scene: one sheet on a neutral backdrop, shape and shadow visible.
pub fn slip_scene(text: &str, dark: bool) -> State {
    let mut state = State::default();
    state.theme_override = Some(dark);
    state.slip_scene = Some(text.to_string());
    state
}

/// The slip scene drawn inside the main window, centred on a quiet neutral surface.
pub fn scene_view(s: &State, cx: &Cx<State>) -> El {
    let dark = s.theme_override.unwrap_or_else(|| cx.system_dark());
    let p = Paper::of(dark);
    let text_text = s.slip_scene.as_deref().unwrap_or("");
    let backdrop = if dark { Color::srgb_u8(74, 72, 67) } else { Color::srgb_u8(207, 202, 193) };
    el()
        .key("slip-scene")
        .w_full()
        .h_full()
        .fill(backdrop)
        .center()
        .child(
            el()
                .w(WINDOW_W)
                .h(WINDOW_H)
                .padding(SLIP_MARGIN)
                .child(preview_sheet(text_text, p, dark)),
        )
}

// ---------------------------------------------------------------------------
// Home: up to three tiny slips tucked at the corner
// ---------------------------------------------------------------------------

pub fn sample_slips() -> Slips {
    Slips {
        items: vec![
            SlipEntry {
                name: "20261229-181530-a1b2.md".into(),
                text: "Ask the framer about walnut shelves before Thursday".into(),
            },
            SlipEntry {
                name: "20261229-142210-c3d4.md".into(),
                text: "A quieter verb for the closing paragraph: settle, maybe linger".into(),
            },
            SlipEntry {
                name: "20261228-091245-e5f6.md".into(),
                text: "Book the train for the 17th".into(),
            },
        ],
        ..Slips::default()
    }
}

pub fn home_scene(dark: bool) -> State {
    let mut state = State::default();
    state.screen = crate::model::Screen::Home;
    state.theme_override = Some(dark);
    state.slips = sample_slips();
    state
}

/// The quiet cluster of loose slips at Home's top-right corner; None when there are none.
pub fn home_slips(s: &State, p: Paper) -> Option<El> {
    if s.slips.items.is_empty() {
        return None;
    }
    let dark = p.bg.luminance() < 0.4;
    let tones = slip_paper(dark);
    let rotations = [-0.022, 0.013, -0.008];
    let mut stack = col().w_full().items_end().gap(10.0);
    for (index, slip) in s.slips.items.iter().take(3).enumerate() {
        let excerpt = slip.excerpt(64);
        let card = el()
            .key(format!("home-slip-{index}"))
            .w(158.0)
            .h(70.0)
            .radius(2.5)
            .fill(tones.sheet)
            .shader(shaders::paper_shader(p.preset, true))
            .shadow(2.0, 7.0, tones.contact.alpha(0.8))
            .shadow(8.0, 18.0, tones.ambient.alpha(0.8))
            .rotate(rotations[index % rotations.len()])
            .hover_scale(1.035)
            .press_scale(0.985)
            .motion(BUTTON_MOTION)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.slip_open_as_note(index, tx);
            })
            .clip_rounded(2.5)
            .pl(12.0)
            .pr(10.0)
            .pt(9.0)
            .pb(8.0)
            .child(
                text(excerpt)
                    .font(serif(12.5, 400.0, 17.5))
                    .color(p.ink)
                    .w_full()
                    .wrap()
                    .max_lines(2),
            );
        stack = stack.child(card);
    }
    Some(
        col()
            .key("home-slips")
            .pin(None, Some(56.0), Some(26.0), None)
            .w(170.0)
            .items_end()
            .gap(8.0)
            .child(
                text(if s.slips.items.len() == 1 {
                    "1 loose slip".to_string()
                } else {
                    format!("{} loose slips", s.slips.items.len())
                })
                .font(ui_font(11.0, 500.0).tracking(0.3))
                .color(p.muted.alpha(0.85)),
            )
            .child(stack),
    )
}

// ---------------------------------------------------------------------------
// Stash panel: loose slips under the family stash
// ---------------------------------------------------------------------------

pub fn stash_scene(dark: bool) -> State {
    let mut state = State::default();
    state.screen = crate::model::Screen::Editor;
    state.active = 0;
    state.theme_override = Some(dark);
    state.stash.is_open = true;
    state.stash.family = Some("sample".into());
    state.stash.text = TextEdit::new(crate::stash::STASH_WELCOME_SAMPLE).with_return_inserts_newline(true);
    state.stash.saved = crate::stash::STASH_WELCOME_SAMPLE.to_string();
    state.slips = sample_slips();
    state
}

/// The quiet "Loose slips" section inside the Stash panel; None when there are none.
pub fn stash_section(s: &State, p: Paper) -> Option<El> {
    if s.slips.items.is_empty() {
        return None;
    }
    let count = s.slips.items.len();
    let mut list = col().w_full().gap(1.0);
    for (index, slip) in s.slips.items.iter().enumerate() {
        let snippet = slip.excerpt(96);
        let insert = el()
            .key(format!("slip-insert-{index}"))
            .size(24.0, 24.0)
            .center()
            .radius(6.0)
            .hover(p.ink.alpha(0.07))
            .press_scale(0.94)
            .motion(BUTTON_MOTION)
            .cursor(Cursor::Pointer)
            .label("Insert at cursor")
            .help("Insert at cursor")
            .on_press(move |s: &mut State, _tx: &mut Tx| {
                s.slip_insert_at_caret(index);
            })
            .child(icon(&icons::PLUS, 13.0).color(p.muted));
        let throw = el()
            .key(format!("slip-throw-{index}"))
            .size(24.0, 24.0)
            .center()
            .radius(6.0)
            .hover(p.ink.alpha(0.07))
            .press_scale(0.94)
            .motion(BUTTON_MOTION)
            .cursor(Cursor::Pointer)
            .label("Throw away")
            .help("Throw away")
            .on_press(move |s: &mut State, _tx: &mut Tx| {
                s.slip_throw_away(index);
            })
            .child(icon(&TRASH_ICON, 13.0).color(p.muted));
        list = list.child(
            row()
                .key(format!("slip-row-{index}"))
                .w_full()
                .gap(4.0)
                .center_y()
                .pl(6.0)
                .pr(2.0)
                .py(6.0)
                .radius(7.0)
                .hover(p.ink.alpha(0.04))
                .child(
                    text(snippet)
                        .font(serif(12.5, 400.0, 17.5))
                        .color(p.ink)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap()
                        .max_lines(2),
                )
                .child(insert)
                .child(throw),
        );
    }
    Some(
        col()
            .key("stash-slips")
            .w_full()
            .gap(4.0)
            .child(el().w_full().h(1.0).fill(p.hairline).inert())
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(6.0)
                    .pl(2.0)
                    .pt(4.0)
                    .child(
                        text("Loose slips")
                            .font(ui_font(11.0, 600.0).tracking(0.3))
                            .color(p.muted)
                            .grow(1.0),
                    )
                    .child(
                        text(count.to_string())
                            .font(ui_font(11.0, 500.0))
                            .color(p.muted.alpha(0.7)),
                    ),
            )
            .child(
                col()
                    .w_full()
                    .max_h(132.0)
                    .scroll(rune::ScrollSpec::default())
                    .child(list),
            ),
    )
}

// ---------------------------------------------------------------------------
// State hooks: the loose slips every Matilde window shares
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct Slips {
    pub items: Vec<SlipEntry>,
    pub stale: bool,
    pub next_check: f64,
    pub error: Option<String>,
}

impl State {
    /// Refresh the loose slips from the workspace. Returns true when the list changed.
    pub fn poll_slips(&mut self, now: f64) -> bool {
        let Some(workspace) = self.workspace.as_ref() else {
            return false;
        };
        let due = self.slips.stale || now >= self.slips.next_check;
        if !due {
            return false;
        }
        self.slips.stale = false;
        self.slips.next_check = now + SLIPS_CHECK_INTERVAL;
        let before = self.slips.items.clone();
        match workspace.read_slips() {
            Ok(items) => {
                self.slips.items = items;
                self.slips.error = None;
            }
            Err(error) => self.slips.error = Some(error.to_string()),
        }
        self.slips.items != before
    }

    /// Insert a loose slip at the caret of the open note as one undoable edit, then let the
    /// slip go: its words now live in the note.
    pub fn slip_insert_at_caret(&mut self, index: usize) -> bool {
        let Some(slip) = self.slips.items.get(index).cloned() else {
            return false;
        };
        let Some(note) = self.notes.get_mut(self.active) else {
            return false;
        };
        let (start, end) = note.body.range();
        let text = note.body.text.clone();
        let start = start.min(text.len());
        let end = end.min(text.len());
        let before = &text[..start];
        let after = &text[end..];
        let prefix = if before.is_empty() || before.ends_with("\n\n") {
            ""
        } else if before.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        let body = slip.text.trim().to_string();
        let suffix = if after.is_empty() || after.starts_with("\n\n") {
            ""
        } else if after.starts_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        let block = format!("{prefix}{body}{suffix}");
        note.body.set_selection(start, end);
        note.body.insert(&block);
        let caret = start + prefix.len() + body.len();
        note.body.set_selection(caret, caret);
        let now = now_seconds();
        self.observe_edits_at(now);
        self.flush_active();
        self.forget_slip(index, true);
        true
    }

    /// Open a loose slip as the body of a new note, and let the slip go.
    pub fn slip_open_as_note(&mut self, index: usize, tx: &mut Tx) -> bool {
        let Some(id) = self.slip_open_as_note_now(index) else {
            return false;
        };
        tx.focus(format!("body-{id}"), false);
        tx.instant();
        true
    }

    /// The note-making half of slip_open_as_note, without needing a Tx.
    pub fn slip_open_as_note_now(&mut self, index: usize) -> Option<usize> {
        let slip = self.slips.items.get(index)?.clone();
        let id = self.create_note_now()?;
        self.count_usage(crate::usage::Counted::Created);
        self.notes[0].body = crate::model::body_edit(slip.text.trim());
        self.observe_edits_at(now_seconds());
        self.flush_active();
        self.forget_slip(index, true);
        Some(id)
    }

    /// Throw a loose slip away through the platform's Trash.
    pub fn slip_throw_away(&mut self, index: usize) -> bool {
        let Some(slip) = self.slips.items.get(index).cloned() else {
            return false;
        };
        let Some(workspace) = self.workspace.as_ref() else {
            self.slips.items.remove(index);
            return true;
        };
        match workspace.trash_slip(&slip.name) {
            Ok(()) => {
                self.forget_slip(index, false);
                true
            }
            Err(error) => {
                eprintln!("Matilde: could not throw the slip away: {error}");
                self.slips.error = Some(error.to_string());
                self.set_error_notice("Could not throw the slip away.");
                false
            }
        }
    }

    /// Remove a slip from the shared list; `consumed` slips are plain-removed on disk because
    /// their words now live in a note.
    fn forget_slip(&mut self, index: usize, consumed: bool) {
        if index >= self.slips.items.len() {
            return;
        }
        let slip = self.slips.items.remove(index);
        if consumed
            && let Some(workspace) = self.workspace.as_ref()
        {
            let _ = workspace.remove_slip(&slip.name);
        }
        self.post_change(Change::Slips);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Screen;
    use tempfile::tempdir;

    fn workspace() -> (tempfile::TempDir, tempfile::TempDir, Workspace) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        (root, store, workspace)
    }

    #[test]
    fn slip_names_are_plain_timestamped_markdown_files() {
        assert!(valid_slip_name("20261229-224501-a3f9.md"));
        assert!(valid_slip_name("note.md"));
        for bad in ["", ".md", ".hidden.md", "a/b.md", "../x.md", "x..md", "slip.txt", "slip md.md", "slip.md/"] {
            assert!(!valid_slip_name(bad), "{bad:?} should be refused");
        }
        let name = new_slip_name();
        assert!(valid_slip_name(&name), "{name}");
        assert_eq!(name.matches('-').count(), 2, "{name}");
    }

    #[test]
    fn slips_round_trip_newest_first_and_leave_empty_files_out() {
        let root = tempdir().unwrap();
        let root = root.path();
        assert!(read_slips(root).unwrap().is_empty());
        let older = "20261229-101500-aaaa.md";
        let newer = "20261229-111500-bbbb.md";
        save_slip(root, older, "Book the train for the 17th").unwrap();
        save_slip(root, newer, "Ask the framer about walnut shelves").unwrap();
        save_slip(root, "20261229-120000-cccc.md", "   \n").unwrap();
        fs::write(root.join(".matilde/slips/notes.txt"), "not a slip").unwrap();

        let slips = read_slips(root).unwrap();
        assert_eq!(slips.len(), 2);
        assert_eq!(slips[0].name, newer);
        assert_eq!(slips[0].text, "Ask the framer about walnut shelves");
        assert_eq!(slips[1].name, older);

        save_slip(root, newer, "Ask the framer about walnut shelves before Thursday").unwrap();
        assert_eq!(read_slips(root).unwrap()[0].text, "Ask the framer about walnut shelves before Thursday");
        assert_eq!(read_slips(root).unwrap().len(), 2);

        remove_slip(root, newer).unwrap();
        remove_slip(root, newer).unwrap();
        let slips = read_slips(root).unwrap();
        assert_eq!(slips.len(), 1);
        assert_eq!(slips[0].name, older);
    }

    #[test]
    fn slips_refuse_symlinks_and_paths_outside_the_workspace() {
        let (root, _store, workspace) = workspace();
        assert!(workspace.save_slip("../escape.md", "nope").is_err());
        assert!(workspace.slip_url("a/b.md").is_err());

        #[cfg(not(unix))]
        let _ = root;
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = tempdir().unwrap();
            let target = outside.path().join("outside.md");
            fs::write(&target, "secret").unwrap();
            let slips = root.path().join(".matilde/slips");
            fs::create_dir_all(&slips).unwrap();
            let name = "20261229-130000-dddd.md";
            symlink(&target, slips.join(name)).unwrap();
            assert!(workspace.slip_url(name).unwrap_err().to_string().contains("symbolic link"));
            assert!(workspace.save_slip(name, "overwrite").is_err());
            assert_eq!(fs::read_to_string(&target).unwrap(), "secret");
            // Listing skips the link rather than reading through it.
            assert!(workspace.read_slips().unwrap().is_empty());

            // A symlinked slips folder is refused too.
            let root2 = tempdir().unwrap();
            let store2 = tempdir().unwrap();
            let workspace2 = Workspace::open(root2.path(), store2.path()).unwrap();
            let dir = root2.path().join(".matilde/slips");
            symlink(outside.path(), &dir).unwrap();
            assert!(workspace2.slips_directory().unwrap_err().to_string().contains("symbolic link"));
            assert!(workspace2.read_slips().is_err());
        }
    }

    #[test]
    fn throwing_a_slip_away_moves_its_file_to_trash() {
        let (_root, _store, workspace) = workspace();
        let name = "20261229-140000-eeee.md";
        workspace.save_slip(name, "A passing thought").unwrap();
        let trash = tempdir().unwrap();
        let trashed = trash.path().join(name);
        workspace
            .trash_slip_with(name, |path| {
                fs::rename(path, &trashed)?;
                Ok(())
            })
            .unwrap();
        assert!(workspace.read_slips().unwrap().is_empty());
        assert_eq!(fs::read_to_string(&trashed).unwrap(), "A passing thought");
        // Missing files are already gone.
        workspace
            .trash_slip_with(name, |_| Err(message("should not be called")))
            .unwrap();
    }

    #[test]
    fn a_slip_typed_in_the_sheet_is_saved_debounced_and_cleared_when_empty() {
        let root = tempdir().unwrap();
        let mut slip = SlipState::new(None, false);
        slip.begin(Context {
            root: Some(root.path().to_path_buf()),
            theme_override: Some(false),
            spellcheck: true,
        });
        assert!(!slip.tucked);
        assert!(slip.name.is_none());

        // Blank space never creates a slip.
        slip.text = TextEdit::new("   \n").with_return_inserts_newline(true);
        assert!(!slip.flush());
        assert!(read_slips(root.path()).unwrap().is_empty());

        // Typing debounces, and the first save gives the slip its timestamped name.
        slip.text = TextEdit::new("Book the train for the 17th").with_return_inserts_newline(true);
        slip.due = Some(5.0);
        assert!(slip.flush());
        assert!(slip.due.is_none());
        let name = slip.name.clone().expect("the slip has a file now");
        assert!(valid_slip_name(&name));
        let slips = read_slips(root.path()).unwrap();
        assert_eq!(slips.len(), 1);
        assert_eq!(slips[0].name, name);
        assert_eq!(slips[0].text, "Book the train for the 17th");

        // Saving again without changes writes nothing; editing keeps the same file.
        assert!(!slip.flush());
        slip.text = TextEdit::new("Book the train for the 17th, 08:40").with_return_inserts_newline(true);
        assert!(slip.flush());
        assert_eq!(slip.name.as_deref(), Some(name.as_str()));
        let slips = read_slips(root.path()).unwrap();
        assert_eq!(slips.len(), 1);
        assert_eq!(slips[0].text, "Book the train for the 17th, 08:40");

        // Writing everything away discards the file: an empty slip leaves nothing behind.
        slip.text = TextEdit::new("").with_return_inserts_newline(true);
        assert!(!slip.flush());
        assert!(slip.name.is_none());
        assert!(read_slips(root.path()).unwrap().is_empty());

        // A fresh slip starts blank with no file.
        slip.begin(Context {
            root: Some(root.path().to_path_buf()),
            theme_override: None,
            spellcheck: true,
        });
        assert!(slip.text.text.is_empty());
        assert!(slip.saved.is_empty());
    }

    #[test]
    fn slips_load_across_windows_when_the_folder_changes() {
        let (_root, _store, workspace) = workspace();
        workspace.create("Note", "", "", "First paragraph.\n\nSecond paragraph.").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.screen = Screen::Editor;
        state.open_note(0);
        assert!(state.slips.items.is_empty());
        assert!(!state.poll_slips(0.0));
        assert!(state.slips.items.is_empty());
        assert_eq!(state.slips.next_check, SLIPS_CHECK_INTERVAL);

        let root = state.workspace.as_ref().unwrap().root().to_path_buf();
        save_slip(&root, "20261229-150000-ffff.md", "Remember the walnut shelves").unwrap();
        // A change posted by the slip window marks the list stale for an immediate refresh.
        state.slips.stale = true;
        assert!(state.poll_slips(0.2));
        assert_eq!(state.slips.items.len(), 1);
        assert_eq!(state.slips.items[0].text, "Remember the walnut shelves");
        assert!(!state.poll_slips(0.3));
        assert!(!state.poll_slips(1.5));
    }

    #[test]
    fn inserting_a_slip_puts_it_on_its_own_paragraph_and_undo_restores_the_note() {
        let (_root, _store, workspace) = workspace();
        workspace.create("Note", "", "", "First paragraph.\n\nSecond paragraph.").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.screen = Screen::Editor;
        state.open_note(0);
        let root = state.workspace.as_ref().unwrap().root().to_path_buf();
        let slip_name = "20261229-160000-1111.md";
        save_slip(&root, slip_name, "Remember the walnut shelves").unwrap();
        state.poll_slips(0.0);
        assert_eq!(state.slips.items.len(), 1);

        // The caret sits right after the first paragraph's words.
        let at = "First paragraph.".len();
        state.notes[0].body.set_selection(at, at);
        assert!(state.slip_insert_at_caret(0));

        let expected = "First paragraph.\n\nRemember the walnut shelves\n\nSecond paragraph.";
        assert_eq!(state.notes[state.active].body.text, expected);
        let path = state.workspace.as_ref().unwrap().url(&state.notes[state.active].path).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), expected);
        assert!(state.slips.items.is_empty());
        assert!(read_slips(&root).unwrap().is_empty());

        // One undo takes the whole slip back out of the writing.
        state.notes[state.active].body.undo();
        assert_eq!(state.notes[state.active].body.text, "First paragraph.\n\nSecond paragraph.");
    }

    #[test]
    fn inserting_into_an_empty_note_needs_no_extra_breaks() {
        let (_root, _store, workspace) = workspace();
        workspace.create("Note", "", "", "").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.screen = Screen::Editor;
        state.open_note(0);
        let root = state.workspace.as_ref().unwrap().root().to_path_buf();
        save_slip(&root, "20261229-161500-2222.md", "  A line for the page  ").unwrap();
        state.poll_slips(0.0);
        assert!(state.slip_insert_at_caret(0));
        assert_eq!(state.notes[state.active].body.text, "A line for the page");
    }

    #[test]
    fn the_live_sheet_lands_edits_and_tucks_itself_away() {
        use rune::{Env, Key, KeyEvent, Mods, Runtime};

        let root = tempdir().unwrap();
        let mut slip = SlipState::new(None, false);
        slip.begin(Context {
            root: Some(root.path().to_path_buf()),
            theme_override: Some(false),
            spellcheck: false,
        });
        let mut runtime = Runtime::new(slip, window_view, (WINDOW_W, WINDOW_H), Env::new(true, 1.0));
        runtime.frame(0.0);
        // It is there almost at once.
        for _ in 0..9 {
            runtime.frame(1.0 / 60.0);
        }
        let (_, opacity) = runtime.presented("slip-sheet").expect("the sheet is on screen");
        assert!(opacity > 0.99, "the sheet landed at {opacity} opacity");
        assert!(runtime.presented("slip-keep").is_none(), "there is nothing to keep yet");

        runtime.update(|s, tx| {
            tx.focus("slip-editor", false);
            s.text.focused = true;
        });
        runtime.frame(1.0 / 60.0);
        runtime.key(KeyEvent { key: Key::Text("Jot this".into()), mods: Mods::NONE });
        for _ in 0..90 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(runtime.state.text.text, "Jot this");
        // The turned text still lays out inside the sheet.
        let rects = runtime.text_range_rects("slip-editor", 0..8);
        assert!(!rects.is_empty(), "the slip text has laid-out glyphs");
        let (sheet, _) = runtime.presented("slip-sheet").unwrap();
        assert!(rects[0][0] >= sheet[0] && rects[0][1] >= sheet[1], "{:?} in {:?}", rects[0], sheet);

        // Esc keeps what has been written: the words are saved in the shared slips folder and
        // the sheet tucks away.
        runtime.key(KeyEvent { key: Key::Escape, mods: Mods::NONE });
        for _ in 0..90 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.tucked);
        assert!(runtime.presented("slip-sheet").is_none(), "the sheet has left");
        let slips = read_slips(root.path()).unwrap();
        assert_eq!(slips.len(), 1);
        assert_eq!(slips[0].text, "Jot this");
    }

    #[test]
    fn the_keep_button_puts_the_slip_away_with_its_words() {
        use rune::{Env, Runtime};

        let root = tempdir().unwrap();
        let mut slip = SlipState::new(None, false);
        slip.begin(Context {
            root: Some(root.path().to_path_buf()),
            theme_override: Some(false),
            spellcheck: false,
        });
        slip.text.insert("Call the framer");
        let mut runtime = Runtime::new(slip, window_view, (WINDOW_W, WINDOW_H), Env::new(true, 1.0));
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.find_by_role("button", "Keep").is_ok());
        runtime.click("slip-keep");
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.tucked);
        assert_eq!(read_slips(root.path()).unwrap()[0].text, "Call the framer");
    }

    #[test]
    fn opening_a_slip_begins_a_new_note_and_consumes_the_slip() {
        let (_root, _store, workspace) = workspace();
        workspace.create("Existing", "", "", "Already written").unwrap();
        let mut state = State::loaded(workspace).unwrap();
        let root = state.workspace.as_ref().unwrap().root().to_path_buf();
        save_slip(&root, "20261229-170000-3333.md", "The first line of a new piece").unwrap();
        save_slip(&root, "20261229-170500-4444.md", "An older slip").unwrap();
        state.poll_slips(0.0);
        assert_eq!(state.slips.items.len(), 2);
        assert_eq!(state.slips.items[0].text, "An older slip");

        let id = state.slip_open_as_note_now(0).unwrap();
        assert_eq!(state.screen, Screen::Editor);
        assert_eq!(state.notes[state.active].id, id);
        assert_eq!(state.notes[state.active].body.text, "An older slip");
        let path = state.workspace.as_ref().unwrap().url(&state.notes[state.active].path).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "An older slip");
        assert_eq!(state.slips.items.len(), 1);
        assert_eq!(state.slips.items[0].text, "The first line of a new piece");
        assert_eq!(read_slips(&root).unwrap().len(), 1);
    }
}
