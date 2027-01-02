//! Matilde — Rune desktop app.
//! Paper-first writing experience with fanned Home cards, smooth zero-bounce transitions,
//! live concealed-syntax Markdown editing, margin comments, and ⌘K command palette.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![deny(unsafe_code)]

mod assist;
mod branching;
mod checklist;
mod comments;
mod comparison;
mod divider;
mod door;
mod editor_rules;
mod exchange;
mod feedback;
mod find;
mod finished;
mod first_page;
mod folders;
mod gaps;
mod greeting;
mod icons;
mod images;
mod ink;
mod keep_going;
mod library;
mod links;
mod margin_links;
mod markdown;
mod menubar;
mod palette_match;
mod pane;
mod platform;
mod place;
mod sessions;
mod keychain;
mod model;
mod note_links;
mod outline;
mod paper_motion;
mod paper_sheet;
mod proof;
mod prefs;
mod ribbon;
mod settings;
mod shaders;
mod slip;
mod slash;
mod spellcheck;
mod stash;
mod sync;
mod theme;
mod trash;
mod ui;
mod updates;
mod usage;
mod versions;
mod voice;
mod welcome;
mod whats_new;
mod windows;
mod workspace;

use rune::text::FontFace;
use rune::{
    Align, App, AppSpec, Color, Curve, Cursor, Cx, Easing, El, FileDialogOptions, Icon, Key, LineWidgetHeight,
    KeyEvent, PointerPress, ScrollFade, ScrollSpec, Side, Span, TextEdit, TextHighlight, Titlebar, Transition, Tx, col,
    el, icon, row, text, text_input,
};

use crate::comments::MarginKey;
use crate::exchange::ExportFormat;
use crate::sessions::{session_menu, session_overlay, session_status, SessionModal};
use crate::sync::ui::{sync_overlay, SyncStage};
use crate::comparison::Comparison;
use crate::editor_rules::handle_editor_key;
use crate::markdown::{current_paragraphs, style_markdown_with};
use crate::palette_match::Matched;
use crate::pane::Pane;
use crate::model::{Note, Notice, Screen, SidebarContextMenu, State, note_title_label, poll_state};
use crate::theme::{
    BUTTON_MOTION, CARD_MOTION, NEWSREADER_ITALIC, NEWSREADER_ROMAN, Paper, SIDEBAR_MOTION, serif,
    ui_font,
};
use crate::trash::should_trash_on_shortcut;

pub(crate) fn open_palette(s: &mut State) {
    s.palette_open = true;
    s.palette_query = TextEdit::new("");
    s.palette_selection = 0;
    s.sidebar_focused = false;
    s.sidebar_context_menu = None;
}

/// Whether a dialog, the palette or a context menu covers the page.
fn modal_open(s: &State) -> bool {
    s.palette_open
        || s.proof.open
        || s.links.editor.is_some()
        || s.sidebar_context_menu.is_some()
        || s.library.dialog.is_some()
        || s.library.folder_menu.is_some()
        || s.finished.menu_open
        || s.feedback.open
        || s.share.open
        || s.assist.settings.open
        || s.assist.history_open
        || s.sync.stage != SyncStage::Closed
        || s.session.modal != SessionModal::None
        || s.whats_new.open
}

fn handle_global_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // Everything is saved and on its way out.
    if s.door.is_leaving() {
        return true;
    }
    s.used();
    if s.proof.open && proof::handle_key(s, ev, tx) {
        return true;
    }
    if should_trash_on_shortcut(ev, s.sidebar_focused && !modal_open(s)) {
        if s.screen == Screen::Editor {
            s.trash_active();
        }
        return true;
    }
    // The link dialog is modal: Escape cancels it and other keys go to its field.
    if s.links.editor.is_some() {
        if ev.key == Key::Escape {
            links::cancel(s, tx);
            return true;
        }
        return false;
    }
    // Before a notes folder is chosen there is nothing to write into yet.
    if s.screen == Screen::Welcome {
        return false;
    }
    if s.screen == Screen::Editor && !s.palette_open && !s.proof.open {
        if ev.is_command('p') && ev.mods.shift && !ev.mods.alt && !platform::extra_control(ev.mods) && !modal_open(s) {
            proof::open(s, tx);
            return true;
        }
        if ev.is_command('j') && ev.mods.shift {
            s.stash_toggle(tx);
            return true;
        }
        if ev.is_command('f')
            && !ev.mods.shift
            && !ev.mods.alt
            && !s.notes.is_empty()
            && !modal_open(s)
        {
            find::open(s, tx);
            return true;
        }
        if ev.is_command('g') && !ev.mods.alt && find::handle_key(s, ev, tx) {
            return true;
        }
        if ev.is_command('k') && ev.mods.shift {
            s.add_comment_shortcut(tx);
            return true;
        }
        if ev.is_command('a') && ev.mods.shift {
            s.ask_matilde_shortcut(tx);
            return true;
        }
        if ev.is_command('t') && ev.mods.shift && !modal_open(s) {
            gaps::insert_at_caret(s, tx);
            return true;
        }
        if ev.is_command('t') && ev.mods.alt && !modal_open(s) {
            gaps::next(s, tx);
            return true;
        }
        if ev.is_command('r') && ev.mods.shift && !modal_open(s) {
            ribbon::leave(s, tx);
            return true;
        }
        if ev.is_command('b') && ev.mods.shift {
            s.branch_active();
            return true;
        }
        if !modal_open(s) && s.notes.get(s.active).is_some_and(|note| note.body.focused) {
            if ev.is_command('v') && ev.mods.alt && !ev.mods.shift && !platform::extra_control(ev.mods) {
                versions::try_another_version(s, tx, None);
                return true;
            }
            if ev.mods.cmd && ev.mods.alt && !ev.mods.shift && !platform::extra_control(ev.mods) {
                match ev.key {
                    Key::Left => {
                        versions::flip_at_caret(s, tx, -1);
                        return true;
                    }
                    Key::Right => {
                        versions::flip_at_caret(s, tx, 1);
                        return true;
                    }
                    _ => {}
                }
            }
        }
    }
    if ev.is_command('[') && !ev.mods.shift && !ev.mods.alt && !modal_open(s) && s.can_go_back() {
        note_links::go_back(s, tx);
        return true;
    }
    if ev.is_command('k') && !ev.mods.shift {
        // As on the Mac: ⌘K opens the palette everywhere except over selected writing, where it
        // adds or edits a link.
        if s.screen == Screen::Editor
            && !s.palette_open
            && !modal_open(s)
            && links::shortcut_targets_link(s)
            && links::begin_from_shortcut(s, tx)
        {
            return true;
        }
        if s.palette_open {
            s.palette_open = false;
        } else {
            open_palette(s);
        }
        return true;
    }
    if s.palette_open {
        let plain = !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift;
        match ev.key {
            Key::Escape => {
                s.palette_open = false;
                return true;
            }
            Key::Up if plain => {
                palette_move(s, tx, -1);
                return true;
            }
            Key::Down if plain => {
                palette_move(s, tx, 1);
                return true;
            }
            Key::Enter if plain => {
                palette_run_selected(s, tx);
                return true;
            }
            _ => {}
        }
    }
    if ev.is_command(',') && !ev.mods.shift && !ev.mods.alt && !platform::extra_control(ev.mods) {
        s.open_settings();
        return true;
    }
    if ev.is_command('\\') {
        s.sidebar_open = !s.sidebar_open;
        return true;
    }
    if ev.is_command('n') && ev.mods.shift {
        open_window(s, None);
        return true;
    }
    if ev.is_command('n') {
        s.create_note(tx);
        return true;
    }
    if ev.is_command('s') {
        s.flush_active();
        return true;
    }
    if ev.key == Key::Enter && s.screen == Screen::Welcome && !modal_open(s) {
        s.start_writing(tx);
        return true;
    }
    // A menu at the caret goes first; otherwise Escape would leave the page underneath it.
    if ev.key == Key::Escape && s.screen == Screen::Editor && !modal_open(s) && !s.notes.is_empty() {
        let active = s.active;
        if note_links::handle_key(s, ev, tx) || slash::handle_key(&mut s.slash, &mut s.notes[active].body, ev) {
            return true;
        }
    }
    if ev.key == Key::Escape {
        if s.library.dialog.is_some() {
            s.close_library_dialog();
            return true;
        }
        if s.library.folder_menu.is_some() {
            s.library.folder_menu = None;
            return true;
        }
        if s.sidebar_context_menu.is_some() {
            s.sidebar_context_menu = None;
            return true;
        }
        if s.feedback.open {
            s.feedback.dismiss();
            return true;
        }
        if s.share.open {
            s.share.dismiss();
            return true;
        }
        if s.find.open {
            find::close(s, tx);
            return true;
        }
        if s.assist_menu_open || s.more_menu_open || s.session.menu_open {
            s.assist_menu_open = false;
            s.more_menu_open = false;
            s.session.menu_open = false;
            return true;
        }
        if s.stash.is_open {
            s.stash_close(tx);
            return true;
        }
        if s.assist.open_margin.is_some() {
            s.close_margin();
            tx.focus(format!("body-{}", s.notes[s.active].id), false);
            return true;
        }
        if s.switcher_open {
            s.switcher_open = false;
            return true;
        }
        if s.screen == Screen::Editor {
            s.go_home();
            return true;
        }
    }
    false
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = s.theme_override.unwrap_or_else(|| cx.system_dark());
    let p = Paper::of(dark);
    platform::look(cx.chrome_insets().trailing);
    // The Windows window buttons follow the paper, not the system's light or dark mode.
    cx.caption_color(p.ink);
    if s.slip_scene.is_some() {
        return crate::slip::scene_view(s, cx);
    }
    s.paper_motion.look(cx.window_size().1, cx.is_reduced_motion());
    s.door.look(p.bg);
    let content = match s.screen {
        Screen::Welcome => welcome::welcome_view(s, p, dark),
        Screen::Home => home_view(s, cx, p),
        Screen::Editor if !s.notes.is_empty() => editor_view(s, cx, p),
        Screen::Editor => home_view(s, cx, p),
    };

    let mut root = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(if s.is_see_through() { Color::TRANSPARENT } else { p.bg })
        .on_key_preview(handle_global_key)
        .on_pointer_move(|s: &mut State, at: PointerPress| {
            versions::pointer_moved(s, at.x, at.y);
        })
        .on_spellcheck(s.spellcheck, |s: &mut State, on, _tx| {
            let mut prefs = s.prefs.clone();
            prefs.spellcheck = on;
            s.set_prefs(prefs);
            s.save_prefs();
            s.post_change(windows::Change::Preferences(s.prefs.clone()));
        })
        .child(paper_motion::ready())
        .child(door::stir(s, p.bg))
        .child(content);

    // Floating editor chrome: the selection pill and slash menu are overlay layers anchored to
    // the live caret/selection rectangles in window points, so they never shift the writing.
    let modal_open = modal_open(s);
    if !modal_open && s.screen == Screen::Editor && !s.notes.is_empty() {
        if let Some(pill) = assist::selection_pill(s, cx, p) {
            root = root.child(pill);
        }
        if let Some(menu) = note_links::floating_menu(s, cx, p) {
            root = root.child(menu);
        } else if let Some(menu) = slash::floating_menu(s, cx, p) {
            root = root.child(menu);
        }
        if let Some(card) = note_links::card(s, cx, p) {
            root = root.child(card);
        }
        if let Some(control) = versions::floating_control(s, cx, p) {
            root = root.child(control);
        }
    }

    if s.proof.open {
        root = root.child(proof::overlay(s, cx, p, dark));
    }

    if let Some(menu) = s.sidebar_context_menu {
        if menu.note_index < s.notes.len() {
            root = root.child(sidebar_context_menu_overlay(s, menu, p));
        }
    }
    if let Some(menu) = &s.library.folder_menu {
        root = root.child(library::folder_menu_overlay(s, menu, p));
    }
    if let Some(menu) = finished::filter_menu(s, cx, p) {
        root = root.child(menu);
    }
    if let Some(dialog) = library::dialog_overlay(s, p, dark) {
        root = root.child(dialog);
    }
    if s.palette_open {
        root = root.child(palette_overlay(s, p, dark));
    }
    if s.assist.settings.open {
        root = root.child(settings::settings_modal(s, p, dark));
    }
    if s.assist.history_open {
        root = root.child(assist::history_modal(s, p, dark));
    }
    if s.sync.stage != SyncStage::Closed {
        root = root.child(sync_overlay(&s.sync, cx.is_reduced_motion(), p, dark));
    }
    if s.session.modal != SessionModal::None {
        root = root.child(session_overlay(s, p, dark));
    }
    if s.feedback.open {
        root = root.child(feedback::feedback_modal(s, p, dark));
    }
    if s.share.open {
        root = root.child(margin_links::modal(s, p, dark));
    }
    if s.whats_new.open {
        root = root.child(whats_new::modal(s, p, dark));
    }
    if s.links.editor.is_some() {
        root = root.child(links::dialog(s, p, dark));
    }
    if let Some(notice) = &s.notice {
        root = root.child(notice_toast(notice, s.sidebar_open, p));
    }

    root
}

/// A small paper card at the bottom of the page, centred on the writing rather than the window.
fn notice_toast(notice: &Notice, sidebar_open: bool, p: Paper) -> El {
    let (glyph, tint): (&'static Icon, Color) = if notice.error {
        (&icons::ALERT_CIRCLE, p.accent)
    } else {
        (&icons::CHECK, p.muted)
    };
    row()
        .key("notice-toast")
        .w_full()
        .h_full()
        .pl(if sidebar_open { SIDEBAR_WIDTH + 24.0 } else { 24.0 })
        .pr(24.0)
        .pb(24.0)
        .items_end()
        .justify_center()
        .absolute(0.0, 0.0)
        .instant_entrances()
        .instant_changes()
        .transition(Transition::opacity().combined(Transition::offset(0.0, 6.0)))
        .transition_motion(
            Curve::tween(0.16, Easing::EASE_OUT),
            Curve::tween(0.14, Easing::EASE_IN),
        )
        .child(
            row()
                .key("notice-card")
                .max_w(440.0)
                .min_w(0.0)
                .pl(12.0)
                .pr(16.0)
                .py(9.0)
                .gap(8.0)
                .center_y()
                .radius(ui::RADIUS_LG)
                .fill(p.card)
                .border(1.0, p.ink.alpha(0.10))
                .shadow(3.0, 12.0, p.shadow.alpha(0.10))
                .child(icon(glyph, 15.0).color(tint))
                .child(
                    text(notice.message.clone())
                        .font(ui_font(12.5, 500.0))
                        .color(p.ink)
                        .min_w(0.0)
                        .wrap()
                        .max_lines(2),
                ),
        )
}

fn home_view(s: &State, cx: &Cx<State>, p: Paper) -> El {
    // The same outer shell and sidebar key as the editor so switching between Home and a note
    // leaves the sidebar steady in place.
    row()
        .key("workspace-shell")
        .w_full()
        .h_full()
        .child(sidebar_view(s, p))
        .child(home_stage(s, None, paper_motion::over(s, cx, p, ribbon::is_dark(p)), p))
}

/// Home beside the sidebar. A note that is only just being made has no card yet.
fn home_stage(s: &State, unborn: Option<usize>, over: Option<El>, p: Paper) -> El {
    let drag_bar = el().key("home-drag").w_full().h(42.0).window_drag();
    let collapsed_controls = if s.sidebar_open {
        row()
    } else {
        row()
            .key("home-collapsed-controls")
            .gap(2.0)
            .child(icon_button(
                &icons::SEARCH,
                "Search · ⌘K",
                30.0,
                18.0,
                p,
                |s, _tx| open_palette(s),
            ))
            .child(icon_button(
                &icons::SIDEBAR,
                "Show sidebar · ⌘\\",
                30.0,
                18.0,
                p,
                |s, _tx| s.sidebar_open = true,
            ))
    };
    let top_controls = if s.sidebar_open {
        el()
    } else {
        el()
            .key("home-top-controls")
            .w_full()
            .h(42.0)
            .pl(platform::leading_room(78.0))
            .pr(16.0)
            .center_y()
            .absolute(0.0, 0.0)
            .child(collapsed_controls)
    };

    let date = text(greeting::today())
        .font(ui_font(12.5, 500.0).tracking(0.4))
        .color(p.muted);

    let greeting = text(greeting::line())
        .font(serif(38.0, 500.0, 46.0))
        .color(p.ink);

    let new_btn = el()
        .key("home-new-note")
        .px(18.0)
        .py(9.0)
        .radius(999.0)
        .fill(p.button_bg)
        .hover(p.button_bg.alpha(0.88))
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State, tx: &mut Tx| s.create_note(tx))
        .child(
            text("New Note")
                .font(ui_font(13.5, 500.0))
                .color(p.button_ink),
        );

    let hero = col()
        .w_full()
        .grow(1.0)
        .center()
        .gap(18.0)
        .pb(20.0)
        .child(col().center().gap(14.0).child(date).child(greeting))
        .child(new_btn)
        .children(finished::this_year(s, p))
        .children(usage::ask(s, p));

    // Three fanned cards rising up from the bottom edge
    let angles: [f32; 3] = [-0.055, 0.0, 0.055];
    let lift_y: [f32; 3] = [28.0, 6.0, 28.0];

    let mut fan = row()
        .key("home-fan")
        .justify_center()
        .items_end()
        .gap(-18.0);
    for (slot, idx) in s.home_notes(unborn).into_iter().enumerate() {
        let note = &s.notes[idx];
        let title_str = note.title.text.to_string();
        let preview = plain_preview(&note.body.text, 150);

        let card_content = col()
            .w_full()
            .h_full()
            .padding(24.0)
            .gap(10.0)
            .child(
                text(if title_str.is_empty() {
                    "Untitled".into()
                } else {
                    title_str
                })
                .font(serif(20.0, 600.0, 25.0))
                .color(p.ink)
                .w_full()
                .wrap()
                .max_lines(2),
            )
            .children(s.ribbons.of(note).and_then(|ribbon| ribbon::line(ribbon, p)))
            .child(
                text(preview)
                    .font(serif(14.0, 400.0, 21.0))
                    .color(p.muted)
                    .w_full()
                    .wrap()
                    .max_lines(4)
                    .grow(1.0),
            )
            .child(
                text(note.edited.clone())
                    .font(ui_font(11.5, 400.0))
                    .color(p.muted.alpha(0.75)),
            );

        let card = col()
            .key(format!("card-{}", note.id));
        // Beneath a new sheet the cards only lie there.
        let card = if unborn.is_some() { card } else { card.matched(format!("note-surface-{}", note.id)) };
        let card = card
            .w(290.0)
            .h(255.0)
            .radius(14.0)
            .fill(p.card)
            .border(1.0, p.hairline)
            .shadow(14.0, 32.0, p.shadow)
            .rotate(angles[slot])
            .offset(0.0, lift_y[slot])
            .hover_scale(1.02)
            .press_scale(0.99)
            .motion(CARD_MOTION)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.open_note(idx))
            .clip_rounded(14.0)
            .child(shaders::paper_surface(
                format!("card-paper-{}", note.id),
                p.card,
                p.preset,
                true,
            ))
            .child(card_content)
            .children(s.ribbons.of(note).map(|_| ribbon::hanging(p).absolute(248.0, 0.0)));

        fan = fan.child(card);
    }

    // Headroom above the tallest, rotated and hover-lifted card, while the bottom edge stays
    // flush with the window so the cards rise cleanly out of it.
    let fan_wrap = el().w_full().h(300.0).clip_y().child(fan.w_full());

    let mut stage = col()
        .key("home-stage")
        .transition(Transition::none())
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .child(shaders::paper_surface(
            "home-paper",
            p.bg,
            p.preset,
            false,
        ))
        .child(drag_bar)
        .child(hero)
        .child(fan_wrap);
    if let Some(slips) = crate::slip::home_slips(s, p) {
        stage = stage.child(slips);
    }
    stage.children(over).child(top_controls)
}

/// Leave images out and keep only the words of links: `[words](address)` becomes `words`.
fn without_link_syntax(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(middle) = rest.find("](") {
        // The nearest bracket opens the link, so a checkbox before it stays apart.
        let Some(open) = rest[..middle].rfind('[') else { break };
        let Some(close) = rest[middle..].find(')').map(|end| middle + end) else { break };
        let image = rest[..open].ends_with('!');
        out.push_str(&rest[..open - usize::from(image)]);
        if !image {
            out.push_str(&rest[open + 1..middle]);
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// Strip Markdown syntax symbols for a clean card preview excerpt.
fn plain_preview(md: &str, max_chars: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in md.lines() {
        let words = without_link_syntax(&gaps::without_brackets(line));
        // An image on its own line leaves nothing behind, and blank lines never pile up.
        let blank = words.trim().is_empty();
        if blank && lines.last().is_none_or(|last| last.trim().is_empty()) {
            continue;
        }
        lines.push(words);
    }
    let cleaned = lines
        .join("\n")
        .replace("**", "")
        .replace('*', "")
        .replace('`', "")
        .replace("## ", "")
        .replace("# ", "")
        .replace("> ", "")
        .replace("- [x] ", "")
        .replace("- [ ] ", "");
    cleaned.chars().take(max_chars).collect()
}

/// One line of a note as it reads on the page, without its Markdown marks.
fn plain_line(line: &str) -> String {
    let plain = plain_preview(line.trim(), usize::MAX);
    let plain = plain.trim_start_matches('#').trim();
    plain.strip_prefix("- ").or_else(|| plain.strip_prefix("+ ")).unwrap_or(plain).to_string()
}

/// Sidebar subtitle: how the note begins, on one line. Reads only as far as it needs, since
/// every row asks again while you type.
fn sidebar_excerpt(md: &str) -> String {
    const ENOUGH: usize = 90;
    let mut out = String::new();
    for line in md.lines() {
        let line = line.trim();
        let fence = line.starts_with("```");
        let divider = line.len() >= 3 && line.chars().all(|c| matches!(c, '-' | '*' | '_' | ' '));
        if line.is_empty() || fence || divider {
            continue;
        }
        // One paragraph can be the whole note.
        let start: String = line.chars().take(ENOUGH * 4).collect();
        let plain: String = plain_line(&start).chars().take(ENOUGH).collect();
        for word in plain.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
        if out.chars().count() >= ENOUGH {
            break;
        }
    }
    if out.is_empty() { "No text yet".into() } else { out }
}

fn editor_view(s: &State, cx: &Cx<State>, p: Paper) -> El {
    let active_idx = s.active.min(s.notes.len().saturating_sub(1));
    let active_note = &s.notes[active_idx];

    let sidebar = sidebar_view(s, p);

    let mut screen = row()
        .key("workspace-shell")
        .w_full()
        .h_full()
        .child(sidebar)
        .child(paper_stage(s, cx, active_idx, active_note, p));

    if s.comparison.is_some() {
        screen = screen.child(comparison_pane(s, cx, p));
    }
    screen
}

const SIDEBAR_WIDTH: f32 = 252.0;
/// The row of buttons at the sidebar's foot, which the notes fade out under.
const SIDEBAR_FOOTER: f32 = 40.0;

fn sidebar_view(s: &State, p: Paper) -> El {
    let active_family = s
        .notes
        .get(s.active)
        .map(|note| note.family_key())
        .unwrap_or_default();
    let sidebar_w = if s.sidebar_open { SIDEBAR_WIDTH } else { 0.0 };
    let mut sidebar_list = col()
        .key("sidebar-list")
        .w_full()
        .h_full()
        .gap(2.0)
        .px(8.0)
        // The last note scrolls clear of the buttons it otherwise passes under.
        .pb(SIDEBAR_FOOTER + 12.0)
        // Right-clicking the empty space below the notes offers the same as "Documents".
        .on_secondary_press(|s: &mut State, pt: PointerPress, _tx: &mut Tx| {
            open_folder_menu(s, "", pt)
        });
    // What stays put while the notes scroll.
    let sidebar_head = col()
        .key("sidebar-head")
        .w_full()
        .gap(2.0)
        .px(8.0)
        .pt(4.0)
        .pb(2.0)
        .child(sidebar_nav_row(
            "sb-home",
            &icons::HOME,
            "Home",
            "",
            s.screen == Screen::Home,
            p,
            |s, _tx| s.go_home(),
        ))
        .child(sidebar_nav_row(
            "sb-new-note",
            &icons::EDIT,
            "New note",
            "⌘N",
            false,
            p,
            |s, tx| {
                s.sidebar_focused = true;
                s.create_note(tx);
                tx.instant();
            },
        ));
    let mut documents_header = section_row(
        "folder-row-top",
        s.library.drop_target.as_deref() == Some(""),
        0.0,
        p,
    )
    .on_secondary_press(|s: &mut State, pt: PointerPress, _tx: &mut Tx| open_folder_menu(s, "", pt))
    .child(section_label(s.finished.filter.heading(), p).grow(1.0))
    .child(finished::filter_button(s, p))
    .child(section_action(
        &icons::FOLDER_PLUS,
        "New Folder",
        p,
        |s: &mut State, _tx: &mut Tx| s.open_new_folder_dialog(""),
    ));
    documents_header = library::accept_note_drop(documents_header, "");
    let sidebar_head = sidebar_head.child(documents_header);
    sidebar_list = sidebar_list.children(finished::nothing_listed(s, p));
    for folder in &s.sidebar_folders() {
        let collapsed = s.is_folder_collapsed(folder);
        if !folder.is_empty() {
            sidebar_list = sidebar_list.child(folder_header(s, folder, collapsed, p));
        }
        if collapsed {
            continue;
        }
        let indent = folder_indent(folder);
        for (main_index, count) in s.families_in_folder(folder) {
            let note = &s.notes[main_index];
            sidebar_list = sidebar_list.child(sidebar_family_row(
                main_index,
                note,
                count,
                s.sealed_draft(main_index).is_some(),
                s.screen == Screen::Editor && note.family_key() == active_family,
                indent,
                p,
            ));
        }
    }

    let sidebar_top = row()
        .w_full()
        .h(42.0)
        .pl(platform::leading_room(86.0))
        .pr(10.0)
        .center_y()
        .justify_between()
        .window_drag()
        .child(icon_button(
            &icons::SEARCH,
            "Search · ⌘K",
            30.0,
            18.0,
            p,
            |s, _tx| open_palette(s),
        ))
        .child(icon_button(
            &icons::SIDEBAR,
            "Hide sidebar · ⌘\\",
            30.0,
            18.0,
            p,
            |s, _tx| s.sidebar_open = !s.sidebar_open,
        ));

    let dark = p.preset == shaders::PaperPreset::Sumi;
    let settings_button = row()
        .key("sidebar-settings")
        .h(28.0)
        .px(7.0)
        .gap(6.0)
        .center_y()
        .radius(7.0)
        .hover(p.ink.alpha(0.06))
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label("Settings")
        .help("Settings")
        .on_press(|s: &mut State, _tx: &mut Tx| s.open_settings())
        .child(icon(&icons::SETTINGS, 15.0).color(p.muted.alpha(0.85)))
        .child(
            text("Settings")
                .font(ui_font(12.0, 500.0))
                .color(p.muted),
        );
    let sidebar_footer = row()
        .key("sidebar-footer")
        .w_full()
        .h(SIDEBAR_FOOTER)
        .px(10.0)
        // The notes fading out underneath still scroll here, but never take a click.
        .wheel_passes_below()
        .on_press(|_s: &mut State, _tx: &mut Tx| {})
        .center_y()
        .justify_between()
        .child(settings_button)
        .child(
            row()
                .center_y()
                .gap(2.0)
                .child(icon_button(
                    &icons::MESSAGE_2,
                    "Send Feedback…",
                    28.0,
                    15.5,
                    p,
                    |s, _tx| s.open_feedback(),
                ))
                .child(icon_button(
                    &icons::CLOUD_LOCK,
                    "Cloud Sync",
                    28.0,
                    15.5,
                    p,
                    |s, _tx| s.sync.open(),
                ))
                .child(icon_button(
                    if dark { &icons::SUN } else { &icons::MOON },
                    if dark {
                        "Switch to light paper"
                    } else {
                        "Switch to dark paper"
                    },
                    28.0,
                    15.5,
                    p,
                    move |s, _tx| {
                        s.toggle_appearance(dark);
                    },
                )),
        );

    let mut sidebar = col()
        .key("sidebar")
        .w(sidebar_w)
        .h_full()
        .clip_x()
        .fill(if s.library.drop_files_over {
            p.accent.alpha(0.05)
        } else {
            p.sidebar
        })
        .motion(SIDEBAR_MOTION)
        .child(sidebar_top)
        .child(sidebar_head)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(
                    sidebar_list
                        .scroll(ScrollSpec::default())
                        .scroll_fade(
                            ScrollFade::strength(22.0)
                                .blur(6.0)
                                .with_end(ScrollFade::strength(SIDEBAR_FOOTER * 2.0).blur(12.0)),
                        ),
                )
                .child(
                    col()
                        .w_full()
                        .h_full()
                        .absolute(0.0, 0.0)
                        .justify_end()
                        .child(sidebar_footer),
                ),
        );
    sidebar = library::accept_file_import(sidebar);
    sidebar.child(sidebar_fold(dark))
}

/// The page's soft shadow on the sidebar's edge, as if the page lay on top: the Mac app's fold.
fn sidebar_fold(dark: bool) -> El {
    const WIDTH: f32 = 9.0;
    let shade = |light: f32, deep: f32| {
        if dark { Color::BLACK.alpha(deep) } else { Color::srgba_u8(56, 36, 18, 255).alpha(light) }
    };
    row()
        .key("sidebar-fold")
        .w(WIDTH + 1.0)
        .h_full()
        .absolute(SIDEBAR_WIDTH - WIDTH - 1.0, 0.0)
        .child(el().w(WIDTH).h_full().linear_gradient(
            std::f32::consts::FRAC_PI_2,
            [(0.0, shade(0.0, 0.0)), (0.55, shade(0.012, 0.05)), (1.0, shade(0.055, 0.18))],
        ))
        .child(el().w(1.0).h_full().fill(shade(0.09, 0.20)))
}

/// How far a folder's rows step in: subfolders sit a little to the right of the folder they are in.
const FOLDER_INDENT: f32 = 12.0;

fn folder_indent(folder: &str) -> f32 {
    // Deep trees stop stepping in, so names keep their room.
    folder.matches('/').count().min(5) as f32 * FOLDER_INDENT
}

fn open_folder_menu(s: &mut State, folder: &str, at: PointerPress) {
    s.sidebar_context_menu = None;
    s.sidebar_focused = true;
    s.library.folder_menu = Some(library::FolderMenu { folder: folder.to_string(), x: at.x, y: at.y });
}

/// The one look of every section row in the sidebar, "Documents" and folders alike. Its height is
/// fixed, so nothing below moves when its controls appear.
fn section_row(key: impl Into<String>, drop_target: bool, indent: f32, p: Paper) -> El {
    row()
        .key(key.into())
        .w_full()
        .h(28.0)
        .mt(6.0)
        .pl(8.0 + indent)
        .pr(3.0)
        .gap(2.0)
        .center_y()
        .radius(6.0)
        .fill(if drop_target { p.accent.alpha(0.10) } else { Color::TRANSPARENT })
}

fn section_label(name: &str, p: Paper) -> El {
    text(name.to_string()).font(ui_font(11.0, 600.0)).color(p.muted).min_w(0.0).truncate()
}

fn section_action(
    glyph: &'static Icon,
    label: &str,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    icon_button(glyph, label, 24.0, 15.0, p, on_press)
}

fn folder_header(s: &State, folder: &str, collapsed: bool, p: Paper) -> El {
    let name = folder.rsplit('/').next().unwrap_or(folder);
    let hovered = s.hover_folder.as_deref() == Some(folder);
    let toggled = folder.to_string();
    let mut toggle = row()
        .key(format!("folder-toggle-{folder}"))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .center_y()
        .gap(3.0)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(format!("{name}, {}", if collapsed { "closed" } else { "open" }))
        .on_press(move |s: &mut State| {
            s.sidebar_focused = true;
            s.toggle_folder(&toggled);
        })
        .child(section_label(name, p));
    // A closed folder always shows its arrow; an open one only under the pointer.
    if collapsed || hovered {
        let glyph = if collapsed { &icons::CHEVRON_RIGHT } else { &icons::CHEVRON_DOWN };
        toggle = toggle.child(icon(glyph, 12.0).color(p.muted.alpha(0.75)));
    }

    let hover_key = folder.to_string();
    let menu_folder = folder.to_string();
    let mut header = section_row(
        format!("folder-row-{folder}"),
        s.library.drop_target.as_deref() == Some(folder),
        folder_indent(folder),
        p,
    )
    .on_hover_change(move |s: &mut State, inside, _tx| {
        if inside {
            s.hover_folder = Some(hover_key.clone());
        } else if s.hover_folder.as_deref() == Some(hover_key.as_str()) {
            s.hover_folder = None;
        }
    })
    .on_secondary_press(move |s: &mut State, pt: PointerPress, _tx: &mut Tx| {
        open_folder_menu(s, &menu_folder, pt)
    })
    .child(toggle);

    if hovered {
        let target = folder.to_string();
        header = header.child(
            section_action(
                &icons::PLUS,
                &format!("New note in {name}"),
                p,
                move |s: &mut State, tx: &mut Tx| {
                    s.sidebar_focused = true;
                    s.create_note_in_folder(&target, tx);
                },
            )
            .key(format!("folder-add-{folder}")),
        );
    }
    library::accept_note_drop(header, folder)
}

fn sidebar_family_row(
    index: usize,
    note: &Note,
    branch_count: usize,
    finished: bool,
    selected: bool,
    indent: f32,
    p: Paper,
) -> El {
    let title = note_title_label(&note.title.text);
    let subtitle = sidebar_excerpt(&note.body.text);
    let mut title_row = row().w_full().center_y().gap(6.0).child(
        text(title)
            .font(ui_font(13.0, if selected { 600.0 } else { 500.0 }))
            .color(if finished && !selected { p.ink.alpha(0.72) } else { p.ink })
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if finished {
        title_row = title_row.child(finished::mark(p));
    }
    if branch_count > 1 {
        title_row = title_row.child(
            text(branch_count.to_string())
                .font(ui_font(10.5, 500.0))
                .color(p.muted)
                .px(5.5)
                .py(1.0)
                .radius(999.0)
                .fill(p.ink.alpha(0.06)),
        );
    }
    let row = col()
        .key(format!("sb-note-{}", note.id))
        .w_full()
        .pl(8.0 + indent)
        .pr(8.0)
        .py(6.0)
        .gap(3.0)
        .radius(8.0)
        .fill(if selected {
            p.ink.alpha(0.07)
        } else {
            Color::TRANSPARENT
        })
        .hover(p.ink.alpha(0.045))
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.sidebar_context_menu = None;
            if tx.mods().cmd {
                open_window(s, Some(index));
                return;
            }
            s.sidebar_focused = true;
            s.open_note(index);
            // Release any focused editor field so ⌘⌫ targets the sidebar selection.
            tx.blur();
            // Note switches snap immediately, like the Mac app: no crossfade or layout glide.
            tx.instant();
        })
        .on_secondary_press(move |s: &mut State, pt: PointerPress, tx: &mut Tx| {
            s.sidebar_focused = true;
            s.assist_menu_open = false;
            s.more_menu_open = false;
            s.session.menu_open = false;
            s.switcher_open = false;
            s.library.folder_menu = None;
            s.sidebar_context_menu = Some(SidebarContextMenu {
                note_index: index,
                x: pt.x,
                y: pt.y,
            });
            tx.blur();
        })
        .child(title_row)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(subtitle)
                        .font(ui_font(12.0, 400.0))
                        .color(p.muted)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    text(note.edited.clone())
                        .font(ui_font(11.5, 400.0))
                        .color(p.muted),
                ),
        );
    library::note_drag_source(row, index)
}

