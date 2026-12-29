//! The one calm Settings dialog: Writing, Appearance, Notes folder, Ask Matilde and Sync.
//!
//! Writing and appearance edits stay in a draft until Save; Ask Matilde's key, model and
//! guidance keep their existing save path. Every saved preference is written atomically and
//! broadcast to the other windows (Change::Preferences).

use rune::{Cursor, El, TextEdit, Tx, col, el, row, text, text_input};

use crate::assist::DEFAULT_GUIDANCE;
use crate::model::State;
use crate::prefs::{
    Appearance, LINE_SPACING_RANGE, Preferences, TEXT_SIZE_RANGE, display_path,
};
use crate::theme::{BUTTON_MOTION, Paper, serif, ui_font};
use crate::ui;
use crate::windows::Change;

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsDraft {
    pub appearance: Appearance,
    pub text_size: f32,
    pub line_spacing: f32,
    pub spellcheck: bool,
}

impl Default for SettingsDraft {
    fn default() -> Self {
        Self::from_prefs(&Preferences::default())
    }
}

impl SettingsDraft {
    pub fn from_prefs(prefs: &Preferences) -> Self {
        Self {
            appearance: prefs.appearance,
            text_size: prefs.text_size,
            line_spacing: prefs.line_spacing,
            spellcheck: prefs.spellcheck,
        }
    }

    pub fn step_text_size(&mut self, delta: f32) {
        self.text_size = (self.text_size + delta).clamp(TEXT_SIZE_RANGE.0, TEXT_SIZE_RANGE.1);
    }

    pub fn step_line_spacing(&mut self, delta: f32) {
        self.line_spacing =
            (self.line_spacing + delta).clamp(LINE_SPACING_RANGE.0, LINE_SPACING_RANGE.1);
    }
}

impl State {
    /// The folder shown in Settings: the open workspace, or the chosen folder before it opens.
    pub fn notes_folder_label(&self) -> String {
        if let Some(workspace) = self.workspace.as_ref() {
            return display_path(workspace.root());
        }
        if let Some(prefs_path) = self.prefs_path.as_ref() {
            if let Some(root) =
                crate::prefs::startup_workspace(None, self.prefs.workspace.as_deref(), home_dir().as_deref(), &self.store_base())
            {
                return display_path(&root);
            }
            let _ = prefs_path;
        }
        match self.prefs.workspace.as_deref() {
            Some(path) if !path.trim().is_empty() => display_path(std::path::Path::new(path)),
            _ => "Documents/Matilde".into(),
        }
    }

    /// Keep the dialog's writing and appearance changes, write them and tell the other windows.
    pub fn apply_settings_draft(&mut self) {
        let mut prefs = self.prefs.clone();
        prefs.appearance = self.settings.appearance;
        prefs.text_size = self.settings.text_size;
        prefs.line_spacing = self.settings.line_spacing;
        prefs.spellcheck = self.settings.spellcheck;
        self.set_prefs(prefs);
        self.save_prefs();
        self.post_change(Change::Preferences(self.prefs.clone()));
    }

    /// Save the Ask Matilde fields, then the preferences. Keeps the dialog open when the key
    /// could not be saved.
    pub fn save_settings_dialog(&mut self) {
        if !self.save_settings() {
            return;
        }
        self.apply_settings_draft();
    }

    pub fn cancel_settings_dialog(&mut self) {
        self.assist.settings.open = false;
        self.assist.settings.status = None;
        self.assist.settings.api_key = TextEdit::new("");
        self.settings = SettingsDraft::from_prefs(&self.prefs);
    }
}

fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
}

impl State {
    /// Temporary bridge until the folder picker lives in welcome.rs.
    pub fn begin_choose_notes_folder(&mut self, _tx: &mut Tx) {
        self.set_notice("Choose a folder is not available yet.");
    }
}

// ---------------------------------------------------------------------------
// Rows and controls
// ---------------------------------------------------------------------------

