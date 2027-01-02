//! The Settings dialog, one small group per tab: General, Writing and Ask Matilde.
//!
//! Writing and appearance edits stay in a draft until Save; Ask Matilde's key, model and
//! guidance keep their existing save path. Every saved preference is written atomically and
//! broadcast to the other windows (Change::Preferences).

use rune::{Cursor, El, TextEdit, Tx, col, el, row, text, text_input};

use crate::assist::DEFAULT_GUIDANCE;
use crate::model::State;
use crate::platform;
use crate::prefs::{
    Appearance, LINE_SPACING_RANGE, Preferences, TEXT_SIZE_RANGE, display_path,
};
use crate::theme::{BUTTON_MOTION, Paper, serif, ui_font};
use crate::ui;
use crate::usage;
use crate::windows::Change;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Writing,
    AskMatilde,
}

impl SettingsTab {
    pub const ALL: [Self; 3] = [Self::General, Self::Writing, Self::AskMatilde];

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Writing => "Writing",
            Self::AskMatilde => "Ask Matilde",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsDraft {
    pub tab: SettingsTab,
    pub appearance: Appearance,
    pub text_size: f32,
    pub line_spacing: f32,
    pub spellcheck: bool,
    pub slip_shortcut: bool,
    pub share_usage: bool,
}

impl Default for SettingsDraft {
    fn default() -> Self {
        Self::from_prefs(&Preferences::default())
    }
}

impl SettingsDraft {
    pub fn from_prefs(prefs: &Preferences) -> Self {
        Self {
            tab: SettingsTab::default(),
            appearance: prefs.appearance,
            text_size: prefs.text_size,
            line_spacing: prefs.line_spacing,
            spellcheck: prefs.spellcheck,
            slip_shortcut: prefs.slip_shortcut,
            share_usage: prefs.share_usage == Some(true),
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
    /// The folder shown in Settings: the open workspace, or the folder Start writing will use.
    pub fn notes_folder_label(&self) -> String {
        if let Some(workspace) = self.workspace.as_ref() {
            return display_path(workspace.root());
        }
        if let Some(root) = self.default_root.as_ref() {
            return display_path(root);
        }
        match self.prefs.workspace.as_deref() {
            Some(path) if !path.trim().is_empty() => display_path(std::path::Path::new(path)),
            _ => "Documents/Matilde".into(),
        }
    }

    /// Settings opened at the Ask Matilde tab, where the key goes.
    pub fn open_ask_matilde_settings(&mut self) {
        self.open_settings();
        self.settings.tab = SettingsTab::AskMatilde;
    }

    /// Keep the dialog's writing and appearance changes, write them and tell the other windows.
    pub fn apply_settings_draft(&mut self) {
        // Left alone, the question on Home stays unanswered.
        if self.settings.share_usage != (self.prefs.share_usage == Some(true)) {
            self.share_usage(self.settings.share_usage);
        }
        let mut prefs = self.prefs.clone();
        prefs.appearance = self.settings.appearance;
        prefs.text_size = self.settings.text_size;
        prefs.line_spacing = self.settings.line_spacing;
        prefs.spellcheck = self.settings.spellcheck;
        prefs.slip_shortcut = self.settings.slip_shortcut;
        self.set_prefs(prefs);
        self.save_prefs();
        crate::slip::shortcut_changed(&self.prefs);
        self.post_change(Change::Preferences(self.prefs.clone()));
    }

    /// Save the Ask Matilde fields, then the preferences. Keeps the dialog open when the key
    /// could not be saved.
    pub fn save_settings_dialog(&mut self) {
        if !self.save_settings() {
            self.settings.tab = SettingsTab::AskMatilde;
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

// ---------------------------------------------------------------------------
// Rows and controls
// ---------------------------------------------------------------------------

pub(crate) fn setting_row(label: &str, control: El, p: Paper) -> El {
    row()
        .w_full()
        .min_h(36.0)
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

pub(crate) fn switch(on: bool, label: &'static str, p: Paper, on_press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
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
        .gap(ui::SPACE_SM)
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

/// A quiet keycap showing the slip's global shortcut, dimmed while it is switched off.
fn shortcut_chip(on: bool, p: Paper) -> El {
    el()
        .key("slip-shortcut-chip")
        .px(8.0)
        .py(3.0)
        .radius(ui::RADIUS_SM)
        .fill(p.ink.alpha(if on { 0.05 } else { 0.025 }))
        .border(1.0, p.ink.alpha(if on { 0.09 } else { 0.05 }))
        .child(
            text(crate::slip::SHORTCUT_LABEL.to_string())
                .font(ui_font(11.5, 500.0))
                .color(p.muted.alpha(if on { 1.0 } else { 0.5 })),
        )
}

fn general_section(s: &State, p: Paper) -> El {
    let selected = Appearance::ALL
        .iter()
        .position(|appearance| *appearance == s.settings.appearance)
        .unwrap_or(0);
    let titles = Appearance::ALL.map(Appearance::label);
    let appearance = ui::segmented_control(&titles, selected, p, |s, index| {
        if let Some(appearance) = Appearance::ALL.get(index) {
            s.settings.appearance = *appearance;
        }
    });
    let folder = row()
        .center_y()
        .gap(ui::SPACE_MD)
        .child(
            text(s.notes_folder_label())
                .font(ui::modal_subtitle_font())
                .color(p.muted)
                .max_w(230.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(ui::row_button("Change\u{2026}", p, |s, tx| s.begin_choose_notes_folder(tx)));
    let sync = ui::row_button("Open Sync\u{2026}", p, |s, _tx| {
        s.assist.settings.open = false;
        s.assist.settings.status = None;
        s.sync.open();
    });
    let mut section = col()
        .w_full()
        .gap(ui::SPACE_SM)
        .child(setting_row("Appearance", el().w(230.0).child(appearance), p))
        .child(setting_row(
            "Quick slip",
            row()
                .center_y()
                .gap(10.0)
                .child(shortcut_chip(s.settings.slip_shortcut, p))
                .child(switch(
                    s.settings.slip_shortcut,
                    "Quick slip shortcut",
                    p,
                    |s, _tx| s.settings.slip_shortcut = !s.settings.slip_shortcut,
                )),
            p,
        ))
        .child(setting_row("Notes folder", folder, p))
        .child(setting_row("Cloud Sync", sync, p));
    if let Some(message) = crate::slip::shortcut_error() {
        section = section.child(ui::caption(&message, p));
    }
    let shared = switch(s.settings.share_usage, usage::SETTING, p, |s, _tx| {
        s.settings.share_usage = !s.settings.share_usage;
    });
    section
        .child(setting_row(usage::SETTING, shared, p))
        .child(ui::caption(usage::SETTING_BODY, p))
        .children(usage::last_report(s).map(|report| ui::caption(&report, p)))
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
        .gap(14.0)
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
            &format!(
                "Only this draft\u{2019}s title, text and comments, and what you\u{2019}re going for, are sent to Langdock. Other drafts, your stash and images stay on {}, and your key is kept in {}.",
                platform::YOUR_DEVICE,
                platform::VAULT,
            ),
            p,
        ))
}

/// Distance of the dialog from the top of the window. Pinned, so the tabs stay under the pointer
/// while the height follows the tab.
const SETTINGS_TOP: f32 = 96.0;

/// The unified settings dialog, reaching every window's preferences.
pub fn settings_modal(s: &State, p: Paper, dark: bool) -> El {
    let tab = s.settings.tab;
    let remove_key = (tab == SettingsTab::AskMatilde && s.assist.key_present)
        .then(|| ui::ghost_button("Remove key", p, |s: &mut State, _tx| s.remove_api_key()));
    let titles = SettingsTab::ALL.map(SettingsTab::title);
    let selected = SettingsTab::ALL.iter().position(|other| *other == tab).unwrap_or(0);
    let tabs = el().key("settings-tabs").w_full().child(ui::tab_bar(
        &titles,
        selected,
        p,
        |s, index| s.settings.tab = SettingsTab::ALL[index],
    ));
    let body = match tab {
        SettingsTab::General => general_section(s, p),
        SettingsTab::Writing => writing_section(s, p),
        SettingsTab::AskMatilde => ask_matilde_section(s, p),
    };
    let body = col().key(format!("settings-{}", tab.title())).w_full().child(body);
    ui::Dialog::new("settings", "Settings")
        .wide()
        .top(SETTINGS_TOP)
        .section(tabs)
        .section(body)
        .error(s.assist.settings.status.as_deref())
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
        state.settings.slip_shortcut = false;
        state.save_settings_dialog();
        assert!(!state.assist.settings.open);
        assert_eq!(state.prefs.text_size, 22.0);
        assert_eq!(state.prefs.line_spacing, 7.0);
        assert!(!state.spellcheck);
        assert!(!state.prefs.slip_shortcut);
        assert_eq!(state.theme_override, Some(true));

        let saved = Preferences::load(&store.path().join(crate::prefs::PREFERENCES_FILE));
        assert_eq!(saved.text_size, 22.0);
        assert_eq!(saved.line_spacing, 7.0);
        assert!(!saved.spellcheck);
        assert!(!saved.slip_shortcut);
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