fn sidebar_context_menu_overlay(s: &State, menu: SidebarContextMenu, p: Paper) -> El {
    let target = menu.note_index;
    let note = &s.notes[target];
    let selected = s.screen == Screen::Editor && target == s.active;
    let current_folder = note.folder.clone();
    let full_path = s.note_full_path(target);

    let mut card = ui::popover_card(224.0, p)
        .key("sidebar-context-menu")
        .on_press(|_s: &mut State, _tx: &mut Tx| {})
        .child(ui::menu_row(
            "Open in New Window",
            "",
            false,
            p,
            move |s, _tx| {
                s.sidebar_context_menu = None;
                open_window(s, Some(target));
            },
        ))
        .child(ui::menu_row(
            "Branch Draft",
            if selected { "⇧⌘B" } else { "" },
            false,
            p,
            move |s, _tx| {
                s.sidebar_context_menu = None;
                s.branch_note(target);
            },
        ))
        .child(ui::menu_row("Rename\u{2026}", "", false, p, move |s, _tx| {
            s.sidebar_context_menu = None;
            s.open_rename_note_dialog(target);
        }))
        .child(ui::menu_row("Duplicate", "", false, p, move |s, _tx| {
            s.sidebar_context_menu = None;
            s.duplicate_note(target);
        }));
    // A note with several drafts is finished when one of them is.
    let sealed = s.sealed_draft(target);
    if sealed.is_some() || finished::can_finish(note) {
        let title = if sealed.is_some() { finished::REOPEN } else { finished::FINISH };
        card = card.child(ui::menu_row(title, "", false, p, move |s, tx| {
            s.sidebar_context_menu = None;
            finished::toggle_note(s, sealed.unwrap_or(target), tx);
        }));
    }

    if s.screen == Screen::Editor && target != s.active {
        card = card.child(ui::menu_row(
            "Compare Side by Side",
            "",
            false,
            p,
            move |s, _tx| {
                s.sidebar_context_menu = None;
                s.open_comparison_for(target);
            },
        ));
    }

    let move_targets: Vec<String> = s
        .folders
        .iter()
        .filter(|folder| folder.as_str() != current_folder.as_str())
        .cloned()
        .collect();
    if !move_targets.is_empty() {
        card = card
            .child(ui::menu_divider(p))
            .child(ui::menu_section_header("MOVE TO", p));
        for dest in move_targets {
            let label = if dest.is_empty() {
                "Documents".to_string()
            } else {
                dest.clone()
            };
            card = card.child(ui::menu_row(
                &label,
                "",
                false,
                p,
                move |s, _tx| {
                    s.sidebar_context_menu = None;
                    s.move_note_to_folder(target, &dest);
                },
            ));
        }
    }

    card = card.child(ui::menu_divider(p));
    #[cfg(any(target_os = "macos", windows))]
    if full_path.is_some() {
        card = card.child(ui::menu_row(
            platform::REVEAL,
            "",
            false,
            p,
            move |s, tx| {
                s.sidebar_context_menu = None;
                s.reveal_note(target, tx);
            },
        ));
    }
    card = card.child(ui::menu_row(
        "Copy Markdown",
        "",
        false,
        p,
        move |s, tx| {
            s.sidebar_context_menu = None;
            if let Some(note) = s.notes.get(target) {
                tx.copy(note.body.text.clone());
                s.set_notice("Copied Markdown");
            }
        },
    ));
    if let Some(path) = full_path {
        card = card.child(ui::menu_row(
            "Copy Path",
            "",
            false,
            p,
            move |s, tx| {
                s.sidebar_context_menu = None;
                tx.copy(path.clone());
                s.set_notice("Copied path");
            },
        ));
    }

    card = card.child(ui::menu_divider(p)).child(ui::menu_row(
        platform::TRASH,
        if selected { "⌘⌫" } else { "" },
        true,
        p,
        move |s, _tx| {
            s.sidebar_context_menu = None;
            s.trash_note(target);
        },
    ));

    let positioned = card
        .anchored_rect([menu.x, menu.y, 1.0, 1.0], Side::Bottom, Align::Start, 0.0)
        .anchored_in("root")
        .anchored_margin(8.0);

    ui::floating(el())
        .key("sidebar-context-backdrop")
        .w_full()
        .h_full()
        .absolute(0.0, 0.0)
        .on_press(|s: &mut State, _tx: &mut Tx| {
            s.sidebar_context_menu = None;
        })
        .on_secondary_press(|s: &mut State, _pt: PointerPress, _tx: &mut Tx| {
            s.sidebar_context_menu = None;
        })
        .child(positioned)
}

/// The draft switcher above the title; nothing when the note has a single draft.
fn draft_controls(s: &State, active_idx: usize, active_note: &Note, p: Paper) -> Option<El> {
    let family_key = active_note.family_key();
    let members = s.family_indices(&family_key);
    let count = members.len();
    if count < 2 {
        return None;
    }
    let position = members
        .iter()
        .position(|member| *member == active_idx)
        .unwrap_or(0)
        + 1;
    let label = format!("Draft {position} of {count}");
    let open = s.switcher_open;

    let switcher = el()
        .key("draft-switcher")
        // No side padding, so the label starts on the same edge as the title.
        .py(4.0)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| {
            if s.notes.len() > 1 {
                let current = s.active.min(s.notes.len().saturating_sub(1));
                let key = s.notes[current].family_key();
                if s.family_indices(&key).len() > 1 {
                    s.switcher_open = !s.switcher_open;
                }
            }
        })
        .child(
            row()
                .center_y()
                .gap(4.0)
                .child(text(label).font(ui_font(12.0, 500.0)).color(p.muted))
                .child(
                    text(if open { "▴" } else { "▾" })
                        .font(ui_font(9.0, 500.0))
                        .color(p.muted.alpha(0.75)),
                ),
        );

    let mut controls = col()
        .key("draft-controls")
        .w_full()
        .gap(8.0)
        .pb(4.0)
        .child(row().w_full().child(switcher));

    if open {
        let mut list = ui::menu_shadow(ui::floating(col()), p)
            .key("draft-switcher-list")
            .w_full()
            .padding(6.0)
            .gap(2.0)
            .radius(10.0)
            .fill(p.card)
            .border(1.0, p.ink.alpha(0.11));
        for member in members {
            let note = &s.notes[member];
            let is_current = member == active_idx;
            let title = note_title_label(&note.title.text);
            list = list.child(
                row()
                    .key(format!("switcher-row-{member}"))
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .px(8.0)
                    .py(6.0)
                    .radius(6.0)
                    .fill(if is_current {
                        p.ink.alpha(0.06)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(p.ink.alpha(0.05))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| {
                        s.sidebar_focused = false;
                        s.open_note(member);
                    })
                    .child(
                        text(title)
                            .font(ui_font(12.5, if is_current { 600.0 } else { 400.0 }))
                            .color(p.ink)
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    )
                    .children(s.finished.is_sealed(note).then(|| finished::mark(p)))
                    .child(
                        text(if is_current { "Current" } else { "" })
                            .font(ui_font(10.5, 500.0))
                            .color(p.muted),
                    ),
            );
        }
        controls = controls.child(list);
    }
    Some(controls)
}

/// Space between paragraphs, headings and lists. It is drawn below a line and never written into
/// the Markdown; clicking it puts the caret at the end of that line.
fn paragraph_gaps(
    field: &str,
    gaps: Vec<(usize, f32)>,
    edit: impl Fn(&mut State) -> Option<&mut TextEdit> + Copy + 'static,
) -> impl Iterator<Item = (usize, LineWidgetHeight, El)> {
    let field = field.to_string();
    gaps.into_iter().enumerate().map(move |(index, (at, height))| {
        let target = field.clone();
        let space = el()
            .key(format!("{field}-gap-{index}"))
            .cursor(Cursor::Text)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if let Some(edit) = edit(s) {
                    edit.set_selection(at, at);
                    tx.focus(target.clone(), false);
                }
            });
        (at, LineWidgetHeight::Fixed(height), space)
    })
}

fn paper_stage(s: &State, cx: &Cx<State>, active_idx: usize, active_note: &Note, p: Paper) -> El {
    let title_input = text_input(
        &active_note.title,
        serif(s.prefs.title_size(), 600.0, s.prefs.title_leading()),
    )
        .key(format!("title-{}", active_note.id))
        .label("Title")
        .placeholder("Untitled", p.muted.alpha(0.5))
        .w_full()
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
        .spellcheck(s.spellcheck)
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(move |s: &mut State| &mut s.notes[active_idx].title);

    let body_caret = active_note.body.focused.then(|| active_note.body.range());
    let mut styled = style_markdown_with(&active_note.body.text, body_caret, p, s.prefs.scale());
    note_links::style(s, &active_note.body.text, &active_note.folder, &mut styled, p);
    note_links::style_query(s, &mut styled, p);
    comments::apply_highlights(&mut styled, s, active_idx, p);
    first_page::mark(s, active_note, &mut styled, p);
    // A focus session can soften every paragraph but the one being written.
    let keep = (s.session.is_active() && s.prefs.soften_paragraphs)
        .then(|| current_paragraphs(&active_note.body.text, active_note.body.range()));
    let keep_going_fade = keep_going::fade_ranges(s, active_idx);
    let gaps = styled.gaps(s.prefs.body_size(), s.prefs.body_leading());
    if let Some(keep) = &keep {
        styled.soften_outside(keep.clone(), active_note.body.text.len(), p.ink);
    }
    if !keep_going_fade.is_empty() {
        styled.fade_ranges(&keep_going_fade, p.ink);
    }
    styled
        .conceal
        .extend(images::conceal_ranges(s, Pane::Main));

    let below = finished::below(s, active_note, p);
    // The very first page asks its question and keeps everything else out of sight.
    let first = s.first_page_step(active_note).is_some();
    let body_key = format!("body-{}", active_note.id);
    let body_avail = cx
        .layout(&body_key)
        .map(|rect| rect[2] - 10.0)
        .filter(|width| width.is_finite() && *width > 80.0)
        .unwrap_or(630.0);
    let pill_images = images::inline_images(s, Pane::Main, body_avail);
    let pill_copy = images::copy_texts(s, Pane::Main);
    let body_input = text_input(
        &active_note.body,
        serif(s.prefs.body_size(), 400.0, s.prefs.body_leading()),
    )
        .key(body_key.clone())
        .label("Note body")
        .placeholder(if first { first_page::PLACEHOLDER } else { "Start writing…" }, p.muted.alpha(0.45))
        .return_inserts_newline(true)
        .spans(styled.spans)
        .conceal(styled.conceal)
        .replace_ranges(styled.replacements)
        .text_decorations(versions::decorations(s, active_idx, p))
        .spellcheck(s.spellcheck)
        .spellcheck_skip(spellcheck::skipped(&active_note.body))
        .line_widgets(
            ribbon::widget(s, active_note, p).into_iter().chain(paragraph_gaps(&body_key, gaps, move |s: &mut State| {
                s.notes.get_mut(active_idx).map(|note| &mut note.body)
            })),
        )
        .pill_inline_image(move |id| pill_images.get(id).cloned())
        .pill_style(images::pill_style(s, Pane::Main, p))
        .pill_copy_text(move |id| pill_copy.get(id).cloned())
        .text_highlights(
            comments::passage_highlights(s, active_idx, keep.as_ref(), p)
                .into_iter()
                .chain(first_page::highlight(s, active_note, p))
                .chain(checklist::marker_highlights(&body_key, &styled.checkboxes))
                .chain(divider::marker_highlights(&body_key, &styled.dividers))
                .chain(outline::marker_highlights(&body_key, &styled.headings))
                .chain(gaps::highlights(&body_key, &styled.gaps, p))
                .chain(versions::marks(s, active_idx))
                .chain(note_links::highlights(s, active_idx))
                .chain(images::selection_markers(s, Pane::Main))
                .chain(find::highlights(s, Pane::Main, p))
                .chain(proof::reveal_highlights(s, active_note.id)),
        )
        .w_full()
        // The seal stands just below the last line, however short the note is.
        .min_h(if below.is_some() { s.prefs.body_leading() } else { 520.0 })
        .color(p.ink)
        .caret(p.accent, images::selection_color(s, Pane::Main, p))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.close_margin();
                s.sidebar_focused = false;
            }
        })
        .on_edit(move |s: &mut State| &mut s.notes[active_idx].body)
        .on_pointer_move_local({
            let id = active_note.id;
            move |_s: &mut State, at, tx| note_links::pointer_moved(id, at, tx)
        })
        .on_hover_change(|s: &mut State, over, tx| {
            if over { tx.live_only() } else { note_links::pointer_left(s, tx) }
        })
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            note_links::typed(s);
            note_links::edited(s);
            find::refresh(s, tx);
            images::edited(s);
        })
        .on_input_selection(|s: &mut State, _tx: &mut Tx| images::apply_marks(s))
        .on_pill_press(|s: &mut State, id, _press, tx: &mut Tx| {
            images::press(s, Pane::Main, id, tx)
        })
        .on_input_press(|s: &mut State, press, tx: &mut Tx| {
            links::press_open_link(s, Pane::Main, press, tx)
        })
        .on_input_paste(|s: &mut State, content, tx: &mut Tx| {
            images::on_paste(s, Pane::Main, content, tx)
        })
        .accepts_drag(|_s: &State, paths: &[std::path::PathBuf]| images::accepts_drop(paths))
        .on_drop_files(|s: &mut State, paths, _tx: &mut Tx| {
            images::on_drop_files(s, Pane::Main, paths);
        })
        .on_input_key(move |s: &mut State, ev, tx| {
            // "Keep going": earlier writing stays put; typing in it continues at the end.
            if keep_going::handle_key(s, active_idx, ev, tx) {
                return true;
            }
            if note_links::handle_key(s, ev, tx) {
                return true;
            }
            // The slash menu owns Up/Down/Return/Escape while it is open.
            if slash::handle_key(&mut s.slash, &mut s.notes[active_idx].body, ev) {
                if matches!(ev.key, Key::Up | Key::Down) {
                    tx.scroll_into_view(format!("slash-row-{}", s.slash.selection));
                }
                return true;
            }
            images::handle_key(s, Pane::Main, ev)
                || gaps::handle_key(&mut s.gaps, &mut s.notes[active_idx].body, ev)
                || handle_editor_key(&mut s.notes[active_idx].body, ev)
        })
        .on_pressing_change(|s: &mut State, pressing, tx| {
            if !pressing && !gaps::clicked(s) {
                comments::open_passage_at_caret(s, tx);
            }
        });
    let body_input =
        gaps::with_pencil(body_input, &body_key, &styled.gaps, s.prefs.body_leading(), cx, p);
    let body_input = divider::with_rules(body_input, &body_key, &styled.dividers, cx, p);
    let body_input = checklist::with_boxes(
        body_input,
        &body_key,
        &styled.checkboxes,
        cx,
        p,
        s.prefs.scale(),
        move |s: &mut State| s.notes.get_mut(active_idx).map(|note| &mut note.body),
    );
    let body_input =
        images::with_selection_frames(body_input, s, Pane::Main, &body_key, body_avail, cx, p);

    let mut writing_column = col()
        .w_full()
        .max_w(640.0)
        // Gives way to the cards instead of pushing the page past its own edges.
        .shrink()
        // The page glides aside when the first comment needs the margin, and back when the last
        // one goes. Only the column moves; everything on it stays put while you type.
        .frame_motion(rune::Curve::tween(0.24, rune::Easing::EASE_IN_OUT))
        // Just clear of the floating top bar.
        .pt(54.0)
        .pb(120.0)
        .gap(14.0);
    if let Some(controls) = draft_controls(s, active_idx, active_note, p) {
        writing_column = writing_column.child(controls.instant_changes());
    }
    writing_column = writing_column
        .child(title_input.instant_changes());
    if let Some(banner) = assist::error_banner(s, p) {
        writing_column = writing_column.child(banner.instant_changes());
    }
    writing_column = writing_column
        .child(if first { first_page::question(p) } else { el().w_full().h(6.0) })
        .child(body_input.instant_changes())
        .children(below);

    let split = s.comparison.is_some();
    // Comments step aside for a focus session until one of them is used.
    let margin_aside =
        s.session.is_active() && !s.session.margin_revealed && s.assist.open_margin.is_none();
    let example = !split && first_page::has_comment(s, active_note);
    let has_margin = !split && !margin_aside && comments::has_margin_items(s, active_idx) || example;
    let mut page_group = row()
        .key("page-group")
        .w_full()
        .justify_center()
        .items_start()
        .pl(if split { 32.0 } else { 56.0 })
        .pr(if split || has_margin { 32.0 } else { 56.0 })
        .gap(36.0)
        .child(writing_column);

    if example {
        page_group = page_group.child(first_page::margin(s, cx, active_note, p));
    } else if has_margin {
        page_group = page_group.child(comments::margin_column(s, cx, active_idx, p));
    }

    // Where the page's own title ends, so the top bar's comes in just as that one leaves: below
    // the page's top inset, and the draft switcher when there is one.
    let title_height = cx
        .layout(&format!("title-{}", active_note.id))
        .map_or(s.prefs.title_leading(), |rect| rect[3]);
    let has_drafts = s.family_indices(&active_note.family_key()).len() > 1;
    let title_end = 54.0 + if has_drafts { 42.0 } else { 0.0 } + title_height;
    let canvas_key = place::page_key(active_note.id);
    let heading_tops = outline::tops(&body_key, &styled.headings, "page-group", cx);
    let scroll_tops = heading_tops.clone();
    let scroll_note = active_note.id.to_string();
    let place_note = active_note.id;
    let scroll_canvas = col()
        .key(canvas_key.clone())
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::strength(30.0).blur(14.0))
        .on_scroll_offset_state(move |s: &mut State, at, tx: &mut Tx| {
            let progress = ((at.offset[1] - title_end + 28.0) / 28.0).clamp(0.0, 1.0);
            s.title_progress.set(progress);
            let section_changed = outline::scrolled(s, &scroll_note, &scroll_tops, &at);
            s.place.scrolled(place_note, &at);
            if s.title_scrolled == (progress > 0.0) && !section_changed {
                tx.live_only();
            } else {
                s.title_scrolled = progress > 0.0;
                tx.animated();
            }
        })
        .child(page_group);

    let compare_label = if s.comparison.is_some() {
        "Compare ✓"
    } else {
        "Compare"
    };

    // When collapsed, search and the sidebar toggle float beside the traffic lights so both
    // stay one click away; while open they live in the sidebar's own top bar.
    let collapsed_controls = if s.sidebar_open || first {
        row()
    } else {
        row()
            .gap(2.0)
            .child(icon_button(
                &icons::SEARCH,
                "Search · ⌘K",
                30.0,
                18.0,
                p,
                |s, _tx| open_palette(s),
            ))
            .child(icon_button(
                &icons::SIDEBAR,
                "Show sidebar · ⌘\\",
                30.0,
                18.0,
                p,
                |s, _tx| s.sidebar_open = true,
            ))
    };

    let dimmed = s.toolbar_dimmed
        && !s.assist_menu_open
        && !s.more_menu_open
        && !s.session.menu_open;
    let base_tint = if dimmed { p.muted.alpha(0.30) } else { p.muted };
    let assist_tint = if s.assist_menu_open || s.assist.is_running() {
        p.accent
    } else {
        base_tint
    };
    let stash_tint = if s.stash.is_open { p.accent } else { base_tint };
    let more_tint = if s.more_menu_open { p.accent } else { base_tint };

    // The session's time or words show beside its ring only while they clear the writing.
    let status_label = cx
        .layout("editor-top-bar")
        .zip(cx.layout(&body_key))
        .is_some_and(|(bar, body)| {
            body[0] + body[2] + SESSION_STATUS_ROOM <= bar[0] + bar[2]
        });

    let top_actions = row()
        .key("editor-top-actions")
        .gap(4.0)
        .center_y()
        .on_hover_change(|s: &mut State, inside, _tx| {
            if inside {
                s.toolbar_dimmed = false;
            }
        })
        .child(if s.session.is_active() {
            session_status(&s.session, status_label, base_tint, if dimmed { 0.45 } else { 1.0 }, p)
        } else {
            el()
        })
        .child(quiet_icon_button(
            if s.assist.is_running() {
                &icons::PLAYER_STOP
            } else if s.assist.quiet_error.is_some() {
                &icons::MESSAGE_EXCLAMATION
            } else {
                &icons::SPARKLES
            },
            if let Some(error) = &s.assist.quiet_error {
                error.as_str()
            } else if s.assist.is_running() {
                "Ask Matilde · Reviewing"
            } else {
                "Ask Matilde"
            },
            assist_tint,
            s.assist_menu_open,
            p,
            |s, _tx| {
                s.toolbar_dimmed = false;
                s.more_menu_open = false;
                s.session.menu_open = false;
                s.switcher_open = false;
                s.assist_menu_open = !s.assist_menu_open;
            },
        ).key("top-ask"))
        .child(quiet_icon_button(
            &icons::INBOX,
            "Stash · ⇧⌘J",
            stash_tint,
            s.stash.is_open,
            p,
            |s, tx| {
                s.toolbar_dimmed = false;
                s.assist_menu_open = false;
                s.more_menu_open = false;
                s.session.menu_open = false;
                s.stash_toggle(tx);
            },
        ).key("top-stash"))
        .child(quiet_icon_button(
            &icons::DOTS,
            "More actions",
            more_tint,
            s.more_menu_open,
            p,
            |s, _tx| {
                s.toolbar_dimmed = false;
                s.assist_menu_open = false;
                s.switcher_open = false;
                s.session.menu_open = false;
                s.more_menu_open = !s.more_menu_open;
                s.more_export_open = false;
            },
        ).key("top-more"));

    let mut top_bar = el()
        .key("editor-top-bar")
        .w_full()
        .h(48.0)
        .window_drag()
        .child(
            row()
                .w_full()
                .h(48.0)
                .pl(if s.sidebar_open { 16.0 } else { platform::leading_room(78.0) })
                .pr(16.0 + if split { 0.0 } else { platform::trailing_room() })
                .center_y()
                .justify_between()
                .window_drag()
                .child(collapsed_controls)
                .children((!first).then_some(top_actions))
                .absolute(0.0, 0.0),
        )
        .absolute(0.0, 0.0);
    if s.title_scrolled {
        top_bar = top_bar.child(scrolled_title(s, active_note, p));
    }

    let stage_key = format!("paper-stage-{}", active_note.id);
    // The comparison needs the margin for its second page.
    let headings = (!split)
        .then(|| {
            outline::rail(
                s,
                cx,
                &active_note.id.to_string(),
                &stage_key,
                &canvas_key,
                &styled.headings,
                &heading_tops,
                &active_note.body.text,
                &styled.gaps,
                p,
            )
        })
        .flatten();
    s.paper_motion.look_at(cx, active_note.id);
    let mut stage = el().key(stage_key)
        .transition(Transition::none())
        .matched(format!("note-surface-{}", active_note.id))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.bg)
        .motion(CARD_MOTION)
        .clip_x()
        .children(paper_motion::under(s, cx, |unborn| home_stage(s, Some(unborn), None, p), p))
        .child(paper_motion::sheet(
            s,
            active_note.id,
            el()
                .w_full()
                .h_full()
                .child(shaders::paper_surface(
                    format!("editor-paper-{}", active_note.id),
                    p.bg,
                    p.preset,
                    false,
                ))
                .pb(if first { first_page::FOOT } else { 0.0 })
                .child(scroll_canvas),
            p,
            ribbon::is_dark(p),
        ))
        .children(paper_motion::over(s, cx, p, ribbon::is_dark(p)));
    if s.title_scrolled {
        stage = stage.child(title_veil(s, p));
    }
    if let Some(headings) = headings {
        stage = stage.child(headings);
    }
    stage = stage.child(top_bar);
    if s.assist_menu_open {
        stage = stage.child(assist_menu_popover(s, p));
    }
    if s.session.menu_open && s.session.is_active() {
        stage = stage.child(top_menu_shell("session-menu-shell", 118.0 + caption_room(s), session_menu(s, p)));
    }
    if s.more_menu_open {
        stage = stage.child(more_menu_popover(s, compare_label, p));
    }
    if s.find.open && s.find.pane == Pane::Main {
        stage = stage.child(find::bar(s, p));
    }
    if s.stash.is_open {
        stage = stage.child(stash::stash_panel(s, p));
    }
    stage.children(first_page::guide(s, active_note, p))
}

/// Paper behind the top bar's title, so the writing dissolves before it reaches the words.
fn title_veil(s: &State, p: Paper) -> El {
    el()
        .key("title-veil")
        .w_full()
        .h(72.0)
        .absolute(0.0, 0.0)
        .instant_changes()
        .live_opacity(&s.title_progress)
        .linear_gradient(
            std::f32::consts::PI,
            [
                (0.0, p.bg),
                (0.5, p.bg),
                (0.75, p.bg.alpha(0.6)),
                (1.0, p.bg.alpha(0.0)),
            ],
        )
}