fn section_header(title: &str, p: Paper) -> El {
    text(title.to_string())
        .font(ui_font(11.5, 600.0).tracking(0.5))
        .color(p.muted)
}

fn setting_row(label: &str, control: El, p: Paper) -> El {
    row()
        .w_full()
        .min_h(28.0)
        .center_y()
        .gap(12.0)
        .child(
            text(label.to_string())
                .font(ui_font(13.0, 400.0))
                .color(p.ink)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(control)
}

fn step_button(
    glyph: &'static str,
    label: &'static str,
    enabled: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let mut button = el()
        .size(26.0, 26.0)
        .center()
        .radius(ui::RADIUS_SM)
        .label(label)
        .help(label)
        .child(
            text(glyph.to_string())
                .font(ui_font(14.0, 500.0))
                .color(p.ink.alpha(if enabled { 0.8 } else { 0.25 })),
        );
    if enabled {
        button = button
            .hover(p.ink.alpha(0.07))
            .cursor(Cursor::Pointer)
            .press_scale(0.94)
            .motion(BUTTON_MOTION)
            .on_press(on_press);
    }
    button
}

fn stepper(
    value: f32,
    range: (f32, f32),
    decrease_label: &'static str,
    increase_label: &'static str,
    p: Paper,
    on_step: impl Fn(&mut State, f32) + Copy + 'static,
) -> El {
    let decrease = (value - 1.0) >= range.0 - 0.001;
    let increase = (value + 1.0) <= range.1 + 0.001;
    row()
        .center_y()
        .gap(4.0)
        .child(step_button(
            "\u{2212}",
            decrease_label,
            decrease,
            p,
            move |s, _tx| on_step(s, -1.0),
        ))
        .child(
            el().w(50.0).center().child(
                text(format!("{:.0} pt", value.round()))
                    .font(ui_font(12.5, 500.0))
                    .color(p.ink),
            ),
        )
        .child(step_button(
            "+",
            increase_label,
            increase,
            p,
            move |s, _tx| on_step(s, 1.0),
        ))
}

fn switch(on: bool, label: &'static str, p: Paper, on_press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el()
        .key(format!("switch-{}", label))
        .w(36.0)
        .h(20.0)
        .radius(ui::RADIUS_PILL)
        .fill(if on { p.button_bg } else { p.ink.alpha(0.16) })
        .cursor(Cursor::Pointer)
        .role("switch")
        .checked(on)
        .label(label)
        .help(label)
        .on_press(on_press)
        .child(
            el()
                .size(14.0, 14.0)
                .radius(ui::RADIUS_PILL)
                .fill(if on { p.button_ink } else { p.card })
                .absolute(if on { 19.0 } else { 3.0 }, 3.0),
        )
}

fn writing_section(s: &State, p: Paper) -> El {
    let text_size = s.settings.text_size;
    let line_spacing = s.settings.line_spacing;
    let spelling = s.settings.spellcheck;
    col()
        .w_full()
        .gap(8.0)
        .child(section_header("WRITING", p))
        .child(setting_row(
            "Text size",
            stepper(
                text_size,
                TEXT_SIZE_RANGE,
                "Decrease text size",
                "Increase text size",
                p,
                move |s, delta| s.settings.step_text_size(delta),
            ),
            p,
        ))
        .child(setting_row(
            "Line spacing",
            stepper(
                line_spacing,
                LINE_SPACING_RANGE,
                "Decrease line spacing",
                "Increase line spacing",
                p,
                move |s, delta| s.settings.step_line_spacing(delta),
            ),
            p,
        ))
        .child(setting_row(
            "Check spelling while typing",
            switch(
                spelling,
                "Check spelling while typing",
                p,
                |s, _tx| s.settings.spellcheck = !s.settings.spellcheck,
            ),
            p,
        ))
}

fn appearance_section(s: &State, p: Paper) -> El {
    let selected = Appearance::ALL
        .iter()
        .position(|appearance| *appearance == s.settings.appearance)
        .unwrap_or(0);
    let titles = Appearance::ALL.map(Appearance::label);
    let control = ui::segmented_control(&titles, selected, p, |s, index| {
        if let Some(appearance) = Appearance::ALL.get(index) {
            s.settings.appearance = *appearance;
        }
    });
    col()
        .w_full()
        .gap(6.0)
        .child(section_header("APPEARANCE", p))
        .child(control)
}

fn notes_folder_section(s: &State, p: Paper) -> El {
    let change = ui::ghost_button("Change\u{2026}", p, |s, tx| {
        s.begin_choose_notes_folder(tx);
    });
    col()
        .w_full()
        .gap(6.0)
        .child(section_header("NOTES FOLDER", p))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    text(s.notes_folder_label())
                        .font(ui_font(12.0, 400.0))
                        .color(p.muted)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(change),
        )
}