/// The note's title, centred in the top bar once the page's own title has scrolled away.
/// Pressing it returns to the top of the note.
fn scrolled_title(s: &State, note: &Note, p: Paper) -> El {
    let canvas = place::page_key(note.id);
    let title = note_title_label(&note.title.text);
    row()
        .key("scrolled-title-row")
        .w_full()
        .h(48.0)
        .px(150.0)
        .center()
        .window_drag()
        .absolute(0.0, 0.0)
        .instant_changes()
        .live_opacity(&s.title_progress)
        .child(
            el()
                .key("scrolled-title")
                .max_w(300.0)
                .min_w(0.0)
                .shrink()
                .px(10.0)
                .py(4.0)
                .cursor(Cursor::Pointer)
                .label(format!("{title}, back to top"))
                .on_press(move |_s: &mut State, tx: &mut Tx| tx.scroll_to_y(canvas.clone(), 0.0))
                .child(
                    text(title)
                        .font(serif(15.0, 600.0, 20.0))
                        .color(p.ink)
                        .min_w(0.0)
                        .truncate(),
                ),
        )
}

fn sidebar_nav_row(
    key: &'static str,
    glyph: &'static Icon,
    label: &'static str,
    shortcut: &'static str,
    selected: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let color = if selected { p.ink } else { p.muted };
    let mut nav = row()
        .key(key)
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .fill(if selected {
            p.ink.alpha(0.09)
        } else {
            Color::TRANSPARENT
        })
        .hover(p.ink.alpha(0.045))
        .cursor(Cursor::Pointer)
        .label(label)
        .on_press(on_press)
        .child(icon(glyph, 18.0).color(color))
        .child(
            text(label)
                .font(ui_font(13.0, if selected { 600.0 } else { 500.0 }))
                .color(color)
                .grow(1.0),
        );
    if !shortcut.is_empty() {
        nav = nav.child(
            text(platform::keys(shortcut).into_owned())
                .font(ui_font(11.0, 400.0))
                .color(p.muted.alpha(0.6)),
        );
    }
    nav
}

fn icon_button(
    glyph: &'static Icon,
    label: &str,
    box_size: f32,
    glyph_size: f32,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el()
        .size(box_size, box_size)
        .center()
        .radius(7.0)
        .hover(p.ink.alpha(0.07))
        .press_scale(0.94)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label(label)
        .help(platform::keys(label).into_owned())
        .on_press(on_press)
        .child(icon(glyph, glyph_size).color(p.muted))
}

fn quiet_icon_button(
    glyph: &'static Icon,
    label: &str,
    tint: Color,
    active: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el()
        .size(30.0, 30.0)
        .center()
        .radius(7.0)
        .fill(if active {
            p.ink.alpha(0.07)
        } else {
            Color::TRANSPARENT
        })
        .hover(p.ink.alpha(0.06))
        .press_scale(0.94)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label(label)
        .help(platform::keys(label).into_owned())
        .on_press(on_press)
        .child(icon(glyph, 17.0).color(tint))
}

/// Room the session's status needs right of the writing: its longest label, the three
/// controls beside it and their inset.
const SESSION_STATUS_ROOM: f32 = 276.0;

/// Room for the window's own buttons in the editor's top bar. Beside a second page they sit over
/// that page's bar instead.
fn caption_room(s: &State) -> f32 {
    if s.comparison.is_some() { 0.0 } else { platform::trailing_room() }
}

fn top_menu_shell(key: &str, right_inset: f32, menu: El) -> El {
    ui::floating(el())
        .key(key)
        .w_full()
        .h_full()
        .absolute(0.0, 0.0)
        .on_press(|s: &mut State, _tx: &mut Tx| {
            s.assist_menu_open = false;
            s.more_menu_open = false;
            s.session.menu_open = false;
        })
        .child(
            row()
                .w_full()
                .justify_end()
                .items_start()
                .pt(44.0)
                .pr(right_inset)
                .child(menu),
        )
}

/// What the writer is going for, asked where it is used: above the review. It is kept with the
/// note, and leaving it empty is fine.
fn intent_field(s: &State, p: Paper) -> Option<El> {
    let index = s.active;
    let note = s.notes.get(index)?;
    let key = format!("goal-{}", note.id);
    let field = ui::style_input(text_input(&note.goal, serif(15.0, 400.0, 20.0)), p)
        .key(key.clone())
        .label("What are you going for?")
        .placeholder("Optional", p.muted.alpha(0.55))
        .spellcheck(s.spellcheck)
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        // Long lines wrap, so Return is free to ask for the review.
        .on_input_key(|s: &mut State, ev, _tx| {
            if ev.key != Key::Enter {
                return false;
            }
            s.assist_menu_open = false;
            if !s.assist.is_running() {
                s.start_review(true);
            }
            true
        })
        .on_edit_opt(move |s: &mut State| s.notes.get_mut(index).map(|note| &mut note.goal));
    // A press beside the line lands in it instead of closing the menu.
    Some(
        el().w_full()
            .pb(5.0)
            .on_press(move |_s: &mut State, tx: &mut Tx| tx.focus(key.clone(), false))
            .child(
                col()
                    .w_full()
                    .gap(5.0)
                    .child(ui::menu_section_header("What are you going for?", p))
                    .child(ui::input_box(field, note.goal.focused, p)),
            ),
    )
}

fn assist_menu_popover(s: &State, p: Paper) -> El {
    let review_label = if s.assist.is_running() {
        "Cancel Review"
    } else {
        "Review Draft"
    };
    let auto_hint = if s.assist.automatic_paused {
        "Paused"
    } else {
        "On"
    };
    let mut card = ui::popover_card(260.0, p).key("assist-menu-card");
    if let Some(intent) = intent_field(s, p) {
        card = card.child(intent);
    }
    let card = card
        .child(ui::menu_row(review_label, "", false, p, |s, _tx| {
            s.toggle_review();
        }))
        .child(ui::menu_row("Auto-review", auto_hint, false, p, |s, _tx| {
            s.toggle_automatic_pause();
        }))
        .child(ui::menu_row("Review History", "", false, p, |s, _tx| {
            s.assist.history_open = true;
        }))
        .child(ui::menu_divider(p))
        .child(ui::menu_row("Ask Matilde Settings", "", false, p, |s, _tx| {
            s.open_ask_matilde_settings();
        }));
    top_menu_shell("assist-menu-shell", 84.0 + caption_room(s), card)
}

fn more_menu_popover(s: &State, compare_label: &str, p: Paper) -> El {
    let session_active = s.session.is_active();
    let session_label = if session_active {
        "End Focus Session"
    } else {
        sessions::copy::START_TITLE
    };
    let compare_title = if compare_label == "Compare" {
        "Compare Drafts"
    } else {
        "Close Comparison"
    };
    let has_other_drafts =
        s.notes.get(s.active).is_some_and(|note| s.family_indices(&note.family_key()).len() > 1);
    // Writing, then drafts, then what leaves the app. Everything else is in the menu bar and ⌘K.
    let mut card = ui::popover_card(224.0, p)
        .key("more-menu-card")
        .child(ui::menu_row(session_label, "", false, p, move |s, tx| {
            if session_active {
                s.end_writing_session(tx);
            } else {
                s.session.open_setup();
            }
        }))
        .child(ui::menu_row("Read it Back", "⇧⌘P", false, p, |s, tx| proof::open(s, tx)))
        .child(ui::menu_row(ribbon::menu_title(s), "⇧⌘R", false, p, ribbon::leave));
    if s.notes.get(s.active).is_some_and(|note| finished::can_finish(note) || s.finished.is_sealed(note)) {
        card = card.child(ui::menu_row(finished::menu_title(s), "", false, p, finished::toggle));
    }
    card = card
        .child(ui::menu_divider(p))
        .child(ui::menu_row("Branch Draft", "⇧⌘B", false, p, |s, _tx| {
            s.sidebar_focused = false;
            s.branch_active();
        }));
    if s.comparison.is_some() || has_other_drafts {
        card = card.child(ui::menu_row(compare_title, "", false, p, |s, _tx| {
            s.toggle_comparison();
        }));
    }
    card = card.child(ui::menu_divider(p)).child(ui::menu_row(margin_links::MENU_TITLE, "", false, p, |s, _tx| {
        s.open_share();
    }));
    let chevron = if s.more_export_open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
    card = card.child(
        ui::menu_row_base(None, "Export", "", false, false, p)
            .key("more-menu-export")
            .child(icon(chevron, 14.0).color(p.muted.alpha(0.75)))
            .on_press(|s: &mut State| s.more_export_open = !s.more_export_open),
    );
    if s.more_export_open {
        for (label, format) in [
            ("PDF", ExportFormat::Pdf),
            ("Word (.docx)", ExportFormat::Word),
            ("Markdown", ExportFormat::Markdown),
        ] {
            card = card.child(
                ui::menu_row(label, "", false, p, move |s, tx| start_export(s, format, tx)).pl(24.0),
            );
        }
    }
    card = card
        .child(ui::menu_divider(p))
        .child(ui::menu_row(platform::TRASH, "", true, p, |s, _tx| {
            s.trash_active();
        }));
    top_menu_shell("more-menu-shell", 16.0 + caption_room(s), card)
}

fn comparison_pane(s: &State, cx: &Cx<State>, p: Paper) -> El {
    let Some(comparison) = s.comparison.as_ref() else {
        return el();
    };
    let header = row()
        .key("comparison-header")
        .w_full()
        .h(48.0)
        .pl(18.0)
        .pr(18.0 + platform::trailing_room())
        .gap(10.0)
        .center_y()
        .justify_between()
        .window_drag()
        .child(
            row()
                .gap(8.0)
                .min_w(0.0)
                .shrink()
                .center_y()
                .child(
                    text("COMPARING")
                        .font(ui_font(10.0, 600.0).tracking(0.8))
                        .color(p.muted.alpha(0.7)),
                )
                .child(
                    text(comparison.title.clone())
                        .font(serif(14.0, 500.0, 18.0))
                        .color(p.muted)
                        .min_w(0.0)
                        .max_w(240.0)
                        .truncate(),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .child(icon_pill("Switch", p, |s, _tx| {
                    s.cycle_comparison();
                }))
                .child(icon_pill("Close", p, |s, _tx| {
                    s.close_comparison();
                })),
        );

    let title = text(comparison.title.clone())
        .font(serif(
            s.prefs.comparison_title_size(),
            600.0,
            s.prefs.comparison_title_leading(),
        ))
        .color(p.ink)
        .w_full()
        .wrap();
    let body_caret = comparison.body.focused.then(|| comparison.body.range());
    let mut styled = style_markdown_with(&comparison.body.text, body_caret, p, s.prefs.scale());
    note_links::style(s, &comparison.body.text, &comparison.folder, &mut styled, p);
    let gaps = styled.gaps(s.prefs.comparison_body_size(), s.prefs.comparison_body_leading());
    styled
        .conceal
        .extend(images::conceal_ranges(s, Pane::Comparison));
    let body_key = format!("comparison-body-{}", comparison.draft_id);
    let body_avail = cx
        .layout(&body_key)
        .map(|rect| rect[2] - 10.0)
        .filter(|width| width.is_finite() && *width > 80.0)
        .unwrap_or(630.0);
    let pill_images = images::inline_images(s, Pane::Comparison, body_avail);
    let pill_copy = images::copy_texts(s, Pane::Comparison);
    let body_input = text_input(
        &comparison.body,
        serif(
            s.prefs.comparison_body_size(),
            400.0,
            s.prefs.comparison_body_leading(),
        ),
    )
        .key(body_key.clone())
        .text_highlights(
            checklist::marker_highlights(&body_key, &styled.checkboxes)
                .chain(divider::marker_highlights(&body_key, &styled.dividers))
                .chain(images::selection_markers(s, Pane::Comparison))
                .chain(find::highlights(s, Pane::Comparison, p)),
        )
        .label("Comparison editor")
        .placeholder("Start writing…", p.muted.alpha(0.45))
        .return_inserts_newline(true)
        .spans(styled.spans)
        .conceal(styled.conceal)
        .replace_ranges(styled.replacements)
        .spellcheck(s.spellcheck)
        .spellcheck_skip(spellcheck::skipped(&comparison.body))
        .line_widgets(paragraph_gaps(&body_key, gaps, |s: &mut State| {
            s.comparison.as_mut().map(|comparison| &mut comparison.body)
        }))
        .pill_inline_image(move |id| pill_images.get(id).cloned())
        .pill_style(images::pill_style(s, Pane::Comparison, p))
        .pill_copy_text(move |id| pill_copy.get(id).cloned())
        .w_full()
        .min_h(480.0)
        .color(p.ink)
        .caret(p.accent, images::selection_color(s, Pane::Comparison, p))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(|s: &mut State| &mut s.comparison.as_mut().unwrap().body)
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            find::refresh(s, tx);
            images::edited(s);
        })
        .on_input_selection(|s: &mut State, _tx: &mut Tx| images::apply_marks(s))
        .on_pill_press(|s: &mut State, id, _press, tx: &mut Tx| {
            images::press(s, Pane::Comparison, id, tx)
        })
        .on_input_press(|s: &mut State, press, tx: &mut Tx| {
            links::press_open_link(s, Pane::Comparison, press, tx)
        })
        .on_input_paste(|s: &mut State, content, tx: &mut Tx| {
            images::on_paste(s, Pane::Comparison, content, tx)
        })
        .accepts_drag(|_s: &State, paths: &[std::path::PathBuf]| images::accepts_drop(paths))
        .on_drop_files(|s: &mut State, paths, _tx: &mut Tx| {
            images::on_drop_files(s, Pane::Comparison, paths);
        })
        .on_input_key(|s: &mut State, ev, _tx| {
            if images::handle_key(s, Pane::Comparison, ev) {
                return true;
            }
            if let Some(comparison) = s.comparison.as_mut() {
                handle_editor_key(&mut comparison.body, ev)
            } else {
                false
            }
        });
    let body_input = divider::with_rules(body_input, &body_key, &styled.dividers, cx, p);
    let body_input = checklist::with_boxes(
        body_input,
        &body_key,
        &styled.checkboxes,
        cx,
        p,
        s.prefs.scale(),
        |s: &mut State| s.comparison.as_mut().map(|comparison| &mut comparison.body),
    );
    let body_input =
        images::with_selection_frames(body_input, s, Pane::Comparison, &body_key, body_avail, cx, p);

    let column = col()
        .w_full()
        .max_w(640.0)
        .pt(54.0)
        .pb(120.0)
        .gap(12.0)
        .child(title)
        .child(el().w_full().h(4.0))
        .child(body_input);

    let scroll = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            row()
                .key("comparison-page")
                .w_full()
                .justify_center()
                .items_start()
                .px(28.0)
                .child(column),
        );

    let mut pane = col()
        .key("comparison-pane")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.bg)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.hairline)
        .motion(CARD_MOTION)
        .child(header);

    if let Some(error) = &comparison.error {
        pane = pane.child(
            el().px(22.0).py(8.0).child(
                text(error.clone())
                    .font(ui_font(11.5, 400.0))
                    .color(p.accent)
                    .wrap(),
            ),
        );
    }
    if s.find.open && s.find.pane == Pane::Comparison {
        pane = pane.child(find::bar(s, p));
    }
    pane.child(scroll)
}

#[derive(Clone, PartialEq, Eq)]
enum PaletteTarget {
    Note(usize),
    NewNote,
    NewSlip,
    NewWindow,
    OpenInNewWindow,
    BranchDraft,
    MoveToFolder(String),
    MoveToTrash,
    ToggleComparison,
    CompareWith(usize),
    ToggleTheme,
    OpenSync,
    StartWritingSession,
    AnotherVersion,
    ShareNote,
    ExportNote(ExportFormat),
    ImportFiles,
    ImportFolder,
    Feedback,
    CheckForUpdates,
    WhatsNew,
    Settings,
    NewFolder,
    RenameNote,
    DuplicateNote,
    Find,
    Placeholder,
    NextPlaceholder,
    LinkToNote,
    BackToNote,
    Ribbon,
    Finish,
    ShowNotes(finished::Filter),
    ReadItBack,
    AddComment,
    YourWeek,
}

struct PaletteItem {
    target: PaletteTarget,
    title: String,
    /// What the query matched in the title, in bytes.
    title_match: Option<std::ops::Range<usize>>,
    /// Where the query matched inside the note, when its title does not contain it.
    passage: Option<Matched>,
    subtitle: Option<String>,
    trailing: Option<String>,
    icon: &'static Icon,
}

impl PaletteItem {
    fn height(&self) -> f32 {
        if self.passage.is_some() { 52.0 } else { 36.0 }
    }
}

struct PaletteGroups {
    notes: Vec<PaletteItem>,
    actions: Vec<PaletteItem>,
}

impl PaletteGroups {
    fn len(&self) -> usize {
        self.notes.len() + self.actions.len()
    }

    fn height(&self) -> f32 {
        self.notes.iter().chain(&self.actions).map(PaletteItem::height).sum()
    }

    fn target(&self, index: usize) -> Option<PaletteTarget> {
        if index < self.notes.len() {
            Some(self.notes[index].target.clone())
        } else {
            self.actions
                .get(index - self.notes.len())
                .map(|item| item.target.clone())
        }
    }
}

/// Notes then actions, filtered by the query. The order doubles as the keyboard navigation
/// order, mirroring PaletteSearch in the Mac app.
fn palette_groups(s: &State) -> PaletteGroups {
    let query = s.palette_query.text.trim().to_lowercase();
    let mut notes = Vec::new();
    for (index, note) in s.notes.iter().enumerate() {
        let title = note_title_label(&note.title.text);
        let title_match = palette_match::find(&title, &query);
        let mut passage = None;
        if !query.is_empty() && title_match.is_none() {
            passage = palette_match::passage(&note.body.text, &query, plain_line);
            if passage.is_none() {
                continue;
            }
        }
        notes.push(PaletteItem {
            target: PaletteTarget::Note(index),
            title,
            title_match,
            passage,
            subtitle: (!note.folder.is_empty()).then(|| note.folder.clone()),
            trailing: (!note.edited.is_empty()).then(|| note.edited.clone()),
            icon: &icons::FILE_TEXT,
        });
    }
    // Notes named after the query come before notes that only mention it.
    notes.sort_by_key(|item| item.passage.is_some());

    let mut actions = Vec::new();
    let mut push_action =
        |target: PaletteTarget, title: String, trailing: Option<&str>, icon: &'static Icon| {
            let also_known_as = match target {
                PaletteTarget::StartWritingSession => "writing session",
                PaletteTarget::AnotherVersion => "sentence alternate wording",
                PaletteTarget::Finish => "finished done complete seal",
                PaletteTarget::ShowNotes(_) => "filter notes",
                PaletteTarget::LinkToNote => "mention reference wiki",
                _ => "",
            };
            let title_match = palette_match::find(&title, &query);
            if query.is_empty()
                || title_match.is_some()
                || also_known_as.contains(&query)
            {
                actions.push(PaletteItem {
                    target,
                    title,
                    title_match,
                    passage: None,
                    subtitle: None,
                    trailing: trailing.map(str::to_string),
                    icon,
                });
            }
        };
    push_action(
        PaletteTarget::NewNote,
        "New Note".to_string(),
        Some("⌘N"),
        &icons::EDIT,
    );
    push_action(
        PaletteTarget::NewSlip,
        "New Slip".to_string(),
        s.prefs.slip_shortcut.then_some(crate::slip::SHORTCUT_LABEL),
        &crate::slip::SLIP_ICON,
    );
    push_action(
        PaletteTarget::NewWindow,
        "New Window".to_string(),
        Some("⇧⌘N"),
        &icons::FILE_TEXT,
    );
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        push_action(
            PaletteTarget::OpenInNewWindow,
            "Open in New Window".to_string(),
            None,
            &icons::FILE_TEXT,
        );
    }
    push_action(
        PaletteTarget::NewFolder,
        "New Folder…".to_string(),
        None,
        &icons::ARCHIVE,
    );
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        push_action(
            PaletteTarget::Find,
            "Find in Note".to_string(),
            Some("⌘F"),
            &icons::SEARCH,
        );
        push_action(
            PaletteTarget::ReadItBack,
            "Read it Back".to_string(),
            Some("⇧⌘P"),
            &icons::BOOK_OPEN,
        );
        push_action(
            PaletteTarget::AddComment,
            "Add Comment".to_string(),
            Some("⇧⌘K"),
            &icons::MESSAGE_2,
        );
        push_action(
            PaletteTarget::RenameNote,
            "Rename Note…".to_string(),
            None,
            &icons::EDIT,
        );
        push_action(
            PaletteTarget::DuplicateNote,
            "Duplicate Note".to_string(),
            None,
            &icons::FILE_TEXT,
        );
    }
    push_action(
        PaletteTarget::BranchDraft,
        "Branch Draft".to_string(),
        Some("⇧⌘B"),
        &icons::FILE_TEXT,
    );
    let active_folder = s
        .notes
        .get(s.active)
        .map(|note| note.folder.clone())
        .unwrap_or_default();
    for folder in &s.folders {
        if *folder == active_folder {
            continue;
        }
        let label = if folder.is_empty() {
            "Move to Top Level".to_string()
        } else {
            format!("Move to {folder}")
        };
        push_action(
            PaletteTarget::MoveToFolder(folder.clone()),
            label,
            None,
            &icons::FILE_TEXT,
        );
    }
    push_action(
        PaletteTarget::MoveToTrash,
        platform::TRASH.to_string(),
        Some("⌘⌫ in sidebar"),
        &icons::FILE_TEXT,
    );
    let compare_label = if s.comparison.is_some() {
        "Close Comparison"
    } else {
        "Compare Draft"
    };
    push_action(
        PaletteTarget::ToggleComparison,
        compare_label.to_string(),
        None,
        &icons::SIDEBAR,
    );
    for (index, note) in s.notes.iter().enumerate() {
        if index == s.active {
            continue;
        }
        let label = format!("Compare with {}", note_title_label(&note.title.text));
        push_action(
            PaletteTarget::CompareWith(index),
            label,
            None,
            &icons::SIDEBAR,
        );
    }
    push_action(
        PaletteTarget::ToggleTheme,
        "Toggle Light / Dark Paper".to_string(),
        None,
        &icons::SUN_MOON,
    );
    if let Some(note) = s.notes.get(s.active).filter(|_| s.screen == Screen::Editor) {
        push_action(PaletteTarget::Placeholder, "Placeholder".to_string(), Some("⇧⌘T"), &icons::PENCIL);
        if !gaps::gaps_in(&note.body.text).is_empty() {
            push_action(
                PaletteTarget::NextPlaceholder,
                "Next Placeholder".to_string(),
                Some("⌥⌘T"),
                &icons::PENCIL,
            );
        }
        push_action(PaletteTarget::LinkToNote, note_links::MENU_TITLE.to_string(), None, &icons::LINK);
        push_action(
            PaletteTarget::Ribbon,
            ribbon::menu_title(s).to_string(),
            Some("⇧⌘R"),
            &icons::BOOKMARK,
        );
        if finished::can_finish(note) || s.finished.is_sealed(note) {
            push_action(PaletteTarget::Finish, finished::menu_title(s).to_string(), None, &icons::CHECK);
        }
    }
    if s.can_go_back() {
        push_action(PaletteTarget::BackToNote, note_links::BACK.to_string(), Some("⌘["), &icons::FILE_TEXT);
    }
    for filter in finished::Filter::ALL.into_iter().filter(|filter| *filter != s.finished.filter) {
        push_action(PaletteTarget::ShowNotes(filter), filter.command().to_string(), None, &icons::FILTER);
    }
    let session_active = s.session.is_active();
    if session_active || (s.screen == Screen::Editor && !s.notes.is_empty()) {
        push_action(
            PaletteTarget::StartWritingSession,
            if session_active { "End Focus Session" } else { sessions::copy::START_TITLE }.to_string(),
            None,
            &icons::HOURGLASS,
        );
    }
    push_action(
        PaletteTarget::YourWeek,
        sessions::copy::WEEK_TITLE.to_string(),
        None,
        &icons::HOURGLASS,
    );
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        push_action(
            PaletteTarget::AnotherVersion,
            "Try Another Version".to_string(),
            Some("⌥⌘V"),
            &icons::COPY,
        );
    }
    if s.can_share() {
        push_action(
            PaletteTarget::ShareNote,
            margin_links::MENU_TITLE.to_string(),
            None,
            &icons::MESSAGE_2,
        );
    }
    push_action(
        PaletteTarget::ExportNote(ExportFormat::Pdf),
        "Export as PDF".to_string(),
        None,
        &icons::FILE_EXPORT,
    );
    push_action(
        PaletteTarget::ExportNote(ExportFormat::Word),
        "Export as Word (.docx)".to_string(),
        None,
        &icons::FILE_EXPORT,
    );
    push_action(
        PaletteTarget::ExportNote(ExportFormat::Markdown),
        "Export as Markdown".to_string(),
        None,
        &icons::FILE_EXPORT,
    );
    push_action(
        PaletteTarget::ImportFiles,
        "Import Files…".to_string(),
        None,
        &icons::FILE_IMPORT,
    );
    push_action(
        PaletteTarget::ImportFolder,
        "Import Folder…".to_string(),
        None,
        &icons::FILE_IMPORT,
    );
    push_action(
        PaletteTarget::Settings,
        "Settings…".to_string(),
        Some("⌘,"),
        &icons::SETTINGS,
    );
    push_action(
        PaletteTarget::OpenSync,
        "Sync…".to_string(),
        None,
        &icons::CLOUD_LOCK,
    );
    push_action(
        PaletteTarget::Feedback,
        "Send Feedback…".to_string(),
        None,
        &icons::MESSAGE_2,
    );
    if updates::available() {
        push_action(
            PaletteTarget::CheckForUpdates,
            "Check for Updates…".to_string(),
            None,
            &icons::REFRESH,
        );
    }
    push_action(
        PaletteTarget::WhatsNew,
        "What's New in Matilde".to_string(),
        None,
        &icons::SPARKLES,
    );

    PaletteGroups { notes, actions }
}

/// Keys while the palette modal owns focus. The modal isolates input from the root's global
/// preview handler, so arrow navigation, Return and Escape live on this subtree too.
fn handle_palette_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('k') {
        s.palette_open = false;
        return true;
    }
    let plain = !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift;
    match ev.key {
        Key::Escape => {
            s.palette_open = false;
            true
        }
        Key::Up if plain => {
            palette_move(s, tx, -1);
            true
        }
        Key::Down if plain => {
            palette_move(s, tx, 1);
            true
        }
        Key::Enter if plain => {
            palette_run_selected(s, tx);
            true
        }
        _ => false,
    }
}

fn palette_move(s: &mut State, tx: &mut Tx, delta: isize) {
    let groups = palette_groups(s);
    let total = groups.len();
    if total == 0 {
        return;
    }
    let current = s.palette_selection.min(total - 1) as isize;
    let next = (current + delta).rem_euclid(total as isize) as usize;
    s.palette_selection = next;
    tx.scroll_into_view(format!("pal-row-{next}"));
}

fn palette_run_selected(s: &mut State, tx: &mut Tx) {
    let groups = palette_groups(s);
    let total = groups.len();
    if total == 0 {
        return;
    }
    let index = s.palette_selection.min(total - 1);
    if let Some(target) = groups.target(index) {
        run_palette_target(s, tx, target);
    }
}

fn run_palette_target(s: &mut State, tx: &mut Tx, target: PaletteTarget) {
    match target {
        PaletteTarget::Note(index) => {
            s.open_note(index);
            tx.instant();
        }
        PaletteTarget::NewNote => {
            s.create_note(tx);
            tx.instant();
        }
        PaletteTarget::NewSlip => {
            s.palette_open = false;
            if let Err(message) = crate::slip::open_new(s) {
                s.set_error_notice(message);
            }
        }
        PaletteTarget::NewWindow => {
            s.palette_open = false;
            open_window(s, None);
        }
        PaletteTarget::OpenInNewWindow => {
            s.palette_open = false;
            open_window(s, Some(s.active));
        }
        PaletteTarget::BranchDraft => {
            s.branch_active();
            s.palette_open = false;
        }
        PaletteTarget::MoveToFolder(folder) => {
            s.move_active_to_folder(&folder);
            s.palette_open = false;
        }
        PaletteTarget::MoveToTrash => {
            s.trash_active();
            s.palette_open = false;
        }
        PaletteTarget::ToggleComparison => {
            s.toggle_comparison();
            s.palette_open = false;
        }
        PaletteTarget::CompareWith(index) => {
            s.open_comparison_for(index);
            s.palette_open = false;
        }
        PaletteTarget::ToggleTheme => {
            s.toggle_appearance(s.theme_override.unwrap_or(false));
            s.palette_open = false;
        }
        PaletteTarget::OpenSync => {
            s.palette_open = false;
            s.sync.open();
        }
        PaletteTarget::StartWritingSession => {
            s.palette_open = false;
            if s.session.is_active() {
                s.end_writing_session(tx);
            } else {
                s.session.open_setup();
            }
        }
        PaletteTarget::AnotherVersion => {
            s.palette_open = false;
            versions::try_another_version(s, tx, None);
        }
        PaletteTarget::ShareNote => s.open_share(),
        PaletteTarget::ExportNote(format) => {
            s.palette_open = false;
            start_export(s, format, tx);
        }
        PaletteTarget::ImportFiles => {
            s.palette_open = false;
            start_import_files(tx);
        }
        PaletteTarget::ImportFolder => {
            s.palette_open = false;
            start_import_folder(tx);
        }
        PaletteTarget::Feedback => {
            s.open_feedback();
        }
        PaletteTarget::CheckForUpdates => {
            s.palette_open = false;
            updates::check_now();
        }
        PaletteTarget::WhatsNew => {
            s.palette_open = false;
            s.whats_new.open();
        }
        PaletteTarget::Settings => {
            s.palette_open = false;
            s.open_settings();
        }
        PaletteTarget::NewFolder => {
            s.palette_open = false;
            s.open_new_folder_dialog("");
        }
        PaletteTarget::RenameNote => {
            s.palette_open = false;
            s.open_rename_note_dialog(s.active);
        }
        PaletteTarget::DuplicateNote => {
            s.palette_open = false;
            s.duplicate_note(s.active);
        }
        PaletteTarget::Placeholder => gaps::insert_at_caret(s, tx),
        PaletteTarget::NextPlaceholder => gaps::next(s, tx),
        PaletteTarget::Ribbon => ribbon::leave(s, tx),
        PaletteTarget::LinkToNote => note_links::begin(s, tx),
        PaletteTarget::BackToNote => note_links::go_back(s, tx),
        PaletteTarget::Finish => finished::toggle(s, tx),
        PaletteTarget::ShowNotes(filter) => {
            s.palette_open = false;
            s.sidebar_open = true;
            s.finished.show(filter);
        }
        PaletteTarget::AddComment => s.add_comment_shortcut(tx),
        PaletteTarget::YourWeek => {
            s.open_writing_week();
        }
        PaletteTarget::Find => {
            s.palette_open = false;
            find::open(s, tx);
        }
        PaletteTarget::ReadItBack => {
            s.palette_open = false;
            proof::open(s, tx);
        }
    }
}

/// Save dialog + writer for the active note. Never logs note content.
pub(crate) fn start_export(s: &mut State, format: ExportFormat, tx: &mut Tx) {
    let Some(note) = s.notes.get(s.active) else {
        s.set_notice("Open a note to export.");
        return;
    };
    let title = crate::model::note_title_label(&note.title.text);
    let file_name = crate::exchange::NoteExport::file_name(&title, format);
    let options = FileDialogOptions {
        title: format!("Export as {}", format.title()),
        file_name: Some(file_name),
        confirm_label: Some("Export".into()),
        ..FileDialogOptions::default()
    }
    .filter(format.title(), &[format.file_extension()]);
    tx.save_file(options, move |s: &mut State, result, tx| {
        match result {
            Ok(Some(path)) => match s.export_active(format) {
                Some((bytes, _)) => match std::fs::write(&path, bytes) {
                    Ok(()) => {
                        let name = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("the note")
                            .to_string();
                        let open = s.notes.get(s.active).and_then(|note| gaps::reminder(&note.body.text));
                        s.set_notice(match open {
                            Some(open) => format!("Exported {name} · {open}"),
                            None => format!("Exported {name}"),
                        });
                    }
                    Err(error) => s.set_error_notice(format!("Could not export: {error}")),
                },
                None => s.set_error_notice("There is no active note to export."),
            },
            Ok(None) => {}
            Err(error) => s.set_error_notice(format!("Export is unavailable: {error}")),
        }
        tx.instant();
    });
}

pub(crate) fn start_import_files(tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Import notes".into(),
        confirm_label: Some("Import".into()),
        ..FileDialogOptions::default()
    }
    .filter("Markdown & Text", &["md", "markdown", "mdown", "txt", "text"]);
    tx.open_files(options, |s: &mut State, result, tx| {
        match result {
            Ok(Some(paths)) => {
                s.import_paths(&paths);
            }
            Ok(None) => {}
            Err(error) => s.set_error_notice(format!("Import is unavailable: {error}")),
        }
        tx.instant();
    });
}

pub(crate) fn start_import_folder(tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Import a folder".into(),
        confirm_label: Some("Import".into()),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, |s: &mut State, result, tx| {
        match result {
            Ok(Some(path)) => {
                s.import_paths(&[path]);
            }
            Ok(None) => {}
            Err(error) => s.set_error_notice(format!("Import is unavailable: {error}")),
        }
        tx.instant();
    });
}

fn palette_overlay(s: &State, p: Paper, dark: bool) -> El {
    let groups = palette_groups(s);
    let total = groups.len();
    let selected = if total == 0 {
        usize::MAX
    } else {
        s.palette_selection.min(total - 1)
    };

    let mut list = col().w_full().gap(0.0).px(6.0).py(6.0);
    let mut index = 0usize;
    if !groups.notes.is_empty() {
        list = list.child(palette_header("Notes", p));
        for item in &groups.notes {
            list = list.child(palette_row(item, index, index == selected, p));
            index += 1;
        }
    }
    if !groups.actions.is_empty() {
        list = list.child(palette_header("Actions", p));
        for item in &groups.actions {
            list = list.child(palette_row(item, index, index == selected, p));
            index += 1;
        }
    }

    let section_count =
        usize::from(!groups.notes.is_empty()) + usize::from(!groups.actions.is_empty());
    let list_height = if total == 0 {
        76.0
    } else {
        ((section_count as f32 * 26.0) + groups.height() + 12.0).min(384.0)
    };

    let results = if total == 0 {
        el().w_full()
            .h(list_height)
            .center()
            .child(text("No results").font(ui_font(13.0, 400.0)).color(p.muted))
    } else {
        col()
            .w_full()
            .h(list_height)
            .key("palette-list")
            .scroll(ScrollSpec::default())
            .scroll_margin(36.0)
            .child(list)
    };

    let search = row()
        .w_full()
        .h(52.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .child(icon(&icons::SEARCH, 18.0).color(p.palette_glyph))
        .child(
            text_input(&s.palette_query, ui_font(17.0, 400.0))
                .key("palette-input")
                .label("Search notes, actions and settings")
                .placeholder("Search notes, actions and settings", p.muted.alpha(0.75))
                .single_line()
                .autofocus()
                .grow(1.0)
                .min_w(0.0)
                .color(p.ink)
                .caret(p.accent, p.accent.alpha(0.2))
                .on_focus_change(|s: &mut State, focused, _tx| {
                    if focused {
                        s.sidebar_focused = false;
                    }
                })
                .on_edit(|s: &mut State| &mut s.palette_query)
                .on_input_key(|s: &mut State, _ev, _tx| {
                    // Typing or deleting returns the highlight to the first result.
                    s.palette_selection = 0;
                    false
                }),
        );

    let footer = row()
        .w_full()
        .h(32.0)
        .px(18.0)
        .gap(16.0)
        .center_y()
        .child(palette_hint("↑↓", "Navigate", p))
        .child(palette_hint("↵", "Open", p))
        .child(palette_hint("esc", "Close", p))
        .child(el().grow(1.0));

    let contact_shadow = p.shadow.alpha(if dark { 0.25 } else { 0.08 });
    let diffuse_shadow = p.shadow.alpha(if dark { 0.35 } else { 0.16 });
    let panel = col()
        .key("palette-panel")
        .w(600.0)
        .radius(12.0)
        .fill(p.card)
        .border(1.0, p.ink.alpha(0.11))
        .shadow(1.0, 3.0, contact_shadow)
        .shadow(11.0, 44.0, diffuse_shadow)
        .instant_entrances()
        .child(search)
        .child(palette_rule(p))
        .child(results)
        .child(palette_rule(p))
        .child(footer);

    ui::backdrop(
        "palette",
        Some(88.0),
        dark,
        panel.on_key_preview(handle_palette_key),
        |s: &mut State| s.palette_open = false,
    )
}

fn palette_header(title: &str, p: Paper) -> El {
    row()
        .w_full()
        .h(26.0)
        .pl(12.0)
        .pb(6.0)
        .items_end()
        .child(text(title).font(ui_font(10.5, 600.0)).color(p.muted))
}

fn palette_rule(p: Paper) -> El {
    el().w_full().h(1.0).fill(p.palette_rule)
}

fn palette_hint(key: &str, label: &str, p: Paper) -> El {
    row()
        .gap(5.0)
        .center_y()
        .child(text(key).font(ui_font(11.0, 500.0)).color(p.ink.alpha(0.7)))
        .child(text(label).font(ui_font(11.0, 400.0)).color(p.muted))
}

/// The same soft marker Find in Note uses.
fn palette_mark(range: Option<std::ops::Range<usize>>, p: Paper) -> Option<TextHighlight> {
    range.map(|range| TextHighlight::new(range, p.accent.alpha(0.17)).pad(1.0).radius(3.0).vpad(0.5))
}

fn palette_row(item: &PaletteItem, index: usize, selected: bool, p: Paper) -> El {
    let target = item.target.clone();
    let mut labels = row()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(
            text(item.title.clone())
                .font(ui_font(13.5, 400.0))
                .color(p.ink)
                .text_highlights(palette_mark(item.title_match.clone(), p))
                .truncate(),
        );
    if let Some(subtitle) = item.subtitle.clone() {
        labels = labels.child(
            text(subtitle)
                .font(ui_font(12.0, 400.0))
                .color(p.muted)
                .truncate(),
        );
    }

    let mut words = col().grow(1.0).min_w(0.0).gap(1.0).child(labels.w_full());
    if let Some(passage) = &item.passage {
        words = words.child(
            text(passage.text.clone())
                .font(ui_font(12.0, 400.0))
                .color(p.muted)
                .spans(vec![Span::new(passage.range.start, passage.range.end).color(p.ink)])
                .text_highlights(palette_mark(Some(passage.range.clone()), p))
                .truncate(),
        );
    }

    let mut row = row()
        .key(format!("pal-row-{index}"))
        .w_full()
        .h(item.height())
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(7.0)
        .fill(if selected {
            p.palette_selection
        } else {
            Color::TRANSPARENT
        })
        .cursor(Cursor::Pointer)
        // Only a moving pointer selects; rows scrolled under a resting one leave the arrow keys
        // in charge.
        .on_pointer_move_local(move |s: &mut State, _at, tx| {
            if s.palette_selection == index {
                tx.live_only();
            }
            s.palette_selection = index;
        })
        .on_press(move |s: &mut State, tx: &mut Tx| run_palette_target(s, tx, target.clone()))
        .child(icon(item.icon, 16.0).color(p.palette_glyph))
        .child(words);

    if let Some(trailing) = item.trailing.clone() {
        row = row.child(
            text(platform::keys(&trailing).into_owned())
                .font(ui_font(12.0, 400.0))
                .color(p.muted),
        );
    }
    row
}

fn icon_pill(label: &str, p: Paper, on_press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el().px(10.0)
        .py(5.0)
        .radius(8.0)
        .fill(p.frost_fill)
        .border_gradient(1.0, p.frost_border_top, p.frost_border_bottom)
        .box_shadow(shaders::inner_highlight(p.frost_highlight))
        .box_shadow(shaders::inner_depth(p.frost_depth))
        .hover(p.frost_fill.alpha((p.frost_fill.a + 0.10).min(1.0)))
        .press_scale(0.96)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label(label)
        .help(platform::keys(label).into_owned())
        .on_press(on_press)
        .child(text(label).font(ui_font(12.0, 500.0)).color(p.muted))
}

fn tooling_flag(argument: &str) -> bool {
    let flag = argument.split('=').next().unwrap_or(argument);
    matches!(
        flag,
        "--snap"
            | "--scene"
            | "--list-scenes"
            | "--tree"
            | "--html"
            | "--plan"
            | "--playground"
            | "--list-stories"
            | "--inspect-socket"
            | "--record"
            | "--replay"
            | "--capture"
            | "--video"
            | "--gif"
            | "--keys"
            | "--stage-only"
            | "--snap-on-patch"
    )
}

/// Headless snapshot/tooling runs always start from deterministic sample data and never
/// open the user's real workspace.
fn is_tooling_run() -> bool {
    if std::env::var_os("RUNE_HEADLESS").is_some() {
        return true;
    }
    std::env::args_os()
        .skip(1)
        .any(|argument| tooling_flag(&argument.to_string_lossy()))
}

thread_local! {
    /// The main window's state, made before its window because that may have to be see-through.
    static LAUNCHED: std::cell::RefCell<Option<State>> = const { std::cell::RefCell::new(None) };
}

fn init_state() -> State {
    if is_tooling_run() {
        return State::default();
    }
    updates::init();
    let mut state = LAUNCHED.take().unwrap_or_else(State::launch);
    state.window = windows::MAIN.into();
    state
}

/// Close this window: save it, then let the other windows carry on without it.
fn window_closed(s: &mut State, tx: &mut Tx) {
    flush_on_exit(s, tx);
    // Its notes are free again for the other windows.
    s.screen = Screen::Home;
    s.publish_window();
    windows::unregister(&s.window);
    crate::slip::main_window_closed(&s.window);
}

/// Everything a Matilde window needs, whichever one it is.
fn window_app(key: &str, spec: AppSpec<State>) -> App<State> {
    let created = key.to_string();
    platform::use_app_icon();
    let app = App::new(spec)
        .titlebar(Titlebar::new(42.0).traffic_lights(16.0, 14.0))
        .on_window(move |native| windows::attach(&created, native))
        .on_window_pointer(assist::pointer_event)
        .compositor(paper_sheet::Stage::default())
        .on_close_request(door::close_requested)
        .on_quit_request_with_reason(door::quit_requested)
        .on_close(window_closed)
        .on_quit(flush_on_exit)
        .add_static_font_with(NEWSREADER_ROMAN, FontFace::new())
        .add_static_font_with(NEWSREADER_ITALIC, FontFace::new());
    let app = menubar::install(app);
    windows::register(key, Some(app.handle()));
    app
}

/// Open another window, on Home or on a note. A note is only ever open in one window: one that
/// is open elsewhere comes to the front, and one that is open here moves to the new window.
pub(crate) fn open_window(s: &mut State, index: Option<usize>) {
    let draft_id = index.and_then(|index| s.notes.get(index)).map(|note| note.draft_id.clone());
    if let Some(id) = &draft_id {
        if id.is_empty() || s.focus_note_elsewhere(id) {
            return;
        }
        if s.comparison.as_ref().is_some_and(|comparison| comparison.draft_id == *id) {
            s.close_comparison();
        }
        if s.screen == Screen::Editor && s.notes.get(s.active).is_some_and(|note| note.draft_id == *id) {
            s.go_home();
        }
        s.publish_window();
    }
    let key = format!("window-{}", uuid::Uuid::new_v4());
    let place = windows::cascade(&s.window);
    let spec = AppSpec {
        poll: Some(poll_state),
        on_key: Some(handle_global_key),
        ..AppSpec::new("Matilde", (1240.0, 820.0), State::empty, view)
    };
    let mut app = window_app(&key, spec);
    let opened = if s.workspace.is_none() {
        Some(welcome::copy_welcome_state(s, &key))
    } else {
        s.for_new_window(&key, draft_id.as_deref())
    };
    let Some(state) = opened else {
        windows::unregister(&key);
        s.set_error_notice("Could not open a new window.");
        return;
    };
    if let Some(place) = place {
        app = app.window_placement(place);
    }
    rune::open_window(rune::WindowSpec::from_app(key, app).state(state));
}

fn flush_on_exit(s: &mut State, _tx: &mut Tx) {
    proof::shutdown(s);
    s.close_margin();
    s.leave_link_menu();
    s.flush_active();
    if s.stash.error.is_some() {
        s.stash_preserve_recovery();
    }
    s.assist_cancel_job(false);
    s.close_comparison();
    s.settle_links(true);
}

fn folders_scene() -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.folders = vec![String::new(), "Essays".into(), "Journal".into()];
    state.notes[0].folder = "Essays".into();
    state.notes[1].folder = "Journal".into();
    state.notes[2].folder = "Essays".into();
    state.active = 0;
    state.hover_folder = Some("Journal".into());
    state.theme_override = Some(false);
    state
}

fn nested_folders_scene() -> State {
    let mut state = folders_scene();
    state.folders = vec![
        String::new(),
        "Essays".into(),
        "Essays 2".into(),
        "Essays/Berlin".into(),
        "Essays/Berlin/Winter".into(),
        "Journal".into(),
    ];
    state.notes[1].folder = "Essays/Berlin".into();
    state.notes[2].folder = "Essays/Berlin/Winter".into();
    state.collapsed_folders.insert("Journal".into());
    state.hover_folder = Some("Essays/Berlin".into());
    state
}

fn image_scene() -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.active = 0;
    state.theme_override = Some(false);
    if let Ok(root) = std::env::var("MATILDE_SCENE_WORKSPACE") {
        let store = std::path::Path::new(&root).join(".store");
        if let Ok(opened) = crate::workspace::Workspace::open(root.as_ref(), &store) {
            if let Ok(loaded) = State::loaded(opened) {
                state = loaded;
                state.screen = Screen::Editor;
                state.theme_override = Some(false);
                let body = &mut state.notes[0].body;
                if let Some(start) = body.text.find("![") {
                    let end = body.text[start..].find(char::is_control).map_or(body.text.len(), |i| start + i);
                    body.set_selection(start, end);
                    body.focused = true;
                }
            }
        }
    }
    state
}

fn switcher_scene() -> State {
    let mut state = folders_scene();
    state.notes[0].family = "berlin".into();
    state.notes[1].family = "berlin".into();
    state.notes[1].parent = Some("sample-berlin".into());
    state.notes[1].title = TextEdit::new("Why I Love Berlin in November — Alternative 2");
    state.notes[1].goal = TextEdit::new("Try a colder, quieter opening");
    state.active = 1;
    state.switcher_open = true;
    state.hover_folder = None;
    state
}

fn comments_scene(dark: bool) -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.active = 0;
    state.theme_override = Some(dark);
    if let Some(comment) = state.notes[0].private_comments.first() {
        state.assist.open_margin = Some(MarginKey::Private(comment.id));
        state.assist.hovered_margin = Some(MarginKey::Private(comment.id));
    }
    state
}

/// A reader's note on a passage, and two replies.
fn comment_thread_scene(dark: bool, open: bool) -> State {
    let mut state = comments_scene(dark);
    let now = crate::workspace::now_seconds();
    let comments = &mut state.notes[0].private_comments;
    let mut first = comments[0].clone();
    first.author = Some("Anna".into());
    first.created = now - 7_300.0;
    let thread = [
        (None, "Good idea. I'd rather not say it twice, though.", 1_500.0),
        (Some("Anna"), "Then only the colour?", 320.0),
    ];
    comments[0] = first.clone();
    for (n, (author, words, ago)) in thread.into_iter().enumerate() {
        let mut reply = first.clone();
        reply.id = uuid::Uuid::from_u128(900 + n as u128);
        reply.author = author.map(str::to_string);
        reply.text = words.into();
        reply.editor = rune::TextEdit::new(words).with_return_inserts_newline(true);
        reply.created = now - ago;
        comments.push(reply);
    }
    if !open {
        state.assist.open_margin = None;
        state.assist.hovered_margin = None;
    }
    state
}

fn stash_scene() -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.active = 0;
    state.theme_override = Some(false);
    state.stash.is_open = true;
    state.stash.family = Some("sample".into());
    state.stash.text = rune::TextEdit::new(stash::STASH_WELCOME_SAMPLE)
        .with_return_inserts_newline(true);
    state.stash.saved = stash::STASH_WELCOME_SAMPLE.to_string();
    state
}

fn settings_scene() -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.active = 0;
    state.theme_override = Some(false);
    state.open_settings();
    state
}

fn assist_menu_scene(dark: bool) -> State {
    let mut state = settings_scene();
    state.assist.settings.open = false;
    state.assist_menu_open = true;
    state.theme_override = Some(dark);
    state
}

fn comparison_scene(dark: bool) -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.active = 0;
    state.folders = vec![String::new(), "Essays".into()];
    state.notes[0].folder = "Essays".into();
    state.notes[1].folder = "Essays".into();
    state.comparison = Some(Comparison::from_note(&state.notes[1]));
    state.theme_override = Some(dark);
    state
}

/// A focus session five minutes in, with its sidebar set aside.
/// A note written the usual way, with one Return between paragraphs, long enough to scroll.
fn paragraphs_scene(dark: bool) -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.theme_override = Some(dark);
    let note = &mut state.notes[0];
    note.private_comments.clear();
    note.reviews.clear();
    let part = "Most people tell you to visit in June, when the canals smell like sunscreen and every courtyard has music coming out of it.\nThey are right, but I fell for the city in November. The light goes at four, the trams glow, and nobody is performing summer for you.\n## What the cold does\nYou start to notice small things: the baker who props the door open, the last yellow leaves on the bridge.\n- A coat that finally earns its keep\n- Soup, twice a week\n- [ ] Walk home the long way\n> Winter is when a city stops selling itself.\nSo I stayed another year, and then another.\n";
    note.body = TextEdit::new(part.repeat(3)).with_return_inserts_newline(true);
    state
}

/// A note in two parts, with a divider between them.
fn divider_scene(dark: bool) -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.theme_override = Some(dark);
    state.notes[0].title = rune::TextEdit::new("Morning pages");
    state.notes[0].body = model::body_edit(
        "The kettle was on before the light was. I like the kitchen best when nobody has asked it for anything yet.\n---\nLater, the street woke up all at once: a van, two dogs, somebody laughing on the stairs.",
    );
    state
}

/// More notes than the sidebar can show at once.
fn long_sidebar_scene(dark: bool) -> State {
    let mut state = divider_scene(dark);
    let openings = [
        ("Letter to Mira", "You asked what the flat smells like. Mostly coffee, a little rain."),
        ("On walking slowly", "Nobody overtakes you on purpose. It only feels that way."),
        ("Things my father repaired", "The radio twice, the gate once, the same chair every winter."),
        ("Sunday soup", "Start with the onions and be patient with them."),
        ("The bridge at night", "Two cyclists, one lamp, and the river keeping its own time."),
        ("What the neighbours sing", "On Thursdays it comes through the wall, always the same verse."),
        ("A short list of windows", "The one above the bakery is lit before all the others."),
    ];
    for at in 0..21 {
        state.create_note_now();
        let (title, body) = openings[at % openings.len()];
        state.notes[0].title = TextEdit::new(title);
        state.notes[0].body = model::body_edit(body);
    }
    state.active = 0;
    state
}

/// A longer note in parts, for the outline at the left of the page.
fn placeholders_scene(dark: bool) -> State {
    let mut state = paragraphs_scene(dark);
    let body = "Nobody moves to Berlin for the winter. You arrive in June, when the canals are full of swimmers and the light refuses to leave, and you assume this is what it will always be like.\n\n## The first cold morning\nThen comes [TK the morning the heating broke], and the city shows you its other face. The light goes at four, the trams glow, and nobody is performing summer for you.\n\n[TK something about Frau Neumann and the coal cellar, she has to come in before the canal]\n\n## Walking home the long way\nMy grandmother used to say that you only know a street once you have walked it [TK].\n\n## Until June\nI know how this one ends: with the windows open, and the whole house listening to the same song.";
    state.notes[0].body = TextEdit::new(body).with_return_inserts_newline(true);
    state
}

fn ribbon_scene(dark: bool) -> State {
    let mut state = placeholders_scene(dark);
    let note = &state.notes[0];
    let at = note.body.text.find("\n\n## Until").unwrap();
    state.ribbons.lay(note, at, "The bridge at night, then straight to June");
    state
}

fn outline_scene(dark: bool) -> State {
    let mut state = paragraphs_scene(dark);
    let words = "The light goes at four, the trams glow, and nobody is performing summer for you. You start to notice small things: the baker who props the door open, the last yellow leaves on the bridge.\n";
    let parts = [
        "## The first cold morning",
        "### A coat that earns its keep",
        "### Soup, twice a *week*",
        "## Walking home the long way",
        "### Along the canal",
        "#### The bridge at night",
        "## What stays open",
        "## Why I stayed another year, and then another one after that",
        "### A short list of reasons",
        "## Until June",
    ];
    let body = parts.iter().map(|part| format!("{part}\n{}", words.repeat(3))).collect::<String>();
    state.notes[0].body =
        TextEdit::new(format!("{words}{body}")).with_return_inserts_newline(true);
    state
}

fn palette_search_scene(query: &str, dark: bool) -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.theme_override = Some(dark);
    state.palette_open = true;
    state.palette_query = TextEdit::new(query);
    state
}

fn sync_start_scene(dark: bool) -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.theme_override = Some(dark);
    state.sync.stage = SyncStage::Email;
    state
}

fn session_scene(soften: bool) -> State {
    let mut s = State::default();
    s.screen = Screen::Editor;
    s.theme_override = Some(false);
    s.sidebar_open = false;
    s.prefs.soften_paragraphs = soften;
    let now = crate::workspace::now_seconds();
    s.session.goal = sessions::SessionGoal::Minutes(25);
    s.session.start(now - 300.0, "draft", "Why I Love Berlin in November", 520);
    s.session.tick(now, "draft", "Why I Love Berlin in November", 590);
    let caret = s.notes[0].body.text.char_indices().nth(200).map_or(0, |(at, _)| at);
    s.notes[0].body.set_selection(caret, caret);
    s
}

/// A focus session with "Keep going" on: the sentences already written step back in three
/// quiet fades, and the sentence in hand stays bright.
fn keep_going_scene(dark: bool) -> State {
    let mut s = State::default();
    s.screen = Screen::Editor;
    s.active = 0;
    s.theme_override = Some(dark);
    s.sidebar_open = false;
    s.notes[0].private_comments.clear();
    s.notes[0].reviews.clear();
    let text = "Most people tell you to visit Berlin in June, when the canals smell like sunscreen and every patio hums until midnight. They are not wrong, exactly. They just miss the city that feels most honest.

In November the streets stop performing. Cafés fog from the inside. The yellow trams look like lanterns crossing the canal. You can walk from Kreuzberg to Mitte without hearing a single Bluetooth speaker. And the baker on the corner props the door";
    let mut body = TextEdit::new(text).with_return_inserts_newline(true);
    body.set_caret(text.len());
    body.focused = true;
    s.notes[0].body = body;
    let now = crate::workspace::now_seconds();
    s.session.goal = sessions::SessionGoal::Minutes(25);
    s.session.keep_going = true;
    s.session.start(now - 300.0, "sample", "Why I Love Berlin in November", 520);
    s.session.tick(now, "sample", "Why I Love Berlin in November", 590);
    keep_going::begin(&mut s);
    s
}

/// A sentence with three wordings in the editor, its caret in the passage so the quiet
/// control sits just below it.
fn versions_scene(dark: bool) -> State {
    let mut s = State::default();
    s.screen = Screen::Editor;
    s.active = 0;
    s.theme_override = Some(dark);
    s.notes[0].private_comments.clear();
    s.notes[0].reviews.clear();
    let text = "Most people tell you to visit Berlin in June, when the canals smell like sunscreen. You start to notice small things: the baker who props the door open, the last yellow leaves on the bridge.

The light goes at four and the trams glow against the grey.";
    let shown = "The light goes at four and the trams glow against the grey.";
    let start = text.find(shown).unwrap();
    let range = start..start + shown.len();
    let mut body = TextEdit::new(text).with_return_inserts_newline(true);
    body.set_selection(start + 12, start + 12);
    body.focused = true;
    s.notes[0].body = body;
    let record = versions::seed(
        text,
        &s.notes[0].draft_id,
        range,
        &[
            shown,
            "The light leaves at four, and the trams turn to lanterns.",
            "At four the city dims and the trams come on like lamps.",
        ],
        0,
    );
    s.versions.draft = Some(versions::draft_key(&s.notes[0]));
    s.versions.items = vec![record];
    s
}