fn ask_matilde_section(s: &State, p: Paper) -> El {
    let settings = &s.assist.settings;
    let key_placeholder = if s.assist.key_present {
        "Saved. Leave blank to keep it"
    } else {
        "Paste your Langdock API key"
    };
    let key_input = ui::style_input(text_input(&settings.api_key, ui::body_font()), p)
        .key("settings-api-key")
        .label("Langdock API key")
        .placeholder(key_placeholder, p.muted.alpha(0.7))
        .single_line()
        .secure()
        .on_edit(|s: &mut State| &mut s.assist.settings.api_key);
    let model_input = ui::style_input(text_input(&settings.model, ui::body_font()), p)
        .key("settings-model")
        .label("Langdock model")
        .placeholder("Model ID from Langdock", p.muted.alpha(0.7))
        .single_line()
        .on_edit(|s: &mut State| &mut s.assist.settings.model);
    let guidance_input = ui::style_input(text_input(&settings.guidance, ui::body_font()), p)
        .key("settings-guidance")
        .label("Ask Matilde guidance")
        .placeholder("How should Matilde read your writing?", p.muted.alpha(0.7))
        .return_inserts_newline(true)
        .min_h(56.0)
        .on_edit(|s: &mut State| &mut s.assist.settings.guidance);
    let reset = ui::link_button("Reset to default", p, |s: &mut State, _tx| {
        s.assist.settings.guidance =
            TextEdit::new(DEFAULT_GUIDANCE).with_return_inserts_newline(true);
    });
    col()
        .w_full()
        .gap(10.0)
        .child(section_header("ASK MATILDE", p))
        .child(ui::field(
            "Langdock API key",
            None,
            key_input,
            settings.api_key.focused,
            p,
        ))
        .child(ui::field(
            "Model",
            None,
            model_input,
            settings.model.focused,
            p,
        ))
        .child(ui::field(
            "Guidance",
            Some(reset),
            guidance_input,
            settings.guidance.focused,
            p,
        ))
        .child(ui::caption(
            "Only this draft\u{2019}s title, goal, text and comments go to Langdock. Other drafts, your stash and images stay on your Mac, and your key is kept in Keychain.",
            p,
        ))
}

fn sync_section(p: Paper) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(section_header("SYNC", p))
        .child(setting_row(
            "Cloud Sync",
            ui::ghost_button("Open Sync\u{2026}", p, |s, _tx| {
                s.assist.settings.open = false;
                s.assist.settings.status = None;
                s.sync.open();
            }),
            p,
        ))
}

/// The unified settings dialog, reaching every window's preferences.
pub fn settings_modal(s: &State, p: Paper, dark: bool) -> El {
    let settings = &s.assist.settings;
    let remove_key = s
        .assist
        .key_present
        .then(|| ui::ghost_button("Remove key", p, |s: &mut State, _tx| s.remove_api_key()));

    let columns = row()
        .w_full()
        .items_start()
        .gap(18.0)
        .child(col().grow(1.0).min_w(0.0).child(writing_section(s, p)))
        .child(
            col()
                .w(226.0)
                .gap(14.0)
                .child(appearance_section(s, p))
                .child(notes_folder_section(s, p))
                .child(sync_section(p)),
        );
    let body = col()
        .w_full()
        .gap(14.0)
        .child(columns)
        .child(ask_matilde_section(s, p));
    ui::Dialog::new("settings", "Settings")
        .width(600.0)
        .section(body)
        .error(settings.status.as_deref())
        .footer(
            remove_key,
            vec![
                ui::ghost_button("Cancel", p, |s: &mut State, _tx| s.cancel_settings_dialog()),
                ui::primary_button("Save", true, p, |s: &mut State, _tx| s.save_settings_dialog()),
            ],
        )
        .build(p, dark, |s: &mut State| s.cancel_settings_dialog())
}