fn main() {
    updates::packaging_self_test();
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--voice-selftest") {
        let voice = args.next().unwrap_or_default();
        std::process::exit(i32::from(!voice::self_test(&voice)));
    }
    paper_sheet::prepare();
    rune::gpu::register_wgsl_compiler();
    let spec = AppSpec::<State> {
        init: init_state,
        scenes: &[
            ("home", |s| {
                *s = State::default();
                s.screen = Screen::Home;
                s.theme_override = Some(false);
            }),
            ("new-sheet", |s| *s = paper_motion::new_scene(false, false)),
            ("new-sheet-dark", |s| *s = paper_motion::new_scene(true, false)),
            ("new-sheet-home", |s| *s = paper_motion::new_scene(false, true)),
            ("open", |s| *s = door::scene(false, false)),
            ("open-dark", |s| *s = door::scene(true, false)),
            ("quit", |s| *s = door::scene(false, true)),
            ("quit-dark", |s| *s = door::scene(true, true)),
            ("crumple", |s| *s = paper_motion::crumple_scene(false, false)),
            ("crumple-dark", |s| *s = paper_motion::crumple_scene(true, false)),
            ("sheet-back", |s| *s = paper_motion::crumple_scene(false, true)),
            ("placeholders", |s| *s = placeholders_scene(false)),
            ("placeholders-dark", |s| *s = placeholders_scene(true)),
            ("divider", |s| *s = divider_scene(false)),
            ("divider-dark", |s| *s = divider_scene(true)),
            ("long-sidebar", |s| *s = long_sidebar_scene(false)),
            ("long-sidebar-dark", |s| *s = long_sidebar_scene(true)),
            ("ribbon", |s| *s = ribbon_scene(false)),
            ("ribbon-dark", |s| *s = ribbon_scene(true)),
            ("ribbon-home", |s| {
                *s = ribbon_scene(false);
                s.screen = Screen::Home;
            }),
            ("ribbon-home-dark", |s| {
                *s = ribbon_scene(true);
                s.screen = Screen::Home;
            }),
            ("note-links", |s| *s = note_links::scene(false, "")),
            ("list-new-item", |s| {
                s.screen = Screen::Editor;
                s.active = 0;
                s.theme_override = Some(false);
                s.notes[0].private_comments.clear();
                s.notes[0].reviews.clear();
                s.notes[0].body = TextEdit::new("- test point here\n- another point\n- ").with_return_inserts_newline(true);
                let end = s.notes[0].body.text.len();
                s.notes[0].body.set_selection(end, end);
            }),
            ("note-links-dark", |s| *s = note_links::scene(true, "")),
            ("note-links-menu", |s| *s = note_links::scene(false, "menu")),
            ("note-links-new", |s| *s = note_links::scene(true, "new")),
            ("note-links-card", |s| *s = note_links::scene(false, "card")),
            ("note-links-card-dark", |s| *s = note_links::scene(true, "card")),
            ("finished", |s| *s = finished::scene(false, finished::Filter::All)),
            ("finished-dark", |s| *s = finished::scene(true, finished::Filter::All)),
            ("finished-only", |s| *s = finished::scene(false, finished::Filter::Finished)),
            ("finished-filter", |s| {
                *s = finished::scene(false, finished::Filter::All);
                s.finished.menu_open = true;
            }),
            ("finished-asking", |s| *s = finished::asking_scene(false)),
            ("welcome", |s| *s = welcome::scene(false)),
            ("welcome-dark", |s| *s = welcome::scene(true)),
            ("first-page", |s| *s = first_page::scene(false, first_page::Step::Writing)),
            ("first-page-dark", |s| *s = first_page::scene(true, first_page::Step::Writing)),
            ("first-page-answered", |s| *s = first_page::scene(false, first_page::Step::Answered)),
            ("first-page-finished", |s| *s = first_page::scene(false, first_page::Step::Finished)),
            ("welcome-note", |s| *s = first_page::note_scene(false)),
            ("first-page-answered-dark", |s| *s = first_page::scene(true, first_page::Step::Answered)),
            ("usage-ask", |s| *s = usage::scene(false, false)),
            ("usage-ask-dark", |s| *s = usage::scene(true, false)),
            ("usage-settings", |s| *s = usage::scene(false, true)),
            ("finished-home", |s| *s = finished::home_scene(false)),
            ("finished-home-dark", |s| *s = finished::home_scene(true)),
            ("finished-falling", |s| *s = finished::pressing_scene(false, 0.32)),
            ("finished-pressed", |s| *s = finished::pressing_scene(false, 0.55)),
            ("outline", |s| *s = outline_scene(false)),
            ("outline-dark", |s| *s = outline_scene(true)),
            ("proof", |s| *s = proof::scene(false)),
            ("proof-dark", |s| *s = proof::scene(true)),
            ("proof-voice", |s| *s = proof::voice_scene(false, voice::Download::Absent)),
            ("proof-voice-loading", |s| *s = proof::voice_scene(false, voice::Download::Running(42))),
            ("proof-voices", |s| *s = proof::voice_scene(false, voice::Download::Ready)),
            ("proof-voices-dark", |s| *s = proof::voice_scene(true, voice::Download::Ready)),
            ("editor", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.active = 0;
                s.theme_override = Some(false);
            }),
            ("editor-dark", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.active = 0;
                s.theme_override = Some(true);
            }),
            ("editor-collapsed", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.active = 0;
                s.sidebar_open = false;
                s.theme_override = Some(false);
            }),
            ("palette", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.palette_open = true;
                s.theme_override = Some(false);
            }),
            ("palette-search", |s| *s = palette_search_scene("light", false)),
            ("palette-search-notes", |s| {
                *s = palette_search_scene("edit", false);
                s.notes[2].title = TextEdit::new("Editing by hand");
            }),
            ("palette-search-dark", |s| *s = palette_search_scene("light", true)),
            ("folders", |s| {
                *s = folders_scene();
            }),
            ("folders-nested", |s| {
                *s = nested_folders_scene();
            }),
            ("image-selected", |s| {
                *s = image_scene();
            }),
            ("switcher", |s| {
                *s = switcher_scene();
            }),
            ("comparison", |s| {
                *s = comparison_scene(false);
            }),
            ("comparison-dark", |s| {
                *s = comparison_scene(true);
            }),
            ("comments", |s| {
                *s = comments_scene(false);
            }),
            ("comment-thread", |s| {
                *s = comment_thread_scene(false, true);
            }),
            ("comment-thread-closed", |s| {
                *s = comment_thread_scene(false, false);
            }),
            ("comment-thread-dark", |s| {
                *s = comment_thread_scene(true, true);
            }),
            ("comments-dark", |s| {
                *s = comments_scene(true);
            }),
            ("stash", |s| {
                *s = stash_scene();
            }),
            ("slip", |s| {
                *s = slip::slip_scene(
                    "Ask the framer about walnut shelves before Thursday — and whether the hinge can be brass.",
                    false,
                );
            }),
            ("slip-empty", |s| {
                *s = slip::slip_scene("", false);
            }),
            ("slip-dark", |s| {
                *s = slip::slip_scene(
                    "Ask the framer about walnut shelves before Thursday — and whether the hinge can be brass.",
                    true,
                );
            }),
            ("slips-home", |s| {
                *s = slip::home_scene(false);
            }),
            ("slips-home-dark", |s| {
                *s = slip::home_scene(true);
            }),
            ("slips-stash", |s| {
                *s = slip::stash_scene(false);
            }),
            ("slips-stash-dark", |s| {
                *s = slip::stash_scene(true);
            }),
            ("settings", |s| {
                *s = settings_scene();
            }),
            ("settings-writing", |s| {
                *s = settings_scene();
                s.settings.tab = settings::SettingsTab::Writing;
            }),
            ("settings-ask", |s| {
                *s = settings_scene();
                s.settings.tab = settings::SettingsTab::AskMatilde;
                s.theme_override = Some(true);
            }),
            ("assist-menu", |s| *s = assist_menu_scene(false)),
            ("assist-menu-dark", |s| *s = assist_menu_scene(true)),
            ("assist-menu-empty", |s| {
                *s = assist_menu_scene(false);
                s.notes[0].goal = TextEdit::new("");
            }),
            ("more-menu", |s| {
                *s = settings_scene();
                s.assist.settings.open = false;
                s.more_menu_open = true;
            }),
            ("more-menu-export", |s| {
                *s = settings_scene();
                s.assist.settings.open = false;
                s.more_menu_open = true;
                s.more_export_open = true;
            }),
            ("more-menu-dark", |s| {
                *s = settings_scene();
                s.assist.settings.open = false;
                s.more_menu_open = true;
                s.theme_override = Some(true);
            }),
            ("sidebar-menu", |s| {
                *s = settings_scene();
                s.assist.settings.open = false;
                s.sidebar_context_menu = Some(SidebarContextMenu { note_index: 0, x: 80.0, y: 200.0 });
            }),
            ("sync-email", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                s.sync.stage = SyncStage::Email;
                s.sync.email = TextEdit::new("anna@example.com");
            }),
            ("sync-start", |s| *s = sync_start_scene(false)),
            ("sync-start-dark", |s| *s = sync_start_scene(true)),
            ("sync-code-half", |s| {
                *s = sync_start_scene(false);
                s.sync.stage = SyncStage::Code;
                s.sync.email = TextEdit::new("anna@example.com");
                s.sync.code = "123".into();
            }),
            ("sync-code", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                s.sync.stage = SyncStage::Code;
                s.sync.email = TextEdit::new("anna@example.com");
                s.sync.code = "12345".into();
            }),
            ("sync-key", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                s.sync.stage = SyncStage::KeyShow;
                s.sync.key_words = "hawk jelly alone omit illness fee theme recall trouble govern aisle enhance"
                    .split(' ')
                    .map(str::to_string)
                    .collect();
                s.sync.saved_confirmed = true;
            }),
            ("sync-key-enter", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                s.sync.stage = SyncStage::KeyEnter;
                s.sync.phrase = TextEdit::new("hawk jelly alone omit ill");
                s.sync.update_phrase_suggestions();
            }),
            ("sync-status", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                s.sync.stage = SyncStage::Status;
                s.sync.signed_in = true;
                s.sync.last_report = Some(crate::sync::engine::SyncReport {
                    pushed: 3,
                    applied: 5,
                    conflicts: 1,
                    ..Default::default()
                });
            }),
            ("sync-status-dark", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(true);
                s.sync.stage = SyncStage::Status;
                s.sync.signed_in = true;
                s.sync.last_report = Some(crate::sync::engine::SyncReport {
                    pushed: 0,
                    applied: 0,
                    ..Default::default()
                });
            }),
            ("session-setup", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                s.session.open_setup();
                s.session.goal = crate::sessions::SessionGoal::Minutes(25);
            }),
            ("session-summary", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                let now = crate::workspace::now_seconds();
                s.session.last_record = Some(crate::sessions::WritingSessionRecord {
                    id: "s1".into(),
                    draft_id: "d1".into(),
                    note_title: "Why I Love Berlin in November".into(),
                    started_at: now - 1500.0,
                    ended_at: now,
                    seconds: 1500,
                    words_added: 412,
                    goal: crate::sessions::SessionGoal::Minutes(25),
                    goal_reached: true,
                });
                s.session.modal = SessionModal::Summary;
            }),
            ("session-week", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                let now = crate::workspace::now_seconds();
                let monday = crate::sessions::WritingWeek::interval_containing(now, chrono::Weekday::Mon).0;
                let sessions = vec![
                    crate::sessions::WritingSessionRecord {
                        id: "a".into(), draft_id: "d".into(), note_title: "Letter".into(),
                        started_at: monday + 9.0 * 3600.0, ended_at: monday + 9.0 * 3600.0 + 1500.0,
                        seconds: 1500, words_added: 412, goal: crate::sessions::SessionGoal::Minutes(25),
                        goal_reached: true,
                    },
                    crate::sessions::WritingSessionRecord {
                        id: "b".into(), draft_id: "d".into(), note_title: "Letter".into(),
                        started_at: monday + 2.0 * 86_400.0 + 10.0 * 3600.0, ended_at: monday + 2.0 * 86_400.0 + 10.0 * 3600.0 + 900.0,
                        seconds: 900, words_added: 210, goal: crate::sessions::SessionGoal::None,
                        goal_reached: false,
                    },
                ];
                s.session.week = Some(crate::sessions::WritingWeek::containing(now, &sessions, chrono::Weekday::Mon));
                s.session.modal = SessionModal::Week;
            }),
            ("feedback", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.active = 0;
                s.theme_override = Some(false);
                s.feedback.present();
                s.feedback.message = rune::TextEdit::new("The slash menu closed when I pressed Escape.")
                    .with_return_inserts_newline(true);
            }),
            ("feedback-sending", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                s.feedback.present();
                s.feedback.message = rune::TextEdit::new("The slash menu closed when I pressed Escape.")
                    .with_return_inserts_newline(true);
                s.feedback.busy = true;
            }),
            ("share-links", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                margin_links::seed_sample_link(s);
            }),
            ("share-new", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.theme_override = Some(false);
                s.sync.signed_in = true;
                s.share.open = true;
            }),
            ("feedback-dark", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.active = 0;
                s.theme_override = Some(true);
                s.feedback.present();
            }),
            ("slash", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.active = 0;
                s.theme_override = Some(false);
                let mut body = TextEdit::new("Most people tell you to visit Berlin in June.

/");
                body.focused = true;
                body.set_caret(body.text.len());
                s.notes[0].body = body;
                s.sync_slash();
            }),
            ("slash-dark", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.active = 0;
                s.theme_override = Some(true);
                let mut body = TextEdit::new("Most people tell you to visit Berlin in June.

/he");
                body.focused = true;
                body.set_caret(body.text.len());
                s.notes[0].body = body;
                s.sync_slash();
            }),
            ("selection", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.active = 0;
                s.theme_override = Some(false);
                let mut body = TextEdit::new("Most people tell you to visit Berlin in June, when the canals smell like sunscreen.").with_return_inserts_newline(true);
                body.focused = true;
                body.set_selection(36, 50);
                s.notes[0].body = body;
            }),
            ("paragraphs", |s| *s = paragraphs_scene(false)),
            ("paragraphs-dark", |s| *s = paragraphs_scene(true)),
            ("session-active", |s| *s = session_scene(false)),
            ("session-softened", |s| *s = session_scene(true)),
            ("session-softened-dark", |s| {
                *s = session_scene(true);
                s.theme_override = Some(true);
            }),
            ("session-menu", |s| {
                *s = session_scene(false);
                s.session.menu_open = true;
            }),
            ("keep-going", |s| *s = keep_going_scene(false)),
            ("keep-going-dark", |s| *s = keep_going_scene(true)),
            ("versions", |s| *s = versions_scene(false)),
            ("versions-dark", |s| *s = versions_scene(true)),
        ],
        poll: Some(poll_state),
        on_key: Some(handle_global_key),
        ..AppSpec::new("Matilde (Rune)", (1240.0, 820.0), init_state, view)
    };

    let mut app = window_app(windows::MAIN, spec);
    if !is_tooling_run() {
        slip::install_live();
        let mut state = State::launch();
        let unfolds = state.begin_opening();
        if unfolds || state.screen == Screen::Welcome {
            app = app.compositor(paper_sheet::Stage::opening());
        }
        if state.begin_see_through() || unfolds {
            app = app.transparent(true).on_window(|native| {
                windows::attach(windows::MAIN, native);
                windows::show_frame(windows::MAIN, false);
            });
        }
        LAUNCHED.set(Some(state));
    }
    app.run();
}

/// Drives the real view headlessly: where cards and menus land, and that menus open in full.
#[cfg(test)]
mod surface_tests {
    use super::*;
    use rune::{Env, Runtime};
    use std::fs;

    fn editor() -> Runtime<State> {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.active = 0;
        state.theme_override = Some(false);
        state.notes[0].private_comments.clear();
        state.notes[0].reviews.clear();
        let paragraph = "A quiet paragraph about canals, trains and the first cold morning. ";
        let body = (0..14).map(|_| paragraph.repeat(3)).collect::<Vec<_>>().join("\n\n");
        state.notes[0].body = TextEdit::new(body).with_return_inserts_newline(true);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime
    }

    fn settle(runtime: &mut Runtime<State>) {
        for _ in 0..90 {
            runtime.frame(1.0 / 60.0);
        }
    }

    fn level(runtime: &Runtime<State>, card: &str, range: std::ops::Range<usize>) -> f32 {
        let body = format!("body-{}", runtime.state.notes[0].id);
        let passage = runtime.text_range_rects(&body, range)[0];
        let (card, _) = runtime.presented(card).expect("the card is shown");
        card[1] - passage[1]
    }

    #[test]
    fn a_new_comment_sits_level_with_its_passage() {
        let mut runtime = editor();
        let range = 1250..1290;
        let mut added = None;
        runtime.update(|s, tx| {
            tx.animated();
            added = s.add_private_comment_range(1250..1290);
        });
        let id = added.unwrap();
        for _ in 0..12 {
            runtime.frame(1.0 / 60.0);
        }
        let (_, opacity) = runtime.presented(&format!("margin-private-{id}")).unwrap();
        assert!(opacity > 0.99, "card is still at {opacity} opacity");
        settle(&mut runtime);
        let offset = level(&runtime, &format!("margin-private-{id}"), range);
        assert!((-24.0..=8.0).contains(&offset), "card is {offset} points from its passage");
    }

    #[test]
    fn an_empty_thread_leaves_when_it_is_closed() {
        let mut runtime = editor();
        let id = runtime.state.begin_selection_thread(20..40).unwrap();
        assert!(runtime.state.comment_by_id(id).is_some());
        runtime.state.close_margin();
        assert!(runtime.state.comment_by_id(id).is_none());
        let id = runtime.state.add_private_comment_range(20..40).unwrap();
        runtime.state.close_margin();
        assert!(runtime.state.private_comment_by_id(id).is_none());
    }

    #[test]
    fn menus_open_in_full_at_their_own_height() {
        let mut runtime = editor();
        runtime.update(|s, tx| {
            tx.animated();
            s.more_menu_open = true;
        });
        runtime.frame(1.0 / 60.0);
        let (rect, opacity) = runtime.presented("more-menu-card").unwrap();
        assert_eq!(opacity, 1.0);
        assert!(rect[3] < 460.0, "menu is {} points tall", rect[3]);

        runtime.update(|s, tx| {
            tx.animated();
            s.more_menu_open = false;
            s.sidebar_context_menu = Some(SidebarContextMenu { note_index: 0, x: 80.0, y: 200.0 });
        });
        runtime.frame(1.0 / 60.0);
        let (rect, opacity) = runtime.presented("sidebar-context-menu").unwrap();
        assert_eq!(opacity, 1.0);
        assert!(rect[3] < 420.0);
    }

    #[test]
    fn what_you_are_going_for_is_asked_with_the_review_not_on_the_page() {
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].goal = TextEdit::new("");
            s.assist.config.model.clear();
            // The note as opened: nothing written on the page since.
            s.observe_edits_at(0.0);
        });
        settle(&mut runtime);
        let key = format!("goal-{}", runtime.state.notes[0].id);
        assert!(runtime.presented(&key).is_none(), "nothing under the title");
        runtime.update(|s, _tx| s.assist_menu_open = true);
        settle(&mut runtime);
        let (line, _) = runtime.presented(&key).expect("the line is in the menu");
        click_at(&mut runtime, line[0] + 20.0, line[1] + line[3] / 2.0);
        assert!(runtime.state.assist_menu_open, "clicking into the line keeps the menu open");
        assert!(runtime.state.notes[0].goal.focused);
        // A press on the box's edge, beside the text, stays in the line too.
        click_at(&mut runtime, line[0] - 6.0, line[1] - 4.0);
        assert!(runtime.state.assist_menu_open && runtime.state.notes[0].goal.focused);
        runtime.key(KeyEvent { key: Key::Text("Convince a skeptic".into()), mods: rune::Mods::NONE });
        settle(&mut runtime);
        runtime.update(|s, _tx| { s.observe_edits_at(1.0); });
        settle(&mut runtime);
        assert!(runtime.state.assist_menu_open, "typing in the line keeps the menu open");
        assert_eq!(runtime.state.notes[0].goal.text, "Convince a skeptic");
        assert!(runtime.state.notes[0].is_dirty(), "it is saved with the note");
        runtime.key(KeyEvent { key: Key::Enter, mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert!(!runtime.state.assist_menu_open);
        assert!(runtime.state.assist.error.is_some(), "Return asks for the review, which needs a model here");
    }

    #[test]
    fn the_note_menu_is_short_and_export_unfolds_in_it() {
        let mut runtime = editor();
        runtime.update(|s, _tx| s.more_menu_open = true);
        settle(&mut runtime);
        let short = runtime.presented("more-menu-card").unwrap().0[3];
        assert!(short < 300.0, "menu is {short} points tall");
        let export = runtime.presented("more-menu-export").unwrap().0;
        click_at(&mut runtime, export[0] + 20.0, export[1] + export[3] / 2.0);
        assert!(runtime.state.more_menu_open && runtime.state.more_export_open);
        assert!(runtime.presented("more-menu-card").unwrap().0[3] > short + 60.0);
        // What left the menu is still in the palette.
        runtime.update(|s, _tx| open_palette(s));
        for (query, target) in [("add comment", PaletteTarget::AddComment), ("your week", PaletteTarget::YourWeek)] {
            runtime.update(move |s, _tx| s.palette_query = TextEdit::new(query));
            let groups = palette_groups(&runtime.state);
            assert!((0..groups.len()).any(|index| groups.target(index) == Some(target.clone())), "{query}");
        }
    }

    /// A real click: the button goes down, a few frames pass, and it comes up again.
    fn click_at(runtime: &mut Runtime<State>, x: f32, y: f32) {
        runtime.pointer_move(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_down(x, y);
        for _ in 0..8 {
            runtime.frame(1.0 / 60.0);
        }
        runtime.pointer_up(x, y);
        settle(runtime);
    }

    fn click_button(runtime: &mut Runtime<State>, within: &str, name: &str) {
        let rect = runtime.find_by_role_in(within, "button", name).expect(name).rect;
        click_at(runtime, rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    }

    fn select(runtime: &mut Runtime<State>, start: usize, end: usize) {
        runtime.poll = Some(poll_state);
        runtime.update(|s, tx| {
            tx.focus(format!("body-{}", s.notes[0].id), false);
        });
        runtime.frame(1.0 / 60.0);
        runtime.update(|s, _tx| s.notes[0].body.set_selection(start, end));
        settle(runtime);
    }

    #[test]
    fn the_selection_pill_waits_until_the_selecting_is_done() {
        let mut runtime = editor();
        runtime.poll = Some(poll_state);
        let body = format!("body-{}", runtime.state.notes[0].id);
        let from = runtime.text_range_rects(&body, 8..9)[0];
        let to = runtime.text_range_rects(&body, 40..41)[0];
        let y = from[1] + from[3] / 2.0;
        runtime.pointer_down(from[0], y);
        assist::pointer_held(true);
        for step in 1..=10 {
            runtime.pointer_move(from[0] + (to[0] - from[0]) * step as f32 / 10.0, y);
            runtime.frame(1.0 / 60.0);
            assert!(runtime.presented("selection-pill").is_none(), "still dragging");
        }
        // Holding still with the button down is not done either.
        settle(&mut runtime);
        let (start, end) = runtime.state.notes[0].body.range();
        assert!(start != end, "the drag selects");
        assert!(runtime.presented("selection-pill").is_none(), "still held");
        runtime.pointer_up(to[0], y);
        assist::pointer_held(false);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented("selection-pill").is_none(), "a moment first");
        let mut entrance = Vec::new();
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
            entrance.extend(runtime.presented("selection-pill"));
        }
        assert!(entrance.iter().any(|(_, opacity)| *opacity > 0.05 && *opacity < 0.95), "it fades in");
        assert!(entrance.last().unwrap().1 > 0.99);
        assert!(runtime.presented("selection-pill").is_some());

        // Selecting further with the keyboard puts it away until the next pause.
        runtime.key(KeyEvent { key: Key::Right, mods: rune::Mods::SHIFT });
        settle(&mut runtime);
        assert_ne!(runtime.state.notes[0].body.range(), (start, end));
        assert!(runtime.presented("selection-pill").is_some());

        // A new press puts it away at once.
        runtime.pointer_down(from[0], y);
        assist::pointer_held(true);
        for _ in 0..12 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented("selection-pill").is_none());
        runtime.pointer_up(from[0], y);
        assist::pointer_held(false);
        settle(&mut runtime);
        assert!(runtime.presented("selection-pill").is_none(), "nothing is selected");
    }

    #[test]
    fn the_selection_pill_starts_a_comment_or_a_thread() {
        let mut runtime = editor();
        select(&mut runtime, 20, 48);
        click_button(&mut runtime, "selection-pill", "Comment");
        let note = &runtime.state.notes[0];
        assert_eq!(note.private_comments.len(), 1);
        let id = note.private_comments[0].id;
        assert!(runtime.presented(&format!("comment-text-{id}")).is_some());
        assert!(runtime.state.notes[0].private_comments[0].editor.focused);

        let mut runtime = editor();
        select(&mut runtime, 20, 48);
        click_button(&mut runtime, "selection-pill", "Ask Matilde");
        assert_eq!(runtime.state.notes[0].reviews.len(), 1);
        let id = runtime.state.notes[0].reviews[0].comments[0].id;
        assert!(runtime.presented(&format!("ask-composer-{id}")).is_some());
        assert!(runtime.state.assist.composer_text(id).focused);
    }

    #[test]
    fn paragraphs_stand_apart_and_clicks_still_place_the_caret() {
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new("One\nTwo\n\nThree\n- [ ] Task\nEnd").with_return_inserts_newline(true);
        });
        settle(&mut runtime);
        let body = format!("body-{}", runtime.state.notes[0].id);
        let top = |runtime: &Runtime<State>, word: &str| {
            let at = runtime.state.notes[0].body.text.find(word).unwrap();
            runtime.text_range_rects(&body, at..at + word.len())[0]
        };
        let (one, two, three) = (top(&runtime, "One"), top(&runtime, "Two"), top(&runtime, "Three"));
        assert!((two[1] - one[1] - 44.0).abs() < 1.5, "one Return moves down {}", two[1] - one[1]);
        assert!((three[1] - two[1] - 56.0).abs() < 1.5, "an empty line moves down {}", three[1] - two[1]);

        // In the words, and in the space below them.
        click_at(&mut runtime, two[0] + two[2] + 40.0, two[1] + 14.0);
        assert_eq!(runtime.state.notes[0].body.range(), (7, 7));
        click_at(&mut runtime, one[0] + 60.0, one[1] + 28.0 + 8.0);
        assert_eq!(runtime.state.notes[0].body.range(), (3, 3));
        assert!(runtime.state.notes[0].body.focused);

        // The checkbox is still level with its line.
        let task = top(&runtime, "Task");
        let (tick, _) = runtime.presented(&format!("task-{body}-4")).unwrap();
        assert!((tick[1] + tick[3] / 2.0 - task[1] - task[3] / 2.0).abs() < 5.0);
    }

    fn typed(runtime: &mut Runtime<State>, words: &str) {
        for letter in words.chars() {
            runtime.key(KeyEvent { key: Key::Text(letter.to_string()), mods: rune::Mods::NONE });
            runtime.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn a_new_list_item_opens_where_its_words_will_be() {
        // Nothing else in these notes is concealed, which is when the space used to slip.
        let long = "- item\n".repeat(12) + "- two";
        for (body, marker) in [
            ("- one\n- two", 2),
            (long.as_str(), 2),
            ("1. one\n2. two", 3),
            ("- [ ] one\n- [ ] two", 6),
            ("- one\n  - two", 4),
            ("> one\n> two", 2),
            ("[TK]\n[TK]\n[TK the storm]\n[TK]", 0),
            ("one\n\n------\n\n[TK] two", 0),
        ] {
            let mut runtime = editor();
            runtime.update(|s, _tx| {
                s.notes[0].body = TextEdit::new(body).with_return_inserts_newline(true);
            });
            let end = body.len();
            select(&mut runtime, end, end);
            let field = format!("body-{}", runtime.state.notes[0].id);
            let spaces = |runtime: &Runtime<State>| {
                (0..20)
                    .map_while(|i| runtime.presented(&format!("{field}-gap-{i}")))
                    .map(|(rect, _)| rect[1])
                    .collect::<Vec<_>>()
            };
            runtime.key(KeyEvent { key: Key::Enter, mods: rune::Mods::NONE });
            settle(&mut runtime);
            let opened = spaces(&runtime);
            typed(&mut runtime, "words");
            settle(&mut runtime);
            let written = spaces(&runtime);
            // A paragraph only gets its own space once it has words.
            assert_eq!(opened, written[..opened.len()], "{body:?}");
            assert!(written.windows(2).all(|pair| pair[1] - pair[0] >= 28.0), "{body:?}: {written:?}");
            if marker > 0 {
                assert_eq!(opened.len(), written.len(), "{body:?}");
            }
        }
    }

    #[test]
    fn the_caret_never_rests_inside_a_list_marker() {
        for body in ["- one\n- two", "> one\n> two"] {
            let mut runtime = editor();
            runtime.update(|s, _tx| {
                s.notes[0].body = TextEdit::new(body).with_return_inserts_newline(true);
            });
            select(&mut runtime, 8, 8);
            let mut places = Vec::new();
            for key in [Key::Left, Key::Left, Key::Right, Key::Right] {
                runtime.key(KeyEvent { key, mods: rune::Mods::NONE });
                runtime.frame(1.0 / 60.0);
                places.push(runtime.state.notes[0].body.range().0);
            }
            eprintln!("{places:?}");
            assert!(!places.contains(&7), "{places:?}");
        }
    }

    fn placeholders() -> Runtime<State> {
        let mut runtime = Runtime::new(placeholders_scene(false), view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        settle(&mut runtime);
        runtime
    }

    #[test]
    fn a_placeholder_is_typed_left_and_written_over() {
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new("Then came. After").with_return_inserts_newline(true);
        });
        select(&mut runtime, 9, 9);
        typed(&mut runtime, " TK the storm");
        runtime.key(KeyEvent { key: Key::Enter, mods: rune::Mods::NONE });
        typed(&mut runtime, "!");
        assert_eq!(runtime.state.notes[0].body.text, "Then came [TK the storm]!. After");
        settle(&mut runtime);
        // The next key after a click writes in its place.
        let body = format!("body-{}", runtime.state.notes[0].id);
        let rect = runtime.text_range_rects(&body, 14..23)[0];
        click_at(&mut runtime, rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        assert_eq!(runtime.state.notes[0].body.range(), (10, 24));
        assert!(runtime.find_by_role_in("selection-pill", "button", "Comment").is_err());
        typed(&mut runtime, "rain");
        assert_eq!(runtime.state.notes[0].body.text, "Then came rain!. After");
    }

    #[test]
    fn the_outline_leads_to_a_placeholder() {
        let mut runtime = placeholders();
        let (dot, _) = runtime.presented("outline-gap-1").unwrap();
        runtime.pointer_move(dot[0] + 14.0, dot[1] + dot[3] / 2.0);
        settle(&mut runtime);
        let (row, _) = runtime.presented("outline-gap-1").unwrap();
        click_at(&mut runtime, row[0] + 90.0, row[1] + row[3] / 2.0);
        let body = &runtime.state.notes[0].body;
        let (from, to) = body.range();
        assert!(body.text[from..to].starts_with("[TK something"));
        assert!(body.focused);
        runtime.update(|s, tx| gaps::next(s, tx));
        settle(&mut runtime);
        let body = &runtime.state.notes[0].body;
        assert_eq!(&body.text[body.range().0..body.range().1], "[TK]");
    }

    #[test]
    fn a_ribbon_is_left_written_on_and_brings_you_back() {
        let mut runtime = editor();
        let end = runtime.state.notes[0].body.text.len();
        let id = runtime.state.notes[0].id;
        select(&mut runtime, end - 10, end - 10);
        runtime.update(|s, tx| ribbon::leave(s, tx));
        settle(&mut runtime);
        typed(&mut runtime, "The bridge");
        assert_eq!(runtime.state.ribbons.of(&runtime.state.notes[0]).unwrap().words.text, "The bridge");
        assert_eq!(runtime.state.notes[0].body.text.len(), end);
        runtime.key(KeyEvent { key: Key::Enter, mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert!(runtime.state.notes[0].body.focused);

        runtime.update(|s, tx| {
            tx.focus(format!("body-{id}"), false);
            s.go_home();
        });
        settle(&mut runtime);
        runtime.update(|s, _tx| s.open_note(0));
        runtime.frame(1.0 / 60.0);
        runtime.update(|s, tx| ribbon::arrive(s, tx));
        settle(&mut runtime);
        assert_eq!(runtime.state.notes[0].body.range(), (end, end));
        let (strip, _) = runtime.presented(&format!("ribbon-{id}")).unwrap();
        assert!(strip[1] > 60.0 && strip[1] + strip[3] < 820.0, "{strip:?}");

        runtime.update(|s, tx| ribbon::leave(s, tx));
        assert!(runtime.state.ribbons.of(&runtime.state.notes[0]).is_none());
    }

    fn outlined() -> Runtime<State> {
        let mut runtime = Runtime::new(outline_scene(false), view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        settle(&mut runtime);
        runtime
    }

    fn line_width(runtime: &Runtime<State>, index: usize) -> f32 {
        runtime.presented(&format!("outline-line-{index}")).unwrap().0[2]
    }

    #[test]
    fn the_outline_sits_in_the_margin_halfway_down_the_page() {
        let runtime = outlined();
        let (stage, _) =
            runtime.presented(&format!("paper-stage-{}", runtime.state.notes[0].id)).unwrap();
        let (rail, _) = runtime.presented("outline-rail").unwrap();
        let (body, _) = runtime.presented(&format!("body-{}", runtime.state.notes[0].id)).unwrap();
        assert!((rail[1] + rail[3] / 2.0 - stage[1] - stage[3] / 2.0).abs() < 1.0);
        assert!(rail[0] >= stage[0] && rail[0] + rail[2] <= body[0], "{rail:?} {body:?}");
        assert!(line_width(&runtime, 0) > line_width(&runtime, 1));
        assert!(line_width(&runtime, 4) > line_width(&runtime, 5));
        assert_eq!(runtime.presented("outline-card").unwrap().1, 0.0);
        // Nothing to find your way in: a note without headings has no lines.
        assert!(editor().presented("outline-rail").is_none());
    }

    #[test]
    fn the_outline_follows_the_scroll() {
        let mut runtime = outlined();
        let before = line_width(&runtime, 9);
        for _ in 0..12 {
            runtime.wheel(800.0, 500.0, -900.0);
            settle(&mut runtime);
        }
        if line_width(&runtime, 9) == before {
            for _ in 0..12 {
                runtime.wheel(800.0, 500.0, 900.0);
                settle(&mut runtime);
            }
        }
        assert!(line_width(&runtime, 9) > before + 4.0);
        assert!(line_width(&runtime, 0) < 19.0);
    }

    #[test]
    fn the_outline_opens_under_the_pointer_and_goes_where_you_press() {
        let mut runtime = outlined();
        let caret = runtime.state.notes[0].body.range();
        let (line, _) = runtime.presented("outline-row-6").unwrap();
        runtime.pointer_move(line[0] + 14.0, line[1] + line[3] / 2.0);
        settle(&mut runtime);
        let (card, opacity) = runtime.presented("outline-card").unwrap();
        assert_eq!(opacity, 1.0);
        assert!(card[2] > 200.0 && card[3] > 250.0, "{card:?}");
        let (stage, _) =
            runtime.presented(&format!("paper-stage-{}", runtime.state.notes[0].id)).unwrap();
        assert!((card[1] + card[3] / 2.0 - stage[1] - stage[3] / 2.0).abs() < 1.0);

        for index in [6usize, 1, 9] {
            let (row, _) = runtime.presented(&format!("outline-row-{index}")).unwrap();
            click_at(&mut runtime, row[0] + 90.0, row[1] + row[3] / 2.0);
            settle(&mut runtime);
            settle(&mut runtime);
            let body = format!("body-{}", runtime.state.notes[0].id);
            let text = runtime.state.notes[0].body.text.clone();
            let styled = markdown::style_markdown(&text, None, Paper::of(false));
            let at = runtime.text_range_rects(&body, styled.headings[index].range.clone())[0];
            assert!(at[1] - stage[1] > 72.0 && at[1] - stage[1] < 700.0, "{index}: {at:?}");
            if index != 9 {
                assert!(at[1] - stage[1] < 100.0, "{index}: {at:?}");
            }
            assert!(line_width(&runtime, index) > 13.0);
        }
        assert_eq!(runtime.state.notes[0].body.range(), caret);

        runtime.pointer_move(1000.0, 500.0);
        settle(&mut runtime);
        assert_eq!(runtime.presented("outline-card").unwrap().1, 0.0);
        assert!(runtime.presented("outline-rail").unwrap().0[2] < 50.0);
    }

    #[test]
    fn a_long_outline_stays_inside_the_window() {
        let mut state = outline_scene(false);
        let body = (0..90).map(|n| format!("## Part {n}\nWords.\n")).collect::<String>();
        state.notes[0].body = TextEdit::new(body).with_return_inserts_newline(true);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        settle(&mut runtime);
        let (rail, _) = runtime.presented("outline-rail").unwrap();
        assert!(rail[3] < 520.0, "{rail:?}");
        runtime.pointer_move(rail[0] + 14.0, rail[1] + rail[3] / 2.0);
        settle(&mut runtime);
        let (card, _) = runtime.presented("outline-card").unwrap();
        assert!(card[1] > 48.0 && card[1] + card[3] < 772.0, "{card:?}");
        let before = runtime.presented("outline-row-50").unwrap().0[1];
        runtime.wheel(card[0] + 80.0, card[1] + 200.0, -200.0);
        settle(&mut runtime);
        let mut after = runtime.presented("outline-row-50").unwrap().0[1];
        if after == before {
            runtime.wheel(card[0] + 80.0, card[1] + 200.0, 200.0);
            settle(&mut runtime);
            after = runtime.presented("outline-row-50").unwrap().0[1];
        }
        assert_ne!(before, after);
    }

    #[test]
    fn the_title_moves_into_the_top_bar_while_scrolling() {
        let mut runtime = editor();
        assert!(runtime.presented("scrolled-title").is_none());
        runtime.wheel(800.0, 500.0, -600.0);
        settle(&mut runtime);
        if runtime.presented("scrolled-title").is_none() {
            runtime.wheel(800.0, 500.0, 600.0);
            settle(&mut runtime);
        }
        let (title, _) = runtime.presented("scrolled-title").expect("the title is in the top bar");
        assert_eq!(runtime.state.title_progress.get(), 1.0);
        let (bar, _) = runtime.presented("editor-top-bar").unwrap();
        assert!((title[0] + title[2] / 2.0 - bar[0] - bar[2] / 2.0).abs() < 1.0);
        assert!(title[2] <= 300.0);

        click_at(&mut runtime, title[0] + title[2] / 2.0, title[1] + title[3] / 2.0);
        settle(&mut runtime);
        assert!(runtime.presented("scrolled-title").is_none());
        assert_eq!(runtime.state.title_progress.get(), 0.0);
    }

    #[test]
    fn clicking_a_slash_command_inserts_it() {
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new("/todo").with_return_inserts_newline(true);
        });
        select(&mut runtime, 5, 5);
        let (row, _) = runtime.presented("slash-row-0").expect("the menu is open");
        click_at(&mut runtime, row[0] + row[2] / 2.0, row[1] + row[3] / 2.0);
        assert!(runtime.state.notes[0].body.text.contains("- [ ] "));
    }

    fn press(runtime: &mut Runtime<State>, key: Key) {
        runtime.key(KeyEvent { key, mods: rune::Mods::NONE });
        settle(runtime);
    }

    fn assert_inside(runtime: &Runtime<State>, row: &str, list: &str) {
        let (row_rect, _) = runtime.presented(row).unwrap_or_else(|| panic!("no {row}"));
        let (list, _) = runtime.presented(list).expect("the list is open");
        assert!(
            row_rect[1] >= list[1] - 0.5
                && row_rect[1] + row_rect[3] <= list[1] + list[3] + 0.5,
            "{row} at {row_rect:?} is outside {list:?}"
        );
    }

    fn slash_menu() -> Runtime<State> {
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new("/").with_return_inserts_newline(true);
        });
        select(&mut runtime, 1, 1);
        runtime
    }

    #[test]
    fn palette_results_show_what_they_matched() {
        let mut state = palette_search_scene("light", false);
        state.notes[2].title = TextEdit::new("Light reading");
        let notes = palette_groups(&state).notes;
        assert_eq!(notes[0].title, "Light reading");
        assert_eq!(notes[0].title_match, Some(0..5));
        assert!(notes[0].passage.is_none());
        let passage = notes[1].passage.as_ref().unwrap();
        assert_eq!(&passage.text[passage.range.clone()], "light");
        assert!(!passage.text.starts_with('#'));

        state.palette_query = TextEdit::new("");
        for item in palette_groups(&state).notes {
            assert!(item.title_match.is_none() && item.passage.is_none());
        }
    }

    #[test]
    fn arrow_keys_keep_the_selected_slash_command_in_view() {
        let mut runtime = slash_menu();
        // The pointer rests on the menu, where rows scroll past beneath it.
        let (list, _) = runtime.presented("slash-list").unwrap();
        runtime.pointer_move(list[0] + 60.0, list[1] + 40.0);
        settle(&mut runtime);
        let start = runtime.state.slash.selection;
        let last = slash::COMMANDS.len() - 1;
        for index in start + 1..=last {
            press(&mut runtime, Key::Down);
            assert_eq!(runtime.state.slash.selection, index);
            assert_inside(&runtime, &format!("slash-row-{index}"), "slash-list");
        }
        press(&mut runtime, Key::Down);
        assert_eq!(runtime.state.slash.selection, 0);
        assert_inside(&runtime, "slash-row-0", "slash-list");
        press(&mut runtime, Key::Up);
        assert_eq!(runtime.state.slash.selection, last);
        assert_inside(&runtime, &format!("slash-row-{last}"), "slash-list");
    }

    #[test]
    fn the_slash_menu_scrolls_under_the_pointer() {
        let mut runtime = slash_menu();
        let (list, _) = runtime.presented("slash-list").unwrap();
        let (x, y) = (list[0] + 60.0, list[1] + 100.0);
        runtime.pointer_move(x, y);
        runtime.frame(1.0 / 60.0);
        for dy in [-400.0, 400.0] {
            runtime.wheel(x, y, dy);
            settle(&mut runtime);
        }
        let first = runtime.presented("slash-row-0").unwrap().0[1];
        for dy in [-400.0, 400.0] {
            runtime.wheel(x, y, dy);
            settle(&mut runtime);
            let now = runtime.presented("slash-row-0").unwrap().0[1];
            if (now - first).abs() > 100.0 {
                return;
            }
        }
        panic!("the menu did not scroll");
    }

    #[test]
    fn palette_actions_only_show_shortcuts_on_the_right() {
        let runtime = editor();
        for item in palette_groups(&runtime.state).actions {
            if let Some(trailing) = item.trailing {
                // The slip's shortcut is the one action that is not a Command chord.
                assert!(
                    trailing.contains('⌘') || trailing == crate::slip::SHORTCUT_LABEL,
                    "{} shows {trailing}",
                    item.title
                );
            }
        }
    }

    #[test]
    fn arrow_keys_keep_the_selected_palette_row_in_view() {
        let mut runtime = editor();
        runtime.update(|s, _tx| open_palette(s));
        settle(&mut runtime);
        let (list, _) = runtime.presented("palette-list").unwrap();
        runtime.pointer_move(list[0] + 60.0, list[1] + 50.0);
        settle(&mut runtime);
        let start = runtime.state.palette_selection;
        let total = palette_groups(&runtime.state).len();
        for index in start + 1..total {
            press(&mut runtime, Key::Down);
            assert_eq!(runtime.state.palette_selection, index);
            assert_inside(&runtime, &format!("pal-row-{index}"), "palette-list");
        }
    }

    #[test]
    fn long_text_scrolls_in_the_stash_and_the_comparison() {
        let long = "A line worth keeping.\n".repeat(120);
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.stash.is_open = true;
            s.stash.text = TextEdit::new(long.clone()).with_return_inserts_newline(true);
        });
        assert_scrolls(&mut runtime, "stash-panel", "stash-editor");

        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[1].body = TextEdit::new(long.clone()).with_return_inserts_newline(true);
            assert!(s.open_comparison_for(1));
        });
        settle(&mut runtime);
        let scroll = runtime.presented("comparison-page").unwrap().0;
        assert!(scroll[3] > 1000.0, "the page is only {scroll:?}");
        assert_scrolls(&mut runtime, "comparison-pane", "comparison-page");
    }

    fn assert_scrolls(runtime: &mut Runtime<State>, area: &str, content: &str) {
        settle(runtime);
        let (area, _) = runtime.presented(area).unwrap();
        let (x, y) = (area[0] + area[2] / 2.0, area[1] + area[3] / 2.0);
        runtime.pointer_move(x, y);
        let start = runtime.presented(content).unwrap().0[1];
        for dy in [-300.0, 300.0] {
            runtime.wheel(x, y, dy);
            settle(runtime);
            if (runtime.presented(content).unwrap().0[1] - start).abs() > 100.0 {
                return;
            }
        }
        panic!("{content} did not scroll");
    }

    #[test]
    fn the_page_glides_aside_for_the_first_comment_and_back() {
        let mut runtime = editor();
        let body = format!("body-{}", runtime.state.notes[0].id);
        let x = |runtime: &Runtime<State>| runtime.presented(&body).unwrap().0[0];
        let glide = |runtime: &mut Runtime<State>| {
            let mut path = vec![x(runtime)];
            for _ in 0..24 {
                runtime.frame(1.0 / 60.0);
                path.push(x(runtime));
            }
            path
        };
        let start = x(&runtime);
        runtime.update(|s, tx| {
            tx.animated();
            s.add_private_comment_range(20..40);
        });
        let path = glide(&mut runtime);
        let end = x(&runtime);
        assert!(start - end > 100.0);
        assert!(path.windows(2).all(|step| step[1] <= step[0] + 0.01), "{path:?}");
        assert!(path.windows(2).all(|step| step[0] - step[1] < 30.0), "it jumped: {path:?}");
        runtime.update(|s, tx| {
            tx.animated();
            s.close_margin();
        });
        let path = glide(&mut runtime);
        assert!((x(&runtime) - start).abs() < 1.0);
        assert!(path.windows(2).all(|step| step[1] - step[0] < 30.0), "it jumped: {path:?}");
    }

    #[test]
    fn a_focus_session_sets_the_sidebar_and_comments_aside_until_it_ends() {
        let mut runtime = editor();
        let id = runtime.state.add_private_comment_range(20..60).unwrap();
        *runtime.state.private_comment_editor_mut(id).unwrap() = TextEdit::new("Nice line");
        runtime.update(|s, _tx| s.close_margin());
        settle(&mut runtime);
        let card = format!("margin-private-{id}");
        assert!(runtime.state.sidebar_open);
        assert!(runtime.presented(&card).is_some());

        runtime.update(|s, tx| s.start_writing_session(tx));
        settle(&mut runtime);
        assert!(!runtime.state.sidebar_open);
        assert!(runtime.presented(&card).is_none());
        assert!(runtime.state.notes[0].body.focused, "you can write straight away");

        // Opening the commented passage brings the margin back for the rest of the session.
        let body = format!("body-{}", runtime.state.notes[0].id);
        let rect = runtime.text_range_rects(&body, 20..60)[0];
        click_at(&mut runtime, rect[0] + 60.0, rect[1] + rect[3] / 2.0);
        assert!(runtime.presented(&card).is_some());
        runtime.update(|s, _tx| s.close_margin());
        settle(&mut runtime);
        assert!(runtime.presented(&card).is_some());

        runtime.update(|s, tx| s.end_writing_session(tx));
        settle(&mut runtime);
        assert!(runtime.state.sidebar_open);
        assert!(!runtime.state.session.margin_revealed);
        assert!(runtime.presented(&card).is_some());
    }

    #[test]
    fn the_session_status_sits_clear_of_the_writing_and_its_menu_ends_the_session() {
        let mut runtime = editor();
        runtime.update(|s, tx| {
            s.session.goal = sessions::SessionGoal::Minutes(25);
            s.start_writing_session(tx);
        });
        settle(&mut runtime);
        let body = format!("body-{}", runtime.state.notes[0].id);
        let (text, _) = runtime.presented(&body).unwrap();
        let (status, _) = runtime.presented("session-status").unwrap();
        assert!(status[0] >= text[0] + text[2], "it covers the writing: {status:?} {text:?}");
        assert!(status[2] > 80.0, "the time left is written out");

        click_at(&mut runtime, status[0] + 12.0, status[1] + 15.0);
        assert!(runtime.state.session.menu_open);
        runtime.update(|s, tx| {
            handle_global_key(s, &KeyEvent { key: Key::Escape, mods: rune::Mods::NONE }, tx);
        });
        settle(&mut runtime);
        assert!(!runtime.state.session.menu_open);
        assert!(runtime.state.session.is_active());

        click_at(&mut runtime, status[0] + 12.0, status[1] + 15.0);
        let (menu, _) = runtime.presented("session-menu-card").unwrap();
        click_at(&mut runtime, menu[0] + 40.0, menu[1] + menu[3] - 18.0);
        assert!(!runtime.state.session.is_active());
        assert!(runtime.state.sidebar_open);
        assert!(runtime.presented("session-status").is_none());
    }

    #[test]
    fn a_reached_goal_brings_the_sidebar_back() {
        let mut runtime = editor();
        runtime.update(|s, tx| {
            s.session.goal = sessions::SessionGoal::Words(10);
            s.start_writing_session(tx);
        });
        assert!(!runtime.state.sidebar_open);
        runtime.state.notes[0].body.text.push_str(&" word".repeat(10));
        let now = crate::workspace::now_seconds();
        runtime.state.tick_writing_session(now);
        assert!(!runtime.state.session.is_active());
        assert!(runtime.state.sidebar_open);
        assert_eq!(runtime.state.session.modal, SessionModal::Summary);
    }

    #[test]
    fn clicking_commented_text_or_its_card_opens_it() {
        let mut runtime = editor();
        let id = runtime.state.add_private_comment_range(20..60).unwrap();
        *runtime.state.private_comment_editor_mut(id).unwrap() = TextEdit::new("Nice line");
        runtime.update(|s, _tx| s.close_margin());
        settle(&mut runtime);
        assert!(runtime.state.assist.open_margin.is_none());

        let body = format!("body-{}", runtime.state.notes[0].id);
        let rect = runtime.text_range_rects(&body, 20..60)[0];
        click_at(&mut runtime, rect[0] + 60.0, rect[1] + rect[3] / 2.0);
        assert!(runtime.state.assist.open_margin.is_some());
        assert!(runtime.state.assist.composer_text(id).focused, "ready for a reply");

        // Elsewhere in the text it closes again.
        let rect = runtime.text_range_rects(&body, 700..720)[0];
        click_at(&mut runtime, rect[0] + 20.0, rect[1] + rect[3] / 2.0);
        assert!(runtime.state.assist.open_margin.is_none());

        let (card, _) = runtime.presented(&format!("margin-private-{id}")).unwrap();
        click_at(&mut runtime, card[0] + 60.0, card[1] + card[3] / 2.0);
        assert!(runtime.state.assist.open_margin.is_some());
        assert!(runtime.state.assist.composer_text(id).focused, "ready for a reply");
    }

    #[test]
    fn checkboxes_line_up_with_their_text_and_tick_on_click() {
        let mut runtime = editor();
        let text = "Plan\n\n- [ ] Cool\n  - [x] Nested one";
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
        });
        settle(&mut runtime);
        let body = format!("body-{}", runtime.state.notes[0].id);
        for (line, word) in [(2, "Cool"), (3, "Nested")] {
            let (hit, _) = runtime.presented(&format!("task-{body}-{line}")).unwrap();
            let at = text.find(word).unwrap();
            let word = runtime.text_range_rects(&body, at..at + word.len())[0];
            let gap = word[0] - (hit[0] + 21.0);
            assert!((4.0..=11.0).contains(&gap), "gap to the text is {gap}");
            let middle = hit[1] + hit[3] / 2.0 - (word[1] + word[3] / 2.0);
            // Newsreader's capitals are centred 1.9 points above the middle of the line.
            assert!((middle + 1.9).abs() <= 0.6, "off the capitals by {}", middle + 1.9);
        }
        let (hit, _) = runtime.presented(&format!("task-{body}-2")).unwrap();
        click_at(&mut runtime, hit[0] + 13.0, hit[1] + 13.0);
        assert!(runtime.state.notes[0].body.text.contains("- [x] Cool"));
        click_at(&mut runtime, hit[0] + 13.0, hit[1] + 13.0);
        assert_eq!(runtime.state.notes[0].body.text, text);
    }

    #[test]
    fn the_text_keeps_its_left_margin_beside_comments_in_any_window() {
        for width in [940.0, 1100.0, 1240.0, 1300.0, 1700.0] {
            let mut runtime = editor();
            runtime.set_viewport((width, 820.0), 1.0);
            let mut added = None;
            runtime.update(|s, _tx| added = s.add_private_comment_range(20..40));
            let id = added.unwrap();
            settle(&mut runtime);
            let body = format!("body-{}", runtime.state.notes[0].id);
            let (body, _) = runtime.presented(&body).unwrap();
            let (card, _) = runtime.presented(&format!("margin-private-{id}")).unwrap();
            assert!(body[0] >= 252.0 + 55.0, "text starts at {} in {width}", body[0]);
            assert!(card[0] + card[2] <= width - 31.0, "card is cut off in {width}");
            assert!(body[0] + body[2] <= card[0] - 35.0, "text meets the card in {width}");
        }
    }

    #[test]
    fn a_single_draft_starts_with_its_title_near_the_top() {
        let mut runtime = editor();
        settle(&mut runtime);
        let title = format!("title-{}", runtime.state.notes[0].id);
        let (title, _) = runtime.presented(&title).unwrap();
        assert!((48.0..=60.0).contains(&title[1]), "title starts at {}", title[1]);
        assert!(runtime.presented("draft-controls").is_none());
    }

    #[test]
    fn notices_leave_by_themselves() {
        let mut runtime = editor();
        runtime.update(|s, tx| {
            s.set_notice("Exported Letter.pdf");
            poll_state(s, 10.0, tx);
            assert!(s.notice.is_some());
            poll_state(s, 13.0, tx);
            assert!(s.notice.is_some());
            poll_state(s, 13.6, tx);
            assert!(s.notice.is_none());
        });
    }

    #[test]
    fn the_settings_dialog_fits_and_edits_the_draft_only() {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.theme_override = Some(false);
        state.open_settings();
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        let (rect, opacity) = runtime.presented("settings-panel").unwrap();
        assert_eq!(opacity, 1.0);
        assert!(rect[3] < 760.0, "settings is {} points tall", rect[3]);
        let tabs_at = runtime.presented("settings-tabs").unwrap().0;
        click_button(&mut runtime, "settings-panel", "Ask Matilde");
        settle(&mut runtime);
        let (rect, _) = runtime.presented("settings-panel").unwrap();
        assert!(rect[1] + rect[3] < 700.0, "Ask Matilde ends at {}", rect[1] + rect[3]);
        assert_eq!(runtime.presented("settings-tabs").unwrap().0, tabs_at, "the tabs stay put");
        click_button(&mut runtime, "settings-panel", "Writing");
        settle(&mut runtime);
        click_button(&mut runtime, "settings-panel", "Increase text size");
        assert_eq!(runtime.state.settings.text_size, 20.0);
        assert_eq!(runtime.state.prefs.text_size, 19.0, "the draft waits for Save");
        let switch = runtime
            .find_by_role_in("settings-panel", "switch", "Check spelling while typing")
            .expect("spelling switch")
            .rect;
        click_at(&mut runtime, switch[0] + switch[2] / 2.0, switch[1] + switch[3] / 2.0);
        assert!(!runtime.state.settings.spellcheck);
        click_button(&mut runtime, "settings-panel", "General");
        settle(&mut runtime);
        click_button(&mut runtime, "settings-panel", "Dark");
        assert_eq!(runtime.state.settings.appearance, crate::prefs::Appearance::Dark);
        click_button(&mut runtime, "settings-panel", "Cancel");
        assert!(!runtime.state.assist.settings.open);
    }

    #[test]
    fn every_dialog_closes_from_its_top_right_corner() {
        let opens: [(&str, fn(&mut State)); 4] = [
            ("settings-panel", |s| s.open_settings()),
            ("library-dialog-panel", |s| s.open_new_folder_dialog("")),
            ("feedback-panel", |s| s.feedback.open = true),
            ("sync-panel", |s| s.sync.stage = crate::sync::ui::SyncStage::Email),
        ];
        for (panel, open) in opens {
            let mut state = State::default();
            state.screen = Screen::Editor;
            state.theme_override = Some(false);
            open(&mut state);
            let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
            settle(&mut runtime);
            let card = runtime.presented(panel).expect(panel).0;
            let close = runtime.find_by_role_in(panel, "button", "Close").expect(panel).rect;
            let right = card[0] + card[2] - close[0] - close[2];
            assert!((right - ui::SPACE_XL).abs() < 1.5, "{panel}: {right} from the right");
            let top = close[1] - card[1];
            assert!((top - ui::SPACE_XL).abs() < 1.5, "{panel}: {top} from the top");
            click_button(&mut runtime, panel, "Close");
            assert!(!modal_open(&runtime.state), "{panel} closes");
        }
    }

    #[test]
    fn the_rename_dialog_renames_the_note_file() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("Old name.md"), "words").unwrap();
        let workspace = crate::workspace::Workspace::open(root.path(), store.path()).unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.screen = Screen::Editor;
        state.open_note(0);
        state.theme_override = Some(false);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(|s, _tx| s.open_rename_note_dialog(0));
        runtime.update(|s, _tx| *s.library_dialog_name_mut() = TextEdit::new("New name"));
        settle(&mut runtime);
        click_button(&mut runtime, "library-dialog-panel", "Rename");
        assert!(root.path().join("New name.md").exists());
        assert!(!root.path().join("Old name.md").exists());
        assert_eq!(runtime.state.notes[runtime.state.active].title.text, "New name");
        assert!(runtime.state.library.dialog.is_none());
    }

    #[test]
    fn first_launch_shows_a_calm_welcome_and_start_writing_opens_the_first_page() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = crate::welcome::welcome_state();
        state.prefs_path = Some(temp.path().join("rune-preferences.json"));
        state.default_root = Some(temp.path().join("Matilde"));
        state.theme_override = Some(false);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.poll = Some(poll_state);
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);
        settle(&mut runtime);
        assert!(runtime.presented("welcome-stage").is_some());
        runtime
            .find_by_role_in("welcome-body", "button", "Start writing")
            .expect("start writing");
        click_button(&mut runtime, "welcome-body", "Start writing");
        assert_eq!(runtime.state.screen, Screen::Editor);
        assert_eq!(runtime.state.notes[0].title.text, crate::first_page::TITLE);
        assert_eq!(runtime.state.notes[1].title.text, crate::workspace::WELCOME_TITLE);
        assert!(
            temp.path()
                .join("Matilde")
                .join(format!("{}.md", crate::workspace::WELCOME_TITLE))
                .exists()
        );
    }

    #[test]
    fn folders_are_created_from_the_sidebar_and_rows_never_jump() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("Essays")).unwrap();
        let state = workspace_state(root.path(), store.path(), "Note.md", "words");
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        settle(&mut runtime);

        click_button(&mut runtime, "folder-row-top", "New Folder");
        settle(&mut runtime);
        press_key(&mut runtime, Key::Text("Letters".into()));
        press_key(&mut runtime, Key::Enter);
        assert!(root.path().join("Letters").is_dir());
        assert!(runtime.presented("folder-row-Letters").is_some(), "an empty folder has a row");

        // Subfolders come from the folder's own menu, and sit under it.
        runtime.update(|s, _tx| s.toggle_folder("Essays"));
        runtime.update(|s, _tx| s.open_new_folder_dialog("Essays"));
        settle(&mut runtime);
        press_key(&mut runtime, Key::Text("Berlin".into()));
        press_key(&mut runtime, Key::Enter);
        assert!(root.path().join("Essays/Berlin").is_dir());
        assert!(runtime.presented("folder-row-Essays/Berlin").is_some(), "its folder opens to show it");

        // Hovering shows the controls without moving anything.
        let before = runtime.presented("folder-row-Essays/Berlin").unwrap().0;
        let top = runtime.presented("folder-row-Essays").unwrap().0;
        let documents = runtime.presented("folder-row-top").unwrap().0;
        assert_eq!(top[3], documents[3], "one height for every section");
        runtime.update(|s, _tx| s.hover_folder = Some("Essays".into()));
        settle(&mut runtime);
        assert!(runtime.presented("folder-add-Essays").is_some());
        assert_eq!(runtime.presented("folder-row-Essays").unwrap().0, top);
        assert_eq!(runtime.presented("folder-row-Essays/Berlin").unwrap().0, before);
    }

    #[test]
    fn subfolders_follow_their_folder_and_fold_away_with_it() {
        let mut state = nested_folders_scene();
        assert_eq!(
            state.sidebar_folders(),
            ["", "Essays", "Essays/Berlin", "Essays/Berlin/Winter", "Essays 2", "Journal"]
        );
        state.toggle_folder("Essays");
        assert_eq!(state.sidebar_folders(), ["", "Essays", "Essays 2", "Journal"]);
        state.toggle_folder("Essays/Berlin");
        state.reveal_folder("Essays/Berlin/Winter");
        assert_eq!(state.sidebar_folders().len(), 6);
        assert!(state.is_folder_collapsed("Journal"));
    }

    #[test]
    fn folder_menu_and_rename_dialog_open_quietly() {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.theme_override = Some(false);
        state.library.folder_menu = Some(library::FolderMenu {
            folder: "Essays".into(),
            x: 120.0,
            y: 220.0,
        });
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        let (rect, _) = runtime.presented("folder-context-menu").expect("folder menu");
        assert!(rect[3] < 240.0, "folder menu is {} points tall", rect[3]);

        let mut state = State::default();
        state.screen = Screen::Editor;
        state.theme_override = Some(false);
        state.sidebar_context_menu = Some(SidebarContextMenu { note_index: 0, x: 80.0, y: 200.0 });
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime
            .find_by_role_in("sidebar-context-menu", "button", "Rename\u{2026}")
            .expect("rename row");
        runtime
            .find_by_role_in("sidebar-context-menu", "button", "Duplicate")
            .expect("duplicate row");

        runtime.update(|s, _tx| s.open_rename_note_dialog(0));
        runtime.frame(1.0 / 60.0);
        assert!(runtime.presented("library-dialog-panel").is_some());
        click_button(&mut runtime, "library-dialog-panel", "Cancel");
        assert!(runtime.state.library.dialog.is_none());
    }

    #[test]
    fn command_comma_opens_settings() {
        let mut runtime = editor();
        runtime.update(|s, tx| tx.focus(format!("body-{}", s.notes[0].id), false));
        settle(&mut runtime);
        runtime.key(KeyEvent {
            key: Key::Command(','),
            mods: rune::Mods { cmd: true, ..rune::Mods::NONE },
        });
        settle(&mut runtime);
        assert!(runtime.state.assist.settings.open);
        assert!(runtime.presented("settings-panel").is_some());
    }

    #[test]
    fn the_sidebar_starts_a_new_note() {
        let mut runtime = editor();
        let before = runtime.state.notes.len();
        click_button(&mut runtime, "sidebar", "New note");
        assert_eq!(runtime.state.notes.len(), before + 1);
    }

    #[test]
    fn only_the_notes_scroll_in_the_sidebar() {
        let mut runtime = editor();
        runtime.state = long_sidebar_scene(false);
        settle(&mut runtime);
        let fixed = ["sb-home", "sb-new-note", "folder-row-top", "sidebar-footer"];
        let before = fixed.map(|key| runtime.presented(key).expect(key).0);
        let last = format!("sb-note-{}", runtime.state.notes.last().unwrap().id);
        // The pointer rests on the buttons: the notes scroll from there too.
        let foot = before[3];
        for _ in 0..30 {
            runtime.wheel(foot[0] + 110.0, foot[1] + 20.0, -300.0);
            runtime.frame(1.0 / 60.0);
        }
        settle(&mut runtime);
        assert_eq!(before, fixed.map(|key| runtime.presented(key).expect(key).0));
        let (row, _) = runtime.presented(&last).expect("the last note is in reach");
        assert!(row[1] + row[3] <= foot[1], "{row:?} is under the buttons at {foot:?}");

        // A click between the buttons never opens the note behind them.
        runtime.wheel(foot[0] + 110.0, foot[1] - 100.0, 120.0);
        settle(&mut runtime);
        let active = runtime.state.active;
        click_at(&mut runtime, foot[0] + 110.0, foot[1] + 14.0);
        assert_eq!(runtime.state.active, active);
        click_button(&mut runtime, "sidebar-footer", "Settings");
        assert!(runtime.state.assist.settings.open);
    }

    #[test]
    fn a_new_note_shows_at_the_top_of_a_scrolled_sidebar() {
        let mut runtime = editor();
        runtime.state = long_sidebar_scene(false);
        settle(&mut runtime);
        for _ in 0..10 {
            runtime.wheel(100.0, 500.0, -300.0);
            runtime.frame(1.0 / 60.0);
        }
        settle(&mut runtime);
        click_button(&mut runtime, "sidebar", "New note");
        settle(&mut runtime);
        let head = runtime.presented("sidebar-head").unwrap().0;
        let row = runtime.presented(&format!("sb-note-{}", runtime.state.notes[0].id)).unwrap().0;
        assert!((row[1] - head[1] - head[3]).abs() < 6.0, "{row:?} should start under {head:?}");
    }

    #[test]
    fn the_palette_offers_whats_new_and_updates_only_in_the_app_bundle() {
        let runtime = editor();
        let titles: Vec<String> = palette_groups(&runtime.state)
            .actions
            .into_iter()
            .map(|item| item.title)
            .collect();
        assert!(titles.iter().any(|title| title == "What's New in Matilde"));
        // cargo test never runs from the app bundle, so the updater action stays hidden here.
        assert!(!titles.iter().any(|title| title == "Check for Updates…"));
        assert!(!updates::available());
    }

    #[test]
    fn whats_new_dialog_lists_the_releases_and_switches_between_them() {
        let mut runtime = editor();
        runtime.update(|s, tx| {
            tx.animated();
            s.whats_new.open();
        });
        settle(&mut runtime);
        let (panel, _) = runtime.presented("whats-new-panel").expect("the dialog is open");
        assert!(panel[2] >= 700.0, "dialog is {} points wide", panel[2]);

        let entries = whats_new::bundled();
        assert!(entries.len() > 1);
        let label = |entry: &whats_new::Entry| {
            format!(
                "{}, {}, {}",
                entry.title,
                entry.version_title(),
                whats_new::date_text(entry.date)
            )
        };
        runtime
            .find_by_role_in("whats-new-list", "button", &label(&entries[0]))
            .expect("the newest release is listed");
        let second = runtime
            .find_by_role_in("whats-new-list", "button", &label(&entries[1]))
            .expect("the next release is listed")
            .rect;
        assert_eq!(runtime.state.whats_new.selected_index(), 0);
        assert!(
            !runtime
                .find_all_by_role_in("whats-new-panel", "text", &entries[1].title)
                .is_empty(),
            "the page shows the newest release"
        );

        // Arrow keys walk the releases, and a click picks one directly.
        press(&mut runtime, Key::Down);
        assert_eq!(runtime.state.whats_new.selected_index(), 1);
        press(&mut runtime, Key::Up);
        assert_eq!(runtime.state.whats_new.selected_index(), 0);
        click_at(&mut runtime, second[0] + second[2] / 2.0, second[1] + second[3] / 2.0);
        assert_eq!(runtime.state.whats_new.selected_index(), 1);

        // Escape closes the dialog again.
        press(&mut runtime, Key::Escape);
        assert!(!runtime.state.whats_new.open);
    }

    #[test]
    fn sidebar_rows_show_how_the_note_begins() {
        assert_eq!(sidebar_excerpt(""), "No text yet");
        assert_eq!(sidebar_excerpt("\n---\n  \n"), "No text yet");
        assert_eq!(sidebar_excerpt("![a](b.png)\n\n## The *cold*\nIs   good"), "The cold Is good");
        assert_eq!(sidebar_excerpt("- [ ] See [é](u)\n- Soup"), "See é Soup");
        assert!(sidebar_excerpt(&"Über alles. ".repeat(5000)).chars().count() < 200);
    }

    #[test]
    fn card_previews_leave_out_images_and_link_addresses() {
        assert_eq!(
            plain_preview("A *walk*.\n\n![Icon](.assets/pic.png)\n\nSee [Matilde](https://matilde.page).", 150),
            "A walk.\n\nSee Matilde."
        );
        assert_eq!(plain_preview("- [x] Über [this", 150), "Über [this");
        assert_eq!(plain_preview("![a](b.png)\nFirst words", 150), "First words");
        assert_eq!(plain_preview("- [ ] See [é](u)", 150), "See é");
    }

    // ---- Find, links, images and spelling ------------------------------------------------

    fn cmd_key(runtime: &mut Runtime<State>, key: Key, mods: rune::Mods) {
        runtime.key(KeyEvent { key, mods });
        settle(runtime);
    }

    #[test]
    fn find_opens_at_the_top_right_and_steps_through_matches() {
        let filler = "A quiet paragraph about canals and trains.\n\n".repeat(90);
        let doc = format!("{filler}one needle here, then needle again\n");
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new(doc.clone()).with_return_inserts_newline(true);
        });
        select(&mut runtime, 20, 28);

        cmd_key(&mut runtime, Key::Command('f'), rune::Mods::CMD);
        assert!(runtime.state.find.open, "find bar did not open");
        assert!(runtime.state.find.query.focused, "find query has focus");
        let bar = runtime.presented("find-bar").expect("find bar is drawn");
        assert!(bar.0[0] > 500.0, "bar should sit on the right: {:?}", bar.0);
        assert!(bar.0[1] < 120.0, "bar should sit at the top: {:?}", bar.0);
        let bar_right = bar.0[0] + bar.0[2];
        assert!(bar_right > 1100.0, "bar right edge at {bar_right}");
        // ⌘F prefilled the query from the selection.
        assert_eq!(runtime.state.find.query.text, doc[20..28].to_string());

        // Typing replaces the prefilled selection and runs the search.
        runtime.key(KeyEvent { key: Key::Text("needle".into()), mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert_eq!(runtime.state.find.query.text, "needle");
        assert_eq!(runtime.state.find.matches.len(), 2);
        assert_eq!(runtime.state.find.current, 0);
        let body = format!("body-{}", runtime.state.notes[0].id);
        let first = runtime.state.find.matches[0].clone();
        let last = runtime.state.find.matches[1].clone();
        assert!(runtime.find("find-current").is_some(), "current highlight is keyed");
        let rect = runtime.text_range_rects(&body, first.clone());
        assert!(!rect.is_empty() && rect[0][1] < 820.0 && rect[0][1] > 0.0, "current match scrolled into view: {rect:?}");

        // Return moves to the next match, wrapping; Shift-Return comes back.
        cmd_key(&mut runtime, Key::Enter, rune::Mods::NONE);
        assert_eq!(runtime.state.find.current, 1);
        let rect = runtime.text_range_rects(&body, last.clone());
        assert!(!rect.is_empty() && rect[0][1] < 820.0 && rect[0][1] > 0.0, "second match scrolled into view: {rect:?}");
        cmd_key(&mut runtime, Key::Enter, rune::Mods::SHIFT);
        assert_eq!(runtime.state.find.current, 0);
        // ⌘G and ⇧⌘G step too.
        cmd_key(&mut runtime, Key::Command('g'), rune::Mods::CMD);
        assert_eq!(runtime.state.find.current, 1);
        cmd_key(&mut runtime, Key::Command('g'), rune::Mods { cmd: true, shift: true, ..rune::Mods::default() });
        assert_eq!(runtime.state.find.current, 0);

        // The bar's own buttons step and leave typing focus in the query.
        click_button(&mut runtime, "find-bar", "Next match");
        assert_eq!(runtime.state.find.current, 1);
        assert!(runtime.state.find.query.focused, "the query keeps focus after clicking a button");
        click_button(&mut runtime, "find-bar", "Previous match");
        assert_eq!(runtime.state.find.current, 0);

        // Escape closes the bar and leaves the selection on the current match.
        cmd_key(&mut runtime, Key::Escape, rune::Mods::NONE);
        assert!(!runtime.state.find.open);
        assert!(runtime.presented("find-bar").is_none());
        assert_eq!(runtime.state.notes[0].body.range(), (first.start, first.end));
        assert!(runtime.state.notes[0].body.focused);
    }

    #[test]
    fn find_searches_once_per_query_not_every_frame() {
        let mut runtime = editor();
        select(&mut runtime, 20, 28);
        cmd_key(&mut runtime, Key::Command('f'), rune::Mods::CMD);
        runtime.update(|s, tx| {
            s.find.query = TextEdit::new("canals");
            find::refresh(s, tx);
        });
        let searches = runtime.state.find.searches;
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(runtime.state.find.searches, searches, "frames must reuse the last search");
        assert!(runtime.state.find.matches.len() > 1);
    }

    #[test]
    fn spellcheck_field_menu_toggles_the_setting() {
        let mut runtime = editor();
        let text = "hello helo world";
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
            s.notes[0].private_comments.clear();
            s.notes[0].reviews.clear();
        });
        select(&mut runtime, 6, 6);
        let body = format!("body-{}", runtime.state.notes[0].id);
        let rect = runtime.text_range_rects(&body, 6..10)[0];
        let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        runtime.pointer_move(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.secondary_down(x, y);
        runtime.secondary_up(x, y);
        runtime.frame(1.0 / 60.0);
        let menu = runtime.popup_menu().expect("right-clicking the body opens its field menu").clone();
        let toggle = menu.find("spellcheck").expect("the menu has a Spellcheck toggle");
        assert!(toggle.is_checked(), "spellcheck starts on");
        runtime.resolve_popup(Some("spellcheck")).expect("toggle spellcheck");
        runtime.frame(1.0 / 60.0);
        assert!(!runtime.state.spellcheck);
        runtime.pointer_move(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.secondary_down(x, y);
        runtime.secondary_up(x, y);
        runtime.frame(1.0 / 60.0);
        let menu = runtime.popup_menu().expect("menu reopens").clone();
        assert!(!menu.find("spellcheck").expect("toggle still there").is_checked());
        runtime.resolve_popup(Some("spellcheck")).expect("toggle back");
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.spellcheck);
    }

    #[test]
    fn cmd_click_opens_web_and_mail_links_only() {
        let text = "Visit [Matilde](https://matilde.page) or mailto:hi@example.com and [bad](file:///etc/hosts).";
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
            s.notes[0].private_comments.clear();
            s.notes[0].reviews.clear();
        });
        select(&mut runtime, 0, 0);
        let body = format!("body-{}", runtime.state.notes[0].id);
        let centre = |runtime: &Runtime<State>, part: &str| {
            let at = text.find(part).unwrap();
            let rect = runtime.text_range_rects(&body, at..at + part.len())[0];
            (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0)
        };
        let cmd_click = |runtime: &mut Runtime<State>, x: f32, y: f32| {
            runtime.pointer_move(x, y);
            runtime.frame(1.0 / 60.0);
            runtime.physical_input(rune::PhysicalInput::Modifiers(rune::Mods { cmd: true, ..rune::Mods::default() }));
            runtime.frame(1.0 / 60.0);
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            settle(runtime);
            runtime.physical_input(rune::PhysicalInput::Modifiers(rune::Mods::default()));
            runtime.frame(1.0 / 60.0);
        };

        // A plain click only moves the caret.
        let (x, y) = centre(&runtime, "Matilde");
        click_at(&mut runtime, x, y);
        assert!(runtime.take_url_requests().is_empty(), "a plain click must not open a link");

        // ⌘-click opens the web link.
        let (x, y) = centre(&runtime, "Matilde");
        let before = runtime.state.notes[0].body.range();
        cmd_click(&mut runtime, x, y);
        assert_eq!(runtime.take_url_requests(), vec!["https://matilde.page".to_string()]);
        assert_eq!(runtime.state.notes[0].body.range(), before, "⌘-click leaves the caret where it was");

        // ⌘-click on a bare mailto URL opens the mail app.
        let (x, y) = centre(&runtime, "mailto:hi@example.com");
        cmd_click(&mut runtime, x, y);
        assert_eq!(runtime.take_url_requests(), vec!["mailto:hi@example.com".to_string()]);

        // Other schemes are refused.
        let (x, y) = centre(&runtime, "bad");
        cmd_click(&mut runtime, x, y);
        assert!(runtime.take_url_requests().is_empty(), "file: links must not open");
    }

    #[test]
    fn cmd_k_edits_a_link_over_selected_words() {
        let text = "Make these selected words a link.";
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
            s.notes[0].private_comments.clear();
            s.notes[0].reviews.clear();
        });
        let start = text.find("selected words").unwrap();
        select(&mut runtime, start, start + "selected words".len());
        cmd_key(&mut runtime, Key::Command('k'), rune::Mods::CMD);
        assert!(runtime.state.links.editor.is_some(), "⌘K over words opens the link dialog");
        assert!(runtime.presented("link-dialog-panel").is_some());
        assert!(runtime.state.links.editor.as_ref().unwrap().url.focused);

        // An invalid destination shows the hint and keeps the dialog open.
        runtime.key(KeyEvent { key: Key::Text("not a url".into()), mods: rune::Mods::NONE });
        settle(&mut runtime);
        cmd_key(&mut runtime, Key::Enter, rune::Mods::NONE);
        let editor = runtime.state.links.editor.as_ref().expect("dialog stays open");
        assert_eq!(editor.error.as_deref(), Some(crate::links::LINK_ERROR));

        runtime.update(|s, _tx| {
            let editor = s.links.editor.as_mut().unwrap();
            editor.url = TextEdit::new("https://example.com").with_return_inserts_newline(false);
            editor.url.focused = true;
            editor.error = None;
        });
        settle(&mut runtime);
        cmd_key(&mut runtime, Key::Enter, rune::Mods::NONE);
        assert!(runtime.state.links.editor.is_none());
        assert_eq!(
            runtime.state.notes[0].body.text,
            "Make these [selected words](https://example.com) a link."
        );
        assert!(runtime.state.notes[0].body.focused);
        runtime.update(|s, _tx| s.notes[0].body.undo());
        assert_eq!(runtime.state.notes[0].body.text, text, "one undo step removes the link");

        // Escape cancels the dialog without touching the writing.
        select(&mut runtime, start, start + "selected words".len());
        cmd_key(&mut runtime, Key::Command('k'), rune::Mods::CMD);
        assert!(runtime.state.links.editor.is_some());
        cmd_key(&mut runtime, Key::Escape, rune::Mods::NONE);
        assert!(runtime.state.links.editor.is_none());
        assert_eq!(runtime.state.notes[0].body.text, text);

        // With nothing selected, ⌘K still opens the command palette.
        select(&mut runtime, 0, 0);
        cmd_key(&mut runtime, Key::Command('k'), rune::Mods::CMD);
        assert!(runtime.state.palette_open);
        assert!(runtime.state.links.editor.is_none());
    }

    #[test]
    fn cmd_k_edits_the_link_the_selection_sits_in() {
        let text = "See [Matilde](https://old.test) today.";
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
            s.notes[0].private_comments.clear();
            s.notes[0].reviews.clear();
        });
        let start = text.find("Matilde").unwrap();
        select(&mut runtime, start + 1, start + 4);
        cmd_key(&mut runtime, Key::Command('k'), rune::Mods::CMD);
        let editor = runtime.state.links.editor.as_ref().expect("editing an existing link");
        assert_eq!(editor.url.text, "https://old.test");
        assert_eq!(editor.url.range(), (0, "https://old.test".len()));
        runtime.update(|s, _tx| {
            let editor = s.links.editor.as_mut().unwrap();
            editor.url = TextEdit::new("https://new.test");
            editor.url.focused = true;
        });
        settle(&mut runtime);
        cmd_key(&mut runtime, Key::Enter, rune::Mods::NONE);
        assert_eq!(runtime.state.notes[0].body.text, "See [Matilde](https://new.test) today.");
    }

    #[test]
    fn pasting_a_url_over_selected_words_makes_a_link() {
        let text = "hello world";
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
            s.notes[0].private_comments.clear();
            s.notes[0].reviews.clear();
        });
        select(&mut runtime, 6, 11);
        runtime.update(|s, tx| {
            s.notes[0].body.focused = true;
            tx.focus(format!("body-{}", s.notes[0].id), false);
        });
        settle(&mut runtime);
        runtime.update(|_s, tx| tx.request_paste());
        let requests = runtime.take_paste_requests();
        assert_eq!(requests.len(), 1);
        runtime.complete_paste(requests[0].id, Some(rune::ClipboardContent::new("https://example.com")));
        settle(&mut runtime);
        assert_eq!(runtime.state.notes[0].body.text, "hello [world](https://example.com)");
    }

    // ---- Images --------------------------------------------------------------------------

    fn wait_images(runtime: &mut Runtime<State>) {
        let start = std::time::Instant::now();
        loop {
            runtime.update(|s, _tx| {
                images::refresh(s);
            });
            runtime.frame(1.0 / 60.0);
            if !images::busy(&runtime.state) || start.elapsed().as_millis() > 5000 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        settle(runtime);
    }

    fn demo_png(width: u32, height: u32) -> Vec<u8> {
        rune::encode_png_rgba8(width, height, &vec![190u8; (width * height * 4) as usize]).unwrap()
    }

    fn workspace_state(root: &std::path::Path, store: &std::path::Path, note: &str, body: &str) -> State {
        fs::write(root.join(note), body).unwrap();
        let workspace = crate::workspace::Workspace::open(root, store).unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.screen = Screen::Editor;
        state.active = 0;
        state.theme_override = Some(false);
        state
    }

    #[test]
    fn images_render_inline_and_a_click_selects_them_whole() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(".assets")).unwrap();
        fs::write(root.path().join(".assets/pic.png"), demo_png(120, 60)).unwrap();
        let body = "First line\n\n![diagram](.assets/pic.png)\n\nLast line\n";
        let state = workspace_state(root.path(), store.path(), "Note.md", body);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        wait_images(&mut runtime);
        assert_eq!(images::loaded_count(&runtime.state), 1);

        let note = &runtime.state.notes[0];
        let body_key = format!("body-{}", note.id);
        let start = note.body.text.find("![diagram]").unwrap();
        let image_range = start..start + "![diagram](.assets/pic.png)".len();
        let marks = note.body.marks().to_vec();
        assert_eq!(marks.len(), 1, "{marks:?}");
        assert!(matches!(marks[0].mark, rune::Mark::Pill(ref id) if id == "image:0"), "{:?}", marks[0].mark);
        assert_eq!(marks[0].range(), image_range);

        // The image line grew to hold the 60-point-tall picture.
        let image_line = runtime.text_range_rects(&body_key, image_range.clone());
        assert!(!image_line.is_empty() && image_line[0][3] >= 55.0, "image line {:?}", image_line);
        let last = note.body.text.find("Last line").unwrap();
        let with_image_y = runtime.text_range_rects(&body_key, last..last + 4)[0][1];
        let plain_root = tempfile::tempdir().unwrap();
        let plain_store = tempfile::tempdir().unwrap();
        let plain_state = workspace_state(
            plain_root.path(),
            plain_store.path(),
            "Note.md",
            "First line\n\nLast line\n",
        );
        let mut plain = Runtime::new(plain_state, view, (1240.0, 820.0), Env::new(true, 1.0));
        plain.frame(0.0);
        let plain_body = format!("body-{}", plain.state.notes[0].id);
        let plain_last = plain.state.notes[0].body.text.find("Last line").unwrap();
        let plain_y = plain.text_range_rects(&plain_body, plain_last..plain_last + 4)[0][1];
        assert!(with_image_y - plain_y > 40.0, "image adds {} points", with_image_y - plain_y);

        // A click selects the whole picture and never shows its Markdown.
        let rect = runtime.text_range_rects(&body_key, image_range.clone())[0];
        for _ in 0..2 {
            click_at(&mut runtime, rect[0] + 40.0, rect[1] + rect[3] / 2.0);
            settle(&mut runtime);
            let body = &runtime.state.notes[0].body;
            assert!(body.focused);
            assert_eq!(body.range(), (image_range.start, image_range.end));
            assert_eq!(body.marks().len(), 1, "still a picture");
        }
        assert!(runtime.text_range_rects(&body_key, image_range.clone())[0][3] >= 55.0);
        assert!(runtime.presented(&format!("{body_key}-image-frame-0")).is_some(), "selection shows");
        assert!(runtime.presented("selection-pill").is_none(), "no words to ask about");

        // Arrows step off it, and back onto it.
        press_key(&mut runtime, Key::Down);
        assert_eq!(runtime.state.notes[0].body.range(), (image_range.end + 1, image_range.end + 1));
        assert!(runtime.presented(&format!("{body_key}-image-frame-0")).is_none());
        press_key(&mut runtime, Key::Up);
        assert_eq!(runtime.state.notes[0].body.range(), (image_range.start, image_range.end));
        press_key(&mut runtime, Key::Up);
        assert_eq!(runtime.state.notes[0].body.range(), (image_range.start - 1, image_range.start - 1));

        // Backspace takes the whole picture, and one undo brings it back.
        press_key(&mut runtime, Key::Down);
        press_key(&mut runtime, Key::Backspace);
        assert_eq!(runtime.state.notes[0].body.text, "First line\n\n\n\nLast line\n");
        runtime.update(|s, _tx| {
            s.notes[0].body.undo();
        });
        wait_images(&mut runtime);
        assert_eq!(runtime.state.notes[0].body.text, body);
        assert_eq!(runtime.state.notes[0].body.marks().len(), 1);
    }

    fn press_key(runtime: &mut Runtime<State>, key: Key) {
        runtime.key(KeyEvent { key, mods: rune::Mods::NONE });
        settle(runtime);
    }

    #[test]
    fn writing_beside_an_image_never_runs_into_its_markdown() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(".assets")).unwrap();
        fs::write(root.path().join(".assets/pic.png"), demo_png(120, 60)).unwrap();
        let image = "![Image](.assets/pic.png)";
        let body = format!("{image}\nAfter");
        let state = workspace_state(root.path(), store.path(), "Note.md", &body);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(|s, tx| {
            tx.focus(format!("body-{}", s.notes[0].id), false);
            s.notes[0].body.focused = true;
            s.notes[0].body.set_caret(image.len() + 1);
        });
        wait_images(&mut runtime);

        // Backspace at the start of the next line selects the picture instead of joining it.
        press_key(&mut runtime, Key::Backspace);
        assert_eq!(runtime.state.notes[0].body.text, body);
        assert_eq!(runtime.state.notes[0].body.range(), (0, image.len()));
        // Return writes below it.
        press_key(&mut runtime, Key::Enter);
        assert_eq!(runtime.state.notes[0].body.text, format!("{image}\n\nAfter"));
        // On the empty line Backspace removes just the line.
        press_key(&mut runtime, Key::Backspace);
        assert_eq!(runtime.state.notes[0].body.text, body);
        assert_eq!(runtime.state.notes[0].body.range(), (0, image.len()));
        // Up at the very top opens a line above.
        press_key(&mut runtime, Key::Up);
        assert_eq!(runtime.state.notes[0].body.text, format!("\n{body}"));
        assert_eq!(runtime.state.notes[0].body.range(), (0, 0));
        assert_eq!(runtime.state.notes[0].body.marks().len(), 1);
    }

    #[test]
    fn a_reference_typed_by_hand_turns_into_a_picture_once_the_caret_leaves() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(".assets")).unwrap();
        fs::write(root.path().join(".assets/pic.png"), demo_png(120, 60)).unwrap();
        let state = workspace_state(root.path(), store.path(), "Note.md", "Top\n![a](.assets/pic.png");
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(|s, tx| {
            tx.focus(format!("body-{}", s.notes[0].id), false);
            s.notes[0].body.focused = true;
            let end = s.notes[0].body.text.len();
            s.notes[0].body.set_caret(end);
        });
        wait_images(&mut runtime);
        press_key(&mut runtime, Key::Text(")".into()));
        wait_images(&mut runtime);
        let end = runtime.state.notes[0].body.text.len();
        assert_eq!(runtime.state.notes[0].body.range(), (end, end), "the caret stays while typing");
        assert!(runtime.state.notes[0].body.marks().is_empty());
        runtime.update(|s, _tx| {
            s.notes[0].body.set_caret(0);
            images::apply_marks(s);
        });
        wait_images(&mut runtime);
        assert_eq!(runtime.state.notes[0].body.marks().len(), 1);
    }

    #[test]
    fn missing_and_outside_images_show_a_quiet_placeholder() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("ws");
        let store = parent.path().join("store");
        fs::create_dir_all(root.join(".assets")).unwrap();
        fs::create_dir_all(&store).unwrap();
        fs::write(parent.path().join("outside.png"), demo_png(4, 4)).unwrap();
        let body = "Intro\n\n![Missing diagram](.assets/nope.png)\n\n![Outside](../outside.png)\n\n![Remote](https://example.com/x.png)\n";
        let state = workspace_state(&root, &store, "Note.md", body);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        wait_images(&mut runtime);
        assert_eq!(images::loaded_count(&runtime.state), 0, "nothing outside the workspace or remote is loaded");
        let note = &runtime.state.notes[0];
        let marks = note.body.marks().to_vec();
        assert_eq!(marks.len(), 3, "{marks:?}");
        for (mark, id) in marks.iter().zip(0..) {
            assert!(matches!(&mark.mark, rune::Mark::Pill(name) if name == &format!("placeholder:{id}")), "{:?}", mark.mark);
        }
        let alt_start = note.body.text.find("Missing diagram").unwrap();
        assert_eq!(marks[0].range(), alt_start..alt_start + "Missing diagram".len());
        let line_start = note.body.text[..alt_start].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let full_end = alt_start + "Missing diagram](.assets/nope.png)".len();
        let conceal = images::conceal_ranges(&runtime.state, Pane::Main);
        assert!(conceal.contains(&(line_start..alt_start)), "{conceal:?}");
        assert!(conceal.contains(&(alt_start + "Missing diagram".len()..full_end)), "{conceal:?}");
        let body_key = format!("body-{}", note.id);
        assert!(runtime.presented(&body_key).is_some());
    }

    #[test]
    fn pasting_an_image_stores_a_png_in_assets_and_undoes_as_one_step() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let state = workspace_state(root.path(), store.path(), "Note.md", "hello");
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(|s, tx| {
            let id = s.notes[0].id;
            s.notes[0].body.focused = true;
            s.notes[0].body.set_caret(5);
            tx.focus(format!("body-{id}"), false);
        });
        settle(&mut runtime);
        let image = rune::ClipboardImage::from_rgba(8, 4, &[255u8; 8 * 4 * 4]).unwrap();
        let content = rune::ClipboardContent::new("").with_image(image);
        runtime.update(|_s, tx| tx.request_paste());
        let requests = runtime.take_paste_requests();
        assert_eq!(requests.len(), 1);
        runtime.complete_paste(requests[0].id, Some(content));
        runtime.frame(1.0 / 60.0);
        for _ in 0..600 {
            runtime.update(|s, tx| {
                images::poll(s, 0.0, tx);
            });
            runtime.frame(1.0 / 60.0);
            if !images::busy(&runtime.state) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let text = runtime.state.notes[0].body.text.clone();
        assert!(text.starts_with("hello\n\n![Image](.assets/"), "{text:?}");
        assert!(text.ends_with(".png)\n\n"), "{text:?}");
        let reference = text
            .trim_start_matches("hello\n\n![Image](")
            .trim_end_matches(")\n\n")
            .to_string();
        let path = root.path().join(&reference);
        let bytes = fs::read(&path).expect("the PNG is written beside the note");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let name = reference.trim_start_matches(".assets/").trim_end_matches(".png");
        assert_eq!(name, uuid::Uuid::parse_str(name).unwrap().to_string().to_uppercase());
        runtime.update(|s, _tx| s.notes[0].body.undo());
        assert_eq!(runtime.state.notes[0].body.text, "hello", "one undo step removes the image reference");
    }

    #[test]
    fn writing_that_goes_on_during_an_image_import_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let photo = store.path().join("photo.png");
        fs::write(&photo, demo_png(6, 4)).unwrap();
        fs::write(root.path().join("Other.md"), "other").unwrap();
        let mut state = workspace_state(root.path(), store.path(), "Note.md", "old words");
        state.active = state.notes.iter().position(|note| note.path == "Note.md").unwrap();
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(|s, _tx| {
            let active = s.active;
            s.notes[active].body.focused = true;
            s.notes[active].body.set_selection(0, 9);
            images::on_drop_files(s, Pane::Main, std::slice::from_ref(&photo));
            // Typed over the selection, then another note was opened, before the import ended.
            s.notes[active].body.insert("new words that stay");
            let other = s.notes.iter().position(|note| note.path == "Other.md").unwrap();
            s.open_note(other);
        });
        for _ in 0..600 {
            runtime.update(|s, tx| {
                images::poll(s, 0.0, tx);
            });
            if !images::busy(&runtime.state) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let text = |path: &str| {
            runtime.state.notes.iter().find(|note| note.path == path).unwrap().body.text.clone()
        };
        assert!(text("Note.md").starts_with("new words that stay\n\n![Image](.assets/"), "{}", text("Note.md"));
        assert_eq!(text("Other.md"), "other");
    }

    #[test]
    fn dropping_an_image_file_imports_it_and_oversize_pastes_show_the_hint() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let drop_dir = tempfile::tempdir().unwrap();
        let drop_path = drop_dir.path().join("photo.png");
        fs::write(&drop_path, demo_png(6, 4)).unwrap();
        let state = workspace_state(root.path(), store.path(), "Note.md", "start");
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        assert!(images::accepts_drop(std::slice::from_ref(&drop_path)));
        let txt = drop_dir.path().join("notes.md");
        fs::write(&txt, "x").unwrap();
        assert!(!images::accepts_drop(std::slice::from_ref(&txt)));

        runtime.update(|s, _tx| {
            images::on_drop_files(s, Pane::Main, std::slice::from_ref(&drop_path));
        });
        for _ in 0..600 {
            runtime.update(|s, tx| {
                images::poll(s, 0.0, tx);
            });
            runtime.frame(1.0 / 60.0);
            if !images::busy(&runtime.state) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let text = runtime.state.notes[0].body.text.clone();
        assert!(text.starts_with("start\n\n![Image](.assets/"), "{text:?}");
        assert!(text.ends_with(".png)\n\n"), "{text:?}");
        runtime.update(|s, _tx| s.notes[0].body.undo());
        assert_eq!(runtime.state.notes[0].body.text, "start");

        // A clipboard image over 40 megapixels is refused with the Mac app's hint.
        let mut header = b"\x89PNG\r\n\x1a\n".to_vec();
        header.extend_from_slice(&13u32.to_be_bytes());
        header.extend_from_slice(b"IHDR");
        header.extend_from_slice(&8000u32.to_be_bytes());
        header.extend_from_slice(&6000u32.to_be_bytes());
        let huge = rune::ClipboardImage::from_png(header).expect("64 MP clipboard images exist");
        let content = rune::ClipboardContent::new("").with_image(huge);
        runtime.update(|s, tx| {
            let id = s.notes[0].id;
            s.notes[0].body.focused = true;
            tx.focus(format!("body-{id}"), false);
        });
        settle(&mut runtime);
        runtime.update(|_s, tx| tx.request_paste());
        let requests = runtime.take_paste_requests();
        assert_eq!(requests.len(), 1);
        runtime.complete_paste(requests[0].id, Some(content));
        runtime.frame(1.0 / 60.0);
        assert_eq!(
            runtime.state.notice.as_ref().map(|n| n.message.as_str()),
            Some(images::IMAGE_ERROR)
        );
        assert!(!images::busy(&runtime.state));
        assert_eq!(runtime.state.notes[0].body.text, "start", "the oversize image changes nothing");
    }

    #[test]
    fn find_works_in_the_comparison_pane_when_it_is_focused() {
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            for (index, note) in s.notes.iter_mut().enumerate() {
                note.draft_id = format!("draft-{index}");
            }
            assert!(s.open_comparison_for(1));
        });
        settle(&mut runtime);
        let draft = runtime.state.comparison.as_ref().unwrap().draft_id.clone();
        let cmp_key = format!("comparison-body-{draft}");
        runtime.update(|_s, tx| {
            tx.focus(cmp_key.clone(), false);
        });
        settle(&mut runtime);
        assert!(runtime.state.comparison.as_ref().unwrap().body.focused, "comparison body focused");
        runtime.update(|s, _tx| {
            let body = &mut s.comparison.as_mut().unwrap().body;
            let at = body.text.find("smooth").unwrap();
            body.set_selection(at, at + 6);
        });
        cmd_key(&mut runtime, Key::Command('f'), rune::Mods::CMD);
        assert_eq!(runtime.state.find.pane, Pane::Comparison);
        assert_eq!(runtime.state.find.query.text, "smooth");
        assert!(runtime.state.find.matches.len() >= 1, "matches: {:?}", runtime.state.find.matches);
        let bar = runtime.presented("find-bar").expect("bar over the comparison");
        let pane = runtime.presented("comparison-pane").unwrap().0;
        assert!(
            bar.0[0] >= pane[0] - 0.5 && bar.0[0] + bar.0[2] <= pane[0] + pane[2] + 0.5,
            "bar {:?} in pane {:?}",
            bar.0,
            pane
        );
        let match_range = runtime.state.find.matches[0].clone();
        let rect = runtime.text_range_rects(&cmp_key, match_range.clone());
        assert!(!rect.is_empty(), "the comparison match is laid out");
        cmd_key(&mut runtime, Key::Escape, rune::Mods::NONE);
        let range = runtime.state.find.matches[runtime.state.find.current].clone();
        assert_eq!(runtime.state.comparison.as_ref().unwrap().body.range(), (range.start, range.end));
        assert!(runtime.state.comparison.as_ref().unwrap().body.focused);
    }

    #[test]
    fn the_slip_sheet_is_a_real_sheet_of_paper() {
        let mut runtime = Runtime::new(
            slip::slip_scene("Ask the framer about walnut shelves", false),
            view,
            (1240.0, 820.0),
            Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        settle(&mut runtime);
        let (sheet, opacity) = runtime.presented("slip-sheet").expect("the sheet is drawn");
        assert_eq!(opacity, 1.0);
        // The reported rect is the upright box around the slightly turned sheet.
        assert!(sheet[2] >= slip::SHEET_W && sheet[2] < slip::SHEET_W + 10.0, "sheet is {:?}", sheet);
        assert!(sheet[3] >= slip::SHEET_H && sheet[3] < slip::SHEET_H + 12.0, "sheet is {:?}", sheet);
        // The sheet sits on a neutral backdrop, inset by its shadow room.
        let (scene, _) = runtime.presented("slip-scene").unwrap();
        assert!(sheet[0] > scene[0] + 200.0 && sheet[1] > scene[1] + 200.0);
    }

    #[test]
    fn a_loose_slip_on_home_opens_as_a_new_note() {
        let mut runtime = Runtime::new(slip::home_scene(false), view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        settle(&mut runtime);
        let (card, _) = runtime.presented("home-slip-0").expect("the slip is tucked on Home");
        click_at(&mut runtime, card[0] + card[2] / 2.0, card[1] + card[3] / 2.0);
        settle(&mut runtime);
        assert_eq!(runtime.state.screen, Screen::Editor);
        assert_eq!(runtime.state.notes[runtime.state.active].body.text, "Ask the framer about walnut shelves before Thursday");
        assert_eq!(runtime.state.slips.items.len(), 2);
        // Home is clean again once the last slip has a home in a note.
        assert!(runtime.presented("home-slip-0").is_none());
    }

    #[test]
    fn loose_slips_in_the_stash_insert_at_the_caret_and_throw_away() {
        let mut state = slip::stash_scene(false);
        let at = "Most people tell you to visit Berlin in June".len();
        state.notes[state.active].body.set_selection(at, at);
        state.notes[state.active].body.focused = true;
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        settle(&mut runtime);
        let before = runtime.state.notes[runtime.state.active].body.text.clone();

        let (insert, _) = runtime.presented("slip-insert-0").expect("insert control");
        click_at(&mut runtime, insert[0] + insert[2] / 2.0, insert[1] + insert[3] / 2.0);
        settle(&mut runtime);
        let note = &runtime.state.notes[runtime.state.active];
        let after = note.body.text.clone();
        assert!(after.contains("

Ask the framer about walnut shelves before Thursday

"), "{after:?}");
        assert!(after.starts_with(&before[..at]));
        assert_eq!(runtime.state.slips.items.len(), 2);
        assert!(runtime.presented("slip-insert-2").is_none());

        // Throwing the next slip away leaves the remaining one in the panel.
        let (throw, _) = runtime.presented("slip-throw-0").expect("throw control");
        click_at(&mut runtime, throw[0] + throw[2] / 2.0, throw[1] + throw[3] / 2.0);
        settle(&mut runtime);
        assert_eq!(runtime.state.slips.items.len(), 1);
        assert_eq!(runtime.state.slips.items[0].text, "Book the train for the 17th");
    }

    // --- Read it back (proofreading view) ------------------------------------------------

    const PROOF_BODY: &str =
        "# First heading\n\nSecond sentence here.\n\nThird sentence follows.\n\nFourth one closes.";

    fn proofing(caret: usize) -> (Runtime<State>, &'static str) {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.active = 0;
        state.theme_override = Some(false);
        state.notes[0].private_comments.clear();
        state.notes[0].reviews.clear();
        state.notes[0].body =
            TextEdit::new(PROOF_BODY.to_string()).with_return_inserts_newline(true);
        state.notes[0].body.set_selection(caret, caret);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(|s, tx| proof::open(s, tx));
        settle(&mut runtime);
        (runtime, PROOF_BODY)
    }

    fn sentence_center(runtime: &Runtime<State>, block: usize) -> (f32, f32) {
        let (rect, _) = runtime
            .presented(&format!("proof-block-{block}"))
            .expect("the block is drawn");
        (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0)
    }

    fn double_click_at(runtime: &mut Runtime<State>, x: f32, y: f32) {
        runtime.pointer_move(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_down(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_down(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_up(x, y);
        settle(runtime);
    }

    #[test]
    fn read_it_back_opens_steps_and_pressing_a_sentence_speaks_from_there() {
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            s.notes[0].body = TextEdit::new(PROOF_BODY.to_string()).with_return_inserts_newline(true);
            s.notes[0].body.set_selection(0, 0);
        });
        settle(&mut runtime);
        runtime.update(|s, tx| {
            let id = s.notes[0].id;
            tx.focus(format!("body-{id}"), false);
        });
        settle(&mut runtime);
        // The shortcut opens the page over the editor.
        cmd_key(
            &mut runtime,
            Key::Command('p'),
            rune::Mods { cmd: true, shift: true, ..rune::Mods::NONE },
        );
        assert!(runtime.state.proof.open, "Shift-Command-P opens Read it back");
        assert!(runtime.presented("proof-overlay").is_some());
        assert!(runtime.presented("proof-controls").is_some());
        assert!(runtime.presented("proof-close").is_some());
        assert_eq!(runtime.state.proof.current, 0);
        // The page is measured narrower than the editor's 640-point column.
        let column = runtime.presented("proof-column").unwrap().0;
        assert!(column[2] < 640.0 && column[2] > 300.0, "proof column is {} wide", column[2]);

        // Arrows step by sentence.
        runtime.key(KeyEvent { key: Key::Right, mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert_eq!(runtime.state.proof.current, 1);
        runtime.key(KeyEvent { key: Key::Down, mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert_eq!(runtime.state.proof.current, 2);
        runtime.key(KeyEvent { key: Key::Up, mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert_eq!(runtime.state.proof.current, 1);
        runtime.key(KeyEvent { key: Key::Left, mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert_eq!(runtime.state.proof.current, 0);

        // Space starts and pauses reading aloud (fake speaker in tests).
        runtime.update(|s, _tx| proof::use_fake_speaker(s));
        runtime.key(KeyEvent { key: Key::Text(" ".into()), mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert!(runtime.state.proof.playing);
        assert_eq!(proof::fake_spoken(&runtime.state).last().unwrap().0, "First heading");
        runtime.key(KeyEvent { key: Key::Text(" ".into()), mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert!(!runtime.state.proof.playing);

        // Pressing a sentence marks it and starts reading from there.
        let (x, y) = sentence_center(&runtime, 2);
        click_at(&mut runtime, x, y);
        assert_eq!(runtime.state.proof.current, 2);
        assert!(runtime.state.proof.playing);
        assert_eq!(
            proof::fake_spoken(&runtime.state).last().unwrap().0,
            "Third sentence follows."
        );
        // The voice advances to the next sentence when the process ends.
        runtime.update(|s, tx| {
            proof::fake_finish(s);
            proof::poll(s, 1.0, tx);
        });
        settle(&mut runtime);
        assert_eq!(runtime.state.proof.current, 3);
        assert_eq!(
            proof::fake_spoken(&runtime.state).last().unwrap().0,
            "Fourth one closes."
        );
    }

    #[test]
    fn return_from_the_proof_page_puts_the_caret_at_the_sentence() {
        let (mut runtime, body) = proofing(0);
        runtime.update(|s, _tx| proof::use_fake_speaker(s));
        let target = runtime.state.proof.doc.sentences[2].source.clone();
        let (x, y) = sentence_center(&runtime, 2);
        click_at(&mut runtime, x, y);
        assert_eq!(runtime.state.proof.current, 2);

        runtime.key(KeyEvent { key: Key::Enter, mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert!(!runtime.state.proof.open);
        assert!(runtime.presented("proof-overlay").is_none());
        assert_eq!(runtime.state.notes[0].body.range(), (target.start, target.start));
        assert!(runtime.state.notes[0].body.focused, "the caret is back in the writing");
        assert!(body[target.start..].starts_with("Third sentence follows."));
    }

    #[test]
    fn double_clicking_a_sentence_and_the_fix_chip_return_to_it() {
        // Double-click a sentence.
        let (mut runtime, body) = proofing(0);
        let target = runtime.state.proof.doc.sentences[2].source.clone();
        let (x, y) = sentence_center(&runtime, 2);
        double_click_at(&mut runtime, x, y);
        assert!(!runtime.state.proof.open, "double-click returns to the editor");
        assert_eq!(runtime.state.notes[0].body.range(), (target.start, target.start));
        assert!(body[target.start..].starts_with("Third sentence follows."));

        // Resting the pointer on a sentence offers the quiet Fix hint beside it.
        let (mut runtime, body) = proofing(0);
        let target = runtime.state.proof.doc.sentences[1].source.clone();
        let (x, y) = sentence_center(&runtime, 1);
        runtime.pointer_move(x, y);
        settle(&mut runtime);
        assert_eq!(runtime.state.proof.hover, Some(1));
        let (chip, _) = runtime.presented("proof-fix").expect("the Fix hint shows on hover");
        assert!(chip[0] > x, "the hint sits beside the sentence");
        click_at(&mut runtime, chip[0] + chip[2] / 2.0, chip[1] + chip[3] / 2.0);
        assert!(!runtime.state.proof.open);
        assert_eq!(runtime.state.notes[0].body.range(), (target.start, target.start));
        assert!(body[target.start..].starts_with("Second sentence here."));
    }

    #[test]
    fn escape_and_the_close_button_leave_the_caret_untouched_and_the_look_switches() {
        let (mut runtime, _) = proofing(0);
        // Without a system voice the floating control offers stepping only.
        #[cfg(not(target_os = "macos"))]
        {
            assert!(runtime.presented("proof-play").is_none(), "no play without a voice");
            assert!(runtime.presented("proof-speed-1").is_none(), "no speed without a voice");
            assert!(runtime.presented("proof-prev").is_some());
            assert!(runtime.presented("proof-next").is_some());
        }
        runtime.update(|s, _tx| proof::use_fake_speaker(s));
        let before = runtime.state.notes[0].body.range();
        runtime.key(KeyEvent { key: Key::Escape, mods: rune::Mods::NONE });
        settle(&mut runtime);
        assert!(!runtime.state.proof.open);
        assert_eq!(runtime.state.notes[0].body.range(), before);
        assert!(runtime.state.notes[0].body.focused);

        // The quiet close control at the top right works too.
        runtime.update(|s, tx| proof::open(s, tx));
        settle(&mut runtime);
        assert!(runtime.state.proof.open);
        let (close, _) = runtime.presented("proof-close").unwrap();
        assert!(close[0] > 1100.0 && close[1] < 60.0, "close control sits at the top right");
        click_at(&mut runtime, close[0] + close[2] / 2.0, close[1] + close[3] / 2.0);
        assert!(!runtime.state.proof.open);

        // Typed and Plain change the measure while keeping the same document.
        runtime.update(|s, tx| proof::open(s, tx));
        settle(&mut runtime);
        let typed = runtime.presented("proof-column").unwrap().0[2];
        let (plain, _) = runtime.presented("proof-look-plain").unwrap();
        click_at(&mut runtime, plain[0] + plain[2] / 2.0, plain[1] + plain[3] / 2.0);
        assert_eq!(runtime.state.proof.look, proof::Look::Plain);
        let plain_width = runtime.presented("proof-column").unwrap().0[2];
        assert!(plain_width > typed + 40.0, "plain is wider than typed: {plain_width} vs {typed}");
        assert_eq!(runtime.state.proof.current, 0);
    }

    #[test]
    fn the_proof_page_starts_at_the_caret_paragraph_and_scrolls_to_it() {
        let mut body = String::new();
        for index in 0..26 {
            body.push_str(&format!(
                "Paragraph number {index} has a sentence. And a second sentence follows it.\n\n"
            ));
        }
        let caret = body.find("Paragraph number 20").unwrap();
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.active = 0;
        state.theme_override = Some(false);
        state.notes[0].body = TextEdit::new(body.clone()).with_return_inserts_newline(true);
        state.notes[0].body.set_selection(caret, caret);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(|s, tx| proof::open(s, tx));
        runtime.update(|s, tx| {
            proof::poll(s, 0.0, tx);
        });
        settle(&mut runtime);
        assert_eq!(runtime.state.proof.current, 40);
        let sentence = runtime.state.proof.doc.sentences[40].range.clone();
        let block_index = runtime
            .state
            .proof
            .doc
            .blocks
            .iter()
            .position(|block| block.sentences.contains(&40))
            .unwrap();
        let (block, _) = runtime
            .presented(&format!("proof-block-{block_index}"))
            .unwrap();
        let viewport = runtime.presented("proof-overlay").unwrap().0;
        assert!(
            block[1] > viewport[1] + 60.0 && block[1] < viewport[1] + viewport[3] - 120.0,
            "the starting sentence is comfortably in view: block {block:?} in {viewport:?} (sentences {sentence:?})"
        );
        assert_eq!(runtime.state.proof.doc.sentences[40].source.start, caret);
    }


    #[test]
    fn the_palette_offers_read_it_back() {
        let mut runtime = editor();
        runtime.update(|s, _tx| {
            open_palette(s);
            s.palette_query = TextEdit::new("read it back");
        });
        settle(&mut runtime);
        let groups = palette_groups(&runtime.state);
        let index = (0..groups.len())
            .find(|&index| matches!(groups.target(index), Some(PaletteTarget::ReadItBack)))
            .expect("the palette lists Read it Back");
        runtime.update(|s, tx| {
            s.palette_selection = index;
            palette_run_selected(s, tx);
        });
        settle(&mut runtime);
        assert!(runtime.state.proof.open, "running the palette action opens the page");
        assert!(!runtime.state.palette_open);
    }

    #[test]
    fn fixing_a_sentence_scrolls_the_editor_to_it() {
        let mut body = String::new();
        for index in 0..30 {
            body.push_str(&format!(
                "Paragraph number {index} has a sentence. And a second sentence follows it.\n\n"
            ));
        }
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.active = 0;
        state.theme_override = Some(false);
        state.notes[0].private_comments.clear();
        state.notes[0].reviews.clear();
        state.notes[0].body = TextEdit::new(body).with_return_inserts_newline(true);
        state.notes[0].body.set_selection(0, 0);
        let mut runtime = Runtime::new(state, view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(|s, tx| proof::open(s, tx));
        settle(&mut runtime);
        // Return from a sentence far below the fold: the editor centers it.
        runtime.update(|s, tx| proof::fix_sentence(s, tx, 20));
        settle(&mut runtime);
        assert!(!runtime.state.proof.open);
        let body_key = format!("body-{}", runtime.state.notes[0].id);
        let caret = runtime.state.notes[0].body.range().0;
        let rects = runtime.text_range_rects(&body_key, caret..caret + 1);
        assert!(!rects.is_empty(), "the caret is laid out in the editor");
        let y = rects[0][1];
        assert!(y > 40.0 && y < 820.0, "the editor scrolled to the sentence (y = {y})");
    }


    // ---- Keep going and sentence versions ------------------------------------------------

    #[test]
    fn keep_going_holds_earlier_sentences_and_typing_continues_at_the_end() {
        let mut runtime = editor();
        runtime.update(|s, tx| {
            s.notes[0].body = TextEdit::new("One. Two. Three.").with_return_inserts_newline(true);
            s.notes[0].body.set_caret(16);
            s.session.keep_going = true;
            tx.focus(format!("body-{}", s.notes[0].id), false);
        });
        settle(&mut runtime);
        runtime.update(|s, tx| s.start_writing_session(tx));
        settle(&mut runtime);
        let point = runtime.state.session.keep.point(&keep_going::draft_key(&runtime.state.notes[0]));
        assert_eq!(point, Some(10), "the current sentence starts at the last full stop");
        let fade = keep_going::fade_ranges(&runtime.state, 0);
        assert!(!fade.is_empty());
        assert_eq!(fade.last().unwrap().0.end, 10);
        assert!(runtime.presented("session-status").is_some());

        // Typing goes into the current sentence as usual.
        press(&mut runtime, Key::Text(" More".into()));
        assert_eq!(runtime.state.notes[0].body.text, "One. Two. Three. More");
        // Backspace stops softly at the start of the current sentence.
        for _ in 0..30 {
            press(&mut runtime, Key::Backspace);
        }
        assert_eq!(runtime.state.notes[0].body.text, "One. Two. ");
        assert_eq!(runtime.state.notes[0].body.range(), (10, 10));

        // With the caret in earlier writing, typing moves to the end and continues there.
        runtime.update(|s, _tx| s.notes[0].body.set_caret(1));
        press(&mut runtime, Key::Text("X".into()));
        assert_eq!(runtime.state.notes[0].body.text, "One. Two. X");
        assert_eq!(runtime.state.notes[0].body.range(), (11, 11));

        // Pasting with the caret in earlier writing lands at the end too.
        runtime.update(|s, _tx| s.notes[0].body.set_caret(2));
        cmd_key(&mut runtime, Key::Command('v'), rune::Mods::CMD);
        let requests = runtime.take_paste_requests();
        assert_eq!(requests.len(), 1);
        runtime.complete_paste(requests[0].id, Some(rune::ClipboardContent::new("!")));
        settle(&mut runtime);
        assert_eq!(runtime.state.notes[0].body.text, "One. Two. X!");

        // Turning the option off lifts the fades and the lock; the text is never changed by it.
        runtime.update(|s, _tx| s.session.keep_going = false);
        settle(&mut runtime);
        assert!(keep_going::fade_ranges(&runtime.state, 0).is_empty());
        runtime.update(|s, _tx| s.notes[0].body.set_caret(1));
        press(&mut runtime, Key::Text("Y".into()));
        assert_eq!(runtime.state.notes[0].body.text, "OYne. Two. X!");
    }

    #[test]
    fn the_session_menu_toggles_keep_going() {
        let mut runtime = editor();
        runtime.update(|s, tx| {
            s.session.keep_going = true;
            s.start_writing_session(tx);
        });
        settle(&mut runtime);
        runtime.update(|s, _tx| {
            s.toolbar_dimmed = false;
            s.session.menu_open = true;
        });
        settle(&mut runtime);
        let label = runtime
            .find_by_role_in("session-menu-card", "text", "Keep going")
            .expect("the keep going row")
            .rect;
        click_at(&mut runtime, label[0] + label[2] / 2.0, label[1] + label[3] / 2.0);
        assert!(!runtime.state.session.keep_going);
        assert!(keep_going::fade_ranges(&runtime.state, 0).is_empty());
        assert!(runtime.state.session.is_active(), "turning it off edits freely, the session goes on");
    }

    #[test]
    fn the_session_setup_offers_keep_going_and_starts_with_it() {
        let mut runtime = editor();
        runtime.update(|s, _tx| s.session.open_setup());
        settle(&mut runtime);
        let note = runtime
            .find_all_by_role_in("session-panel", "text", "Only the sentence you’re on can be changed.");
        assert!(!note.is_empty(), "the one-line explanation sits under the switch");
        let toggle = runtime
            .find_by_role_in("session-panel", "switch", "Keep going")
            .expect("the keep going switch")
            .rect;
        assert!(!runtime.state.session.keep_going);
        click_at(&mut runtime, toggle[0] + toggle[2] / 2.0, toggle[1] + toggle[3] / 2.0);
        assert!(runtime.state.session.keep_going);
        let start = format!("Start · {}", sessions::copy::goal_label(runtime.state.session.goal));
        click_button(&mut runtime, "session-panel", &start);
        assert!(runtime.state.session.is_active());
        assert!(runtime.state.session.keep_going);
        assert!(runtime.state.session.keep.point(&keep_going::draft_key(&runtime.state.notes[0])).is_some());
    }

    #[test]
    fn the_selection_pill_starts_a_version_that_can_be_written_flipped_and_kept() {
        let mut runtime = editor();
        let text = "First line stays. A sentence to revise. Closing words stay.";
        let original = "A sentence to revise.".to_string();
        let start = text.find(&original).unwrap();
        let end = start + original.len();
        runtime.update(|s, tx| {
            s.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
            s.notes[0].observed_body = text.to_string();
            tx.focus(format!("body-{}", s.notes[0].id), false);
        });
        settle(&mut runtime);
        select(&mut runtime, start, end);
        click_button(&mut runtime, "selection-pill", "Try another version");
        assert_eq!(runtime.state.versions.items.len(), 1);
        let record = runtime.state.versions.items[0].clone();
        assert_eq!(record.versions, vec![original.clone(), original.clone()]);
        assert_eq!(record.index, 1);
        assert!(runtime.state.versions.fresh.is_some());
        assert_eq!(runtime.state.notes[0].body.range(), (start, end), "the sentence is selected for typing");

        // Typing over the selection writes the new wording; the old one stays tucked behind.
        press(&mut runtime, Key::Text("A calmer opening sentence.".into()));
        runtime.update(|s, _tx| {
            s.observe_edits_at(1.0);
        });
        settle(&mut runtime);
        let record = runtime.state.versions.items[0].clone();
        assert_eq!(record.versions, vec![original.clone(), "A calmer opening sentence.".to_string()]);
        assert_eq!(record.index, 1);
        assert!(runtime.state.versions.fresh.is_none());
        assert!(runtime.state.notes[0].body.text.contains("A calmer opening sentence."));

        // The quiet control sits with the passage, below its line.
        let (control, opacity) = runtime.presented("versions-control").expect("the version control is shown");
        assert_eq!(opacity, 1.0);
        let body = format!("body-{}", runtime.state.notes[0].id);
        let (text_rect, _) = runtime.presented(&body).unwrap();
        assert!(control[0] >= text_rect[0] - 1.0 && control[1] > text_rect[1]);
        let range = record.anchor.range();
        let line = runtime.text_range_rects(&body, range.clone());
        assert!(!line.is_empty());
        assert!(control[1] >= line[0][1] + line[0][3] - 1.0, "control {:?} below line {:?}", control, line[0]);

        // Flipping swaps the wording in place.
        click_button(&mut runtime, "versions-control", "Next version");
        assert_eq!(runtime.state.versions.items[0].index, 0);
        assert!(runtime.state.notes[0].body.text.contains(&original));
        assert!(!runtime.state.notes[0].body.text.contains("A calmer opening sentence."));
        click_button(&mut runtime, "versions-control", "Previous version");
        assert_eq!(runtime.state.versions.items[0].index, 1);
        assert!(runtime.state.notes[0].body.text.contains("A calmer opening sentence."));

        // "Keep this one" drops the other wording into the Stash and leaves the page alone.
        let shown = runtime.state.notes[0].body.text.clone();
        click_button(&mut runtime, "versions-control", "Keep this one");
        assert!(runtime.state.versions.items.is_empty());
        assert_eq!(runtime.state.notes[0].body.text, shown);
        assert!(runtime.state.stash.text.text.contains(&original), "stash: {}", runtime.state.stash.text.text);
        settle(&mut runtime);
        assert!(runtime.presented("versions-control").is_none());
    }

    #[test]
    fn versions_start_from_the_palette_the_shortcut_and_the_add_button() {
        let mut runtime = editor();
        let titles: Vec<String> = palette_groups(&runtime.state)
            .actions
            .into_iter()
            .map(|item| item.title)
            .collect();
        assert!(titles.iter().any(|title| title == "Try Another Version"));

        let alt_cmd = rune::Mods { cmd: true, alt: true, ..rune::Mods::NONE };
        let text = "First sentence. Second sentence here. Third.";
        runtime.update(|s, tx| {
            s.notes[0].body = TextEdit::new(text).with_return_inserts_newline(true);
            s.notes[0].body.set_caret(text.find("Second").unwrap());
            s.notes[0].observed_body = text.to_string();
            tx.focus(format!("body-{}", s.notes[0].id), false);
        });
        settle(&mut runtime);
        // ⌥⌘V picks the sentence at the caret and selects it.
        cmd_key(&mut runtime, Key::Command('v'), alt_cmd);
        assert_eq!(runtime.state.versions.items.len(), 1);
        let record = runtime.state.versions.items[0].clone();
        assert_eq!(record.versions[0], "Second sentence here.");
        let (a, b) = runtime.state.notes[0].body.range();
        assert_eq!(&runtime.state.notes[0].body.text[a..b], "Second sentence here.");

        // Type the new wording, then flip with ⌥⌘→ and back with ⌥⌘←.
        press(&mut runtime, Key::Text("Another second sentence.".into()));
        runtime.update(|s, _tx| {
            s.observe_edits_at(1.0);
        });
        settle(&mut runtime);
        assert_eq!(runtime.state.notes[0].body.text, "First sentence. Another second sentence. Third.");
        cmd_key(&mut runtime, Key::Right, alt_cmd);
        assert_eq!(runtime.state.notes[0].body.text, text);
        assert_eq!(runtime.state.versions.items[0].index, 0);
        cmd_key(&mut runtime, Key::Left, alt_cmd);
        assert_eq!(runtime.state.notes[0].body.text, "First sentence. Another second sentence. Third.");
        assert_eq!(runtime.state.versions.items[0].index, 1);

        // The + on the control adds a third version and selects the sentence for it.
        let add = runtime
            .find_by_role_in("versions-control", "button", "Add a version")
            .expect("the add button")
            .rect;
        click_at(&mut runtime, add[0] + add[2] / 2.0, add[1] + add[3] / 2.0);
        assert_eq!(runtime.state.versions.items[0].versions.len(), 3);
        assert_eq!(runtime.state.versions.items[0].index, 2);
        let (a, b) = runtime.state.notes[0].body.range();
        assert_eq!(&runtime.state.notes[0].body.text[a..b], "Another second sentence.");
        press(&mut runtime, Key::Text("A third wording entirely.".into()));
        runtime.update(|s, _tx| {
            s.observe_edits_at(1.0);
        });
        let record = runtime.state.versions.items[0].clone();
        assert_eq!(record.versions.len(), 3);
        assert_eq!(record.versions[2], "A third wording entirely.");
        assert_eq!(record.index, 2);

        // The palette runs the same action.
        let first_end = text.find("First sentence.").unwrap() + "First sentence.".len();
        runtime.update(|s, _tx| {
            s.notes[0].body.set_selection(0, first_end);
            open_palette(s);
        });
        settle(&mut runtime);
        runtime.update(|s, tx| {
            run_palette_target(s, tx, PaletteTarget::AnotherVersion);
        });
        assert!(!runtime.state.palette_open);
        assert!(runtime.state.versions.items.iter().any(|record| record.anchor.quote == "First sentence."));
    }

    #[test]
    fn the_versions_control_appears_when_the_passage_is_hovered() {
        let mut runtime = Runtime::new(versions_scene(false), view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        settle(&mut runtime);
        let body = format!("body-{}", runtime.state.notes[0].id);
        let range = runtime.state.versions.items[0].anchor.range();
        // The caret is in the passage in the scene, so the control is shown.
        assert!(runtime.presented("versions-control").is_some());
        // Move the caret away and take focus off the writing: only hover shows it now.
        runtime.update(|s, tx| {
            s.notes[0].body.set_caret(0);
            tx.blur();
        });
        settle(&mut runtime);
        assert!(runtime.presented("versions-control").is_none());
        let rect = runtime.text_range_rects(&body, range.clone())[0];
        runtime.pointer_move(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        settle(&mut runtime);
        assert!(runtime.presented("versions-control").is_some(), "hover shows the control");
        runtime.pointer_move(1100.0, 760.0);
        settle(&mut runtime);
        assert!(runtime.presented("versions-control").is_none(), "and moving away hides it");
    }
}