/// The serif preview line shown nowhere else: kept small for type checks of the dialog's scale.
#[allow(dead_code)]
pub fn preview_font(s: &State) -> rune::TextStyle {
    serif(s.prefs.body_size(), 400.0, s.prefs.body_leading())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Screen;
    use crate::workspace::Workspace;
    use tempfile::{TempDir, tempdir};

    fn state_with_prefs() -> (TempDir, TempDir, State) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let mut state = State::loaded(Workspace::open(root.path(), store.path()).unwrap()).unwrap();
        state.screen = Screen::Home;
        state.prefs_path = Some(store.path().join(crate::prefs::PREFERENCES_FILE));
        (root, store, state)
    }

    #[test]
    fn saving_applies_writing_appearance_and_persists_them() {
        let (_root, store, mut state) = state_with_prefs();
        state.assist.key_store = crate::assist::ApiKeyStore::file(store.path().join("assist.key"));
        state.open_settings();
        assert!(state.assist.settings.open);
        state.settings.step_text_size(3.0);
        state.settings.step_line_spacing(-2.0);
        state.settings.spellcheck = false;
        state.settings.appearance = Appearance::Dark;
        state.save_settings_dialog();
        assert!(!state.assist.settings.open);
        assert_eq!(state.prefs.text_size, 22.0);
        assert_eq!(state.prefs.line_spacing, 7.0);
        assert!(!state.spellcheck);
        assert_eq!(state.theme_override, Some(true));

        let saved = Preferences::load(&store.path().join(crate::prefs::PREFERENCES_FILE));
        assert_eq!(saved.text_size, 22.0);
        assert_eq!(saved.line_spacing, 7.0);
        assert!(!saved.spellcheck);
        assert_eq!(saved.appearance, Appearance::Dark);
    }

    #[test]
    fn cancel_discards_draft_changes_and_steps_stay_in_range() {
        let (_root, _store, mut state) = state_with_prefs();
        state.open_settings();
        state.settings.step_text_size(100.0);
        assert_eq!(state.settings.text_size, TEXT_SIZE_RANGE.1);
        state.settings.step_line_spacing(-100.0);
        assert_eq!(state.settings.line_spacing, LINE_SPACING_RANGE.0);
        state.settings.appearance = Appearance::Light;
        state.cancel_settings_dialog();
        assert!(!state.assist.settings.open);
        assert_eq!(state.prefs.text_size, 19.0);
        assert_eq!(state.prefs.appearance, Appearance::System);
        assert_eq!(state.settings, SettingsDraft::from_prefs(&state.prefs));
    }

    #[test]
    fn appearance_changes_reach_other_windows_and_follow_the_system() {
        let (_root, _store, mut state) = state_with_prefs();
        state.window = "night".into();
        crate::windows::register("night", None);
        crate::windows::register("day", None);
        state.set_appearance(Appearance::Dark);
        assert_eq!(state.theme_override, Some(true));
        let inbox = crate::windows::take("day");
        assert!(inbox.iter().any(|change| matches!(change, Change::Preferences(prefs) if prefs.appearance == Appearance::Dark)));
        state.set_appearance(Appearance::System);
        assert_eq!(state.theme_override, None);
        let inbox = crate::windows::take("day");
        assert!(inbox.iter().any(|change| matches!(change, Change::Preferences(prefs) if prefs.appearance == Appearance::System)));
        crate::windows::unregister("night");
        crate::windows::unregister("day");
    }
}
