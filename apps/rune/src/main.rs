//! Matilde — Rune desktop app.
//! Paper-first writing experience with fanned Home cards, smooth zero-bounce transitions,
//! live concealed-syntax Markdown editing, margin comments, and ⌘K command palette.

#![forbid(unsafe_code)]

mod branching;
mod comparison;
mod editor_rules;
mod folders;
mod markdown;
mod model;
mod theme;
mod trash;
mod workspace;

use rune::text::FontFace;
use rune::{
    App, AppSpec, Color, Cursor, Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, Titlebar, Transition,
    Tx, col, el, row, text, text_input,
};

use crate::comparison::Comparison;
use crate::editor_rules::handle_editor_key;
use crate::markdown::style_markdown;
use crate::model::{Note, Screen, State, note_title_label, poll_state, sidebar_goal_label};
use crate::theme::{
    BUTTON_MOTION, CARD_MOTION, NEWSREADER_ITALIC, NEWSREADER_ROMAN, Paper, SIDEBAR_MOTION, serif,
    ui_font,
};
use crate::trash::should_trash_on_shortcut;

fn handle_global_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if should_trash_on_shortcut(ev, s.sidebar_focused) {
        if s.screen == Screen::Editor {
            s.trash_active();
        }
        return true;
    }
    if ev.is_command('k') {
        s.palette_open = !s.palette_open;
        if s.palette_open {
            s.palette_query = TextEdit::new("");
            s.sidebar_focused = false;
        }
        return true;
    }
    if ev.is_command('\\') && s.screen == Screen::Editor {
        s.sidebar_open = !s.sidebar_open;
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
    if ev.key == Key::Escape {
        if s.palette_open {
            s.palette_open = false;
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
    let content = match s.screen {
        Screen::Home => home_view(s, p),
        Screen::Editor if !s.notes.is_empty() => editor_view(s, p),
        Screen::Editor => home_view(s, p),
    };

    let mut root = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(p.bg)
        .on_key_preview(handle_global_key)
        .child(content);

    if s.palette_open {
        root = root.child(palette_overlay(s, p));
    }

    root
}

fn home_view(s: &State, p: Paper) -> El {
    let drag_bar = el().key("home-drag").w_full().h(42.0).window_drag();

    let date = text("Tuesday, December 29")
        .font(ui_font(12.5, 500.0).tracking(0.4))
        .color(p.muted);

    let greeting = text("Good evening. Time to write?")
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
        .child(new_btn);

    // Three fanned cards rising up from the bottom edge
    let angles: [f32; 3] = [-0.055, 0.0, 0.055];
    let lift_y: [f32; 3] = [28.0, 6.0, 28.0];

    let mut fan = row()
        .key("home-fan")
        .justify_center()
        .items_end()
        .gap(-18.0);
    for (slot, note) in s.notes.iter().take(3).enumerate() {
        let idx = slot;
        let title_str = note.title.text.to_string();
        let preview = plain_preview(&note.body.text, 150);

        let card = col()
            .key(format!("card-{}", note.id))
            .matched(format!("note-surface-{}", note.id))
            .w(290.0)
            .h(255.0)
            .padding(24.0)
            .gap(10.0)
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

        fan = fan.child(card);
    }

    let fan_wrap = el().w_full().h(230.0).clip_y().child(fan.w_full());

    col()
        .key("home-screen")
        .w_full()
        .h_full()
        .child(drag_bar)
        .child(hero)
        .child(fan_wrap)
}

/// Strip Markdown syntax symbols for a clean card preview excerpt.
fn plain_preview(md: &str, max_chars: usize) -> String {
    let cleaned = md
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

fn editor_view(s: &State, p: Paper) -> El {
    let active_idx = s.active.min(s.notes.len().saturating_sub(1));
    let active_note = &s.notes[active_idx];

    // Collapsible Linear-style sidebar (smooth zero-bounce spring)
    let active_family = active_note.family_key();
    let sidebar_w = if s.sidebar_open { 252.0 } else { 0.0 };
    let mut sidebar_list = col().w_full().gap(2.0).px(10.0).pb(16.0);
    for folder in &s.folders {
        let collapsed = s.is_folder_collapsed(folder);
        sidebar_list = sidebar_list.child(folder_header(s, folder, collapsed, p));
        if collapsed {
            continue;
        }
        for (main_index, count) in s.families_in_folder(folder) {
            let note = &s.notes[main_index];
            sidebar_list = sidebar_list.child(sidebar_family_row(
                main_index,
                note,
                count,
                note.family_key() == active_family,
                p,
            ));
        }
    }

    let sidebar_top = row()
        .w_full()
        .h(42.0)
        .pl(86.0)
        .pr(12.0)
        .center_y()
        .justify_end()
        .gap(6.0)
        .window_drag()
        .child(icon_pill("Home", p, |s, _tx| s.go_home()))
        .child(icon_pill("⌘K", p, |s, _tx| {
            s.palette_open = true;
            s.palette_query = TextEdit::new("");
            s.sidebar_focused = false;
        }))
        .child(icon_pill("+", p, |s, tx| {
            s.sidebar_focused = true;
            s.create_note(tx);
        }));

    let sidebar = col()
        .key("sidebar")
        .w(sidebar_w)
        .h_full()
        .clip_x()
        .fill(p.sidebar)
        .border_sides(
            [0.0, if s.sidebar_open { 1.0 } else { 0.0 }, 0.0, 0.0],
            p.hairline,
        )
        .motion(SIDEBAR_MOTION)
        .child(sidebar_top)
        .child(
            sidebar_list
                .scroll(ScrollSpec::default())
                .grow(1.0)
                .min_h(0.0),
        );

    let mut screen = row()
        .key("editor-screen")
        .w_full()
        .h_full()
        .child(sidebar)
        .child(paper_stage(s, active_idx, active_note, p));

    if s.comparison.is_some() {
        screen = screen.child(comparison_pane(s, p));
    }
    screen
}

fn folder_header(s: &State, folder: &str, collapsed: bool, p: Paper) -> El {
    let is_root = folder.is_empty();
    let label = if is_root {
        "NOTES".to_string()
    } else {
        folder.to_uppercase()
    };
    let chevron = if collapsed { "▸" } else { "▾" };
    let toggle_folder = folder.to_string();
    let hover_folder = folder.to_string();

    let toggle = row()
        .key(format!("folder-toggle-{folder}"))
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .gap(5.0)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| {
            s.sidebar_focused = true;
            s.toggle_folder(&toggle_folder);
        })
        .child(
            text(chevron)
                .font(ui_font(9.5, 500.0))
                .color(p.muted.alpha(0.65)),
        )
        .child(
            text(label)
                .font(
                    ui_font(10.5, if is_root { 600.0 } else { 500.0 }).tracking(if is_root {
                        0.8
                    } else {
                        0.2
                    }),
                )
                .color(p.muted.alpha(0.85))
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );

    let mut header = row()
        .key(format!("folder-row-{folder}"))
        .w_full()
        .center_y()
        .gap(4.0)
        .px(8.0)
        .pt(if is_root { 8.0 } else { 10.0 })
        .pb(4.0)
        .radius(6.0)
        .hover(p.ink.alpha(0.04))
        .on_hover_change(move |s: &mut State, inside, _tx| {
            if inside {
                s.hover_folder = Some(hover_folder.clone());
            } else if s.hover_folder.as_deref() == Some(hover_folder.as_str()) {
                s.hover_folder = None;
            }
        })
        .child(toggle);

    if s.hover_folder.as_deref() == Some(folder) {
        let folder_for_add = folder.to_string();
        header = header.child(
            el().key(format!("folder-add-{folder}"))
                .px(5.0)
                .py(1.0)
                .radius(5.0)
                .hover(p.ink.alpha(0.09))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.sidebar_focused = true;
                    let folder = folder_for_add.clone();
                    s.create_note_in_folder(&folder, tx);
                })
                .child(
                    text("+")
                        .font(ui_font(12.0, 500.0))
                        .color(p.muted.alpha(0.85)),
                ),
        );
    }
    header
}

fn sidebar_family_row(
    index: usize,
    note: &Note,
    branch_count: usize,
    selected: bool,
    p: Paper,
) -> El {
    let title = note_title_label(&note.title.text);
    let subtitle = sidebar_goal_label(&note.goal.text);
    let mut title_row = row().w_full().center_y().gap(6.0).child(
        text(title)
            .font(ui_font(13.0, if selected { 600.0 } else { 500.0 }))
            .color(p.ink)
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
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
    col()
        .key(format!("sb-note-{}", note.id))
        .w_full()
        .px(8.0)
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
        .on_press(move |s: &mut State| {
            s.sidebar_focused = true;
            s.open_note(index);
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
        )
}

fn draft_controls(s: &State, active_idx: usize, active_note: &Note, p: Paper) -> El {
    let family_key = active_note.family_key();
    let members = s.family_indices(&family_key);
    let count = members.len().max(1);
    let position = members
        .iter()
        .position(|member| *member == active_idx)
        .unwrap_or(0)
        + 1;
    let label = format!("Draft {position} of {count}");
    let open = s.switcher_open && count > 1;

    let switcher = el()
        .key("draft-switcher")
        .px(8.0)
        .py(4.0)
        .radius(6.0)
        .hover(p.ink.alpha(0.06))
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

    let branch_button = el()
        .key("draft-branch")
        .px(9.0)
        .py(4.0)
        .radius(6.0)
        .fill(p.ink.alpha(0.05))
        .hover(p.ink.alpha(0.09))
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State, _tx: &mut Tx| {
            s.sidebar_focused = false;
            s.branch_active();
        })
        .child(
            text("Branch")
                .font(ui_font(12.0, 500.0))
                .color(p.ink.alpha(0.78)),
        );

    let mut controls = col().key("draft-controls").w_full().gap(8.0).pb(6.0).child(
        row()
            .w_full()
            .center_y()
            .gap(6.0)
            .child(switcher)
            .child(branch_button),
    );

    if open {
        let mut list = col()
            .key("draft-switcher-list")
            .w_full()
            .padding(6.0)
            .gap(2.0)
            .radius(10.0)
            .fill(p.card)
            .border(1.0, p.hairline)
            .shadow(6.0, 18.0, p.shadow.alpha(0.5));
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
                    .child(
                        text(if is_current { "Current" } else { "" })
                            .font(ui_font(10.5, 500.0))
                            .color(p.muted),
                    ),
            );
        }
        controls = controls.child(list);
    }
    controls
}

fn paper_stage(s: &State, active_idx: usize, active_note: &Note, p: Paper) -> El {
    let title_input = text_input(&active_note.title, serif(31.0, 600.0, 38.0))
        .key(format!("title-{}", active_note.id))
        .label("Title")
        .placeholder("Untitled", p.muted.alpha(0.5))
        .w_full()
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(move |s: &mut State| &mut s.notes[active_idx].title);

    let goal_row = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(
            text("⚑")
                .font(ui_font(12.5, 500.0))
                .color(p.muted.alpha(0.7)),
        )
        .child(
            text_input(&active_note.goal, serif(15.5, 400.0, 22.0).italic())
                .key(format!("goal-{}", active_note.id))
                .label("Goal")
                .placeholder("Add a writing goal…", p.muted.alpha(0.55))
                .single_line()
                .grow(1.0)
                .color(p.muted)
                .caret(p.accent, p.accent.alpha(0.20))
                .on_focus_change(|s: &mut State, focused, _tx| {
                    if focused {
                        s.sidebar_focused = false;
                    }
                })
                .on_edit(move |s: &mut State| &mut s.notes[active_idx].goal),
        );

    let body_caret = active_note.body.focused.then(|| active_note.body.range());
    let styled = style_markdown(&active_note.body.text, body_caret, p);

    let body_input = text_input(&active_note.body, serif(19.0, 400.0, 31.0))
        .key(format!("body-{}", active_note.id))
        .label("Note body")
        .placeholder("Start writing…", p.muted.alpha(0.45))
        .return_inserts_newline(true)
        .spans(styled.spans)
        .conceal(styled.conceal)
        .replace_ranges(styled.replacements)
        .w_full()
        .min_h(520.0)
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(move |s: &mut State| &mut s.notes[active_idx].body)
        .on_input_key(move |s: &mut State, ev, _tx| {
            handle_editor_key(&mut s.notes[active_idx].body, ev)
        });

    let writing_column = col()
        .w_full()
        .max_w(640.0)
        .pt(58.0)
        .pb(120.0)
        .gap(14.0)
        .child(draft_controls(s, active_idx, active_note, p))
        .child(title_input)
        .child(goal_row)
        .child(el().w_full().h(6.0))
        .child(body_input);

    let split = s.comparison.is_some();
    let mut page_group = row()
        .w_full()
        .justify_center()
        .items_start()
        .px(if split { 20.0 } else { 36.0 })
        .gap(36.0)
        .child(writing_column);

    if s.margin_open && !split && !active_note.comments.is_empty() {
        page_group = page_group.child(margin_column(s, active_note, p));
    }

    let scroll_canvas = el()
        .key(format!("canvas-scroll-{}", active_note.id))
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .child(page_group);

    let top_title = {
        let t = active_note.title.text.trim();
        if t.is_empty() {
            "Untitled".to_string()
        } else {
            t.to_string()
        }
    };

    let compare_label = if s.comparison.is_some() {
        "Compare ✓"
    } else {
        "Compare"
    };

    let top_bar = row()
        .key("editor-top-bar")
        .w_full()
        .h(48.0)
        .pl(if s.sidebar_open { 16.0 } else { 86.0 })
        .pr(16.0)
        .center_y()
        .justify_between()
        .backdrop_blur(12.0)
        .gradient(p.bg.alpha(0.92), p.bg.alpha(0.0))
        .window_drag()
        .child(row().gap(6.0).child(icon_pill(
            if s.sidebar_open {
                "Hide Sidebar"
            } else {
                "Sidebar"
            },
            p,
            |s, _tx| s.sidebar_open = !s.sidebar_open,
        )))
        .child(if s.comparison.is_some() {
            el()
        } else {
            text(top_title)
                .font(serif(14.0, 500.0, 18.0))
                .color(p.muted)
        })
        .child(
            row()
                .gap(6.0)
                .child(icon_pill(compare_label, p, |s, _tx| {
                    s.toggle_comparison();
                }))
                .child(icon_pill("Trash", p, |s, _tx| {
                    s.trash_active();
                }))
                .child(icon_pill(
                    if s.margin_open {
                        "Hide Margin"
                    } else {
                        "Margin"
                    },
                    p,
                    |s, _tx| s.margin_open = !s.margin_open,
                ))
                .child(icon_pill("Theme", p, |s, _tx| {
                    s.theme_override = Some(!s.theme_override.unwrap_or(false));
                }))
                .child(icon_pill("Home", p, |s, _tx| s.go_home())),
        )
        .absolute(0.0, 0.0);

    let bottom_fade = el()
        .w_full()
        .h(44.0)
        .gradient(p.bg.alpha(0.0), p.bg.alpha(0.92))
        .inert()
        .pin(Some(0.0), None, Some(0.0), Some(0.0));

    el().key(format!("paper-stage-{}", active_note.id))
        .matched(format!("note-surface-{}", active_note.id))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.bg)
        .motion(CARD_MOTION)
        .child(scroll_canvas)
        .child(top_bar)
        .child(bottom_fade)
}

fn comparison_pane(s: &State, p: Paper) -> El {
    let Some(comparison) = s.comparison.as_ref() else {
        return el();
    };
    let header = row()
        .key("comparison-header")
        .w_full()
        .h(48.0)
        .px(18.0)
        .center_y()
        .justify_between()
        .window_drag()
        .child(
            row()
                .gap(8.0)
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
        .font(serif(26.0, 600.0, 32.0))
        .color(p.ink)
        .w_full()
        .wrap();
    let goal = if comparison.goal.trim().is_empty() {
        None
    } else {
        Some(
            text(comparison.goal.clone())
                .font(serif(14.5, 400.0, 21.0).italic())
                .color(p.muted)
                .w_full()
                .wrap(),
        )
    };

    let body_caret = comparison.body.focused.then(|| comparison.body.range());
    let styled = style_markdown(&comparison.body.text, body_caret, p);
    let body_input = text_input(&comparison.body, serif(18.0, 400.0, 29.0))
        .key(format!("comparison-body-{}", comparison.draft_id))
        .label("Comparison editor")
        .placeholder("Start writing…", p.muted.alpha(0.45))
        .return_inserts_newline(true)
        .spans(styled.spans)
        .conceal(styled.conceal)
        .replace_ranges(styled.replacements)
        .w_full()
        .min_h(480.0)
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(|s: &mut State| &mut s.comparison.as_mut().unwrap().body)
        .on_input_key(|s: &mut State, ev, _tx| {
            if let Some(comparison) = s.comparison.as_mut() {
                handle_editor_key(&mut comparison.body, ev)
            } else {
                false
            }
        });

    let mut column = col()
        .w_full()
        .max_w(640.0)
        .pt(54.0)
        .pb(120.0)
        .gap(12.0)
        .child(title);
    if let Some(goal) = goal {
        column = column.child(goal);
    }
    column = column.child(el().w_full().h(4.0)).child(body_input);

    let scroll = el()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            row()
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
    pane.child(scroll)
}

fn margin_column(s: &State, note: &Note, p: Paper) -> El {
    let mut cards = col()
        .key("margin-column")
        .w(276.0)
        .pt(142.0)
        .gap(14.0)
        .transition(Transition::opacity());

    for (idx, comment) in note.comments.iter().enumerate() {
        let rule_color = if comment.is_matilde {
            p.accent
        } else {
            p.yellow_rule
        };
        let quote_bg = if comment.is_matilde {
            p.accent.alpha(0.07)
        } else {
            p.yellow_tint
        };

        let quote_block = row()
            .w_full()
            .gap(8.0)
            .px(8.0)
            .py(6.0)
            .radius(6.0)
            .fill(quote_bg)
            .child(el().w(2.5).h_full().radius(2.0).fill(rule_color))
            .child(
                text(format!("“{}”", comment.quote))
                    .font(serif(13.0, 400.0, 18.0).italic())
                    .color(p.ink.alpha(0.85))
                    .min_w(0.0)
                    .grow(1.0)
                    .wrap(),
            );

        let mut msgs = col().w_full().gap(8.0);
        for (speaker, body) in &comment.messages {
            msgs = msgs.child(
                col()
                    .w_full()
                    .gap(2.0)
                    .child(
                        text(speaker.clone())
                            .font(ui_font(11.0, 600.0))
                            .color(rule_color),
                    )
                    .child(
                        text(body.clone())
                            .font(ui_font(12.5, 400.0))
                            .color(p.ink)
                            .w_full()
                            .wrap(),
                    ),
            );
        }

        let mut card = col()
            .key(format!("margin-card-{idx}"))
            .w_full()
            .padding(14.0)
            .gap(10.0)
            .radius(12.0)
            .fill(p.card)
            .border(1.0, p.hairline)
            .shadow(4.0, 14.0, p.shadow.alpha(0.55))
            .child(quote_block)
            .child(msgs);

        if idx == 0 {
            let composer = row()
                .w_full()
                .gap(6.0)
                .px(8.0)
                .py(6.0)
                .radius(8.0)
                .fill(p.sidebar)
                .border(1.0, p.hairline)
                .center_y()
                .child(
                    text_input(&s.reply_draft, ui_font(12.5, 400.0))
                        .key("margin-reply")
                        .label("Reply to Matilde")
                        .placeholder("Reply to Matilde…", p.muted.alpha(0.75))
                        .single_line()
                        .grow(1.0)
                        .color(p.ink)
                        .caret(p.accent, p.accent.alpha(0.2))
                        .on_focus_change(|s: &mut State, focused, _tx| {
                            if focused {
                                s.sidebar_focused = false;
                            }
                        })
                        .on_edit(|s: &mut State| &mut s.reply_draft)
                        .on_input_key(|s: &mut State, ev, _tx| {
                            if ev.key == Key::Enter {
                                s.submit_reply();
                                return true;
                            }
                            false
                        }),
                )
                .child(
                    el().px(8.0)
                        .py(3.0)
                        .radius(6.0)
                        .fill(p.button_bg)
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut State| s.submit_reply())
                        .child(text("Send").font(ui_font(11.0, 500.0)).color(p.button_ink)),
                );
            card = card.child(composer);
        }

        cards = cards.child(card);
    }

    cards
}

fn command_matches(query: &str, label: &str) -> bool {
    query.is_empty() || label.to_lowercase().contains(query)
}

fn palette_command(
    key: String,
    label: String,
    hint: &str,
    accent: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .w_full()
        .px(12.0)
        .py(9.0)
        .radius(8.0)
        .justify_between()
        .center_y()
        .hover(p.ink.alpha(0.06))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            text(label)
                .font(ui_font(13.5, 500.0))
                .color(if accent { p.accent } else { p.ink }),
        )
        .child(
            text(hint.to_string())
                .font(ui_font(11.5, 400.0))
                .color(p.muted),
        )
}

fn palette_overlay(s: &State, p: Paper) -> El {
    let q = s.palette_query.text.to_lowercase();

    let mut results = col().w_full().gap(2.0);
    for (i, note) in s.notes.iter().enumerate() {
        let title_str = note.title.text.to_string();
        if !q.is_empty() && !title_str.to_lowercase().contains(&q) {
            continue;
        }
        results = results.child(
            row()
                .key(format!("pal-note-{}", note.id))
                .w_full()
                .px(12.0)
                .py(9.0)
                .radius(8.0)
                .justify_between()
                .center_y()
                .hover(p.ink.alpha(0.06))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.open_note(i))
                .child(text(title_str).font(ui_font(13.5, 500.0)).color(p.ink))
                .child(
                    text(note.edited.clone())
                        .font(ui_font(11.5, 400.0))
                        .color(p.muted),
                ),
        );
    }

    results = results
        .child(
            row()
                .key("pal-new")
                .w_full()
                .px(12.0)
                .py(9.0)
                .radius(8.0)
                .justify_between()
                .center_y()
                .hover(p.ink.alpha(0.06))
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State, tx: &mut Tx| s.create_note(tx))
                .child(text("New Note").font(ui_font(13.5, 500.0)).color(p.accent))
                .child(text("⌘N").font(ui_font(11.5, 500.0)).color(p.muted)),
        )
        .child(
            row()
                .key("pal-theme")
                .w_full()
                .px(12.0)
                .py(9.0)
                .radius(8.0)
                .justify_between()
                .center_y()
                .hover(p.ink.alpha(0.06))
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| {
                    s.theme_override = Some(!s.theme_override.unwrap_or(false));
                    s.palette_open = false;
                })
                .child(
                    text("Toggle Light / Dark Paper")
                        .font(ui_font(13.5, 500.0))
                        .color(p.ink),
                )
                .child(text("Paper").font(ui_font(11.5, 400.0)).color(p.muted)),
        );

    if command_matches(&q, "Branch Draft") {
        results = results.child(palette_command(
            "pal-branch".into(),
            "Branch Draft".into(),
            "Snapshot & duplicate",
            true,
            p,
            |s, _tx| {
                s.branch_active();
                s.palette_open = false;
            },
        ));
    }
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
        if command_matches(&q, &label) {
            let target = folder.clone();
            results = results.child(palette_command(
                format!("pal-move-{folder}"),
                label,
                "Move note",
                false,
                p,
                move |s, _tx| {
                    s.move_active_to_folder(&target);
                    s.palette_open = false;
                },
            ));
        }
    }
    if command_matches(&q, "Move to Trash") {
        results = results.child(palette_command(
            "pal-trash".into(),
            "Move to Trash".into(),
            "⌘⌫ in sidebar",
            false,
            p,
            |s, _tx| {
                s.trash_active();
                s.palette_open = false;
            },
        ));
    }
    let compare_label = if s.comparison.is_some() {
        "Close Comparison"
    } else {
        "Compare Draft"
    };
    if command_matches(&q, compare_label) {
        results = results.child(palette_command(
            "pal-compare-toggle".into(),
            compare_label.into(),
            "Side by side",
            false,
            p,
            |s, _tx| {
                s.toggle_comparison();
                s.palette_open = false;
            },
        ));
    }
    for (index, note) in s.notes.iter().enumerate() {
        if index == s.active {
            continue;
        }
        let label = format!("Compare with {}", note_title_label(&note.title.text));
        if command_matches(&q, &label) {
            results = results.child(palette_command(
                format!("pal-compare-{index}"),
                label,
                "Open side by side",
                false,
                p,
                move |s, _tx| {
                    s.open_comparison_for(index);
                    s.palette_open = false;
                },
            ));
        }
    }

    let panel = col()
        .key("palette-panel")
        .w(480.0)
        .padding(14.0)
        .gap(10.0)
        .radius(14.0)
        .fill(p.card.alpha(0.95))
        .backdrop_blur(18.0)
        .border(1.0, p.hairline)
        .shadow(20.0, 48.0, p.shadow)
        .transition(Transition::opacity())
        .child(
            text_input(&s.palette_query, ui_font(15.0, 400.0))
                .key("palette-input")
                .label("Jump to a note or command")
                .placeholder("Jump to a note or command…", p.muted.alpha(0.75))
                .single_line()
                .w_full()
                .px(10.0)
                .py(8.0)
                .radius(8.0)
                .fill(p.sidebar)
                .color(p.ink)
                .caret(p.accent, p.accent.alpha(0.2))
                .on_focus_change(|s: &mut State, focused, _tx| {
                    if focused {
                        s.sidebar_focused = false;
                    }
                })
                .on_edit(|s: &mut State| &mut s.palette_query),
        )
        .child(results);

    col()
        .key("palette-backdrop")
        .w_full()
        .h_full()
        .fill(Color::srgba_u8(20, 18, 15, 72))
        .items_center()
        .pt(120.0)
        .on_press(|s: &mut State| s.palette_open = false)
        .child(panel)
        .absolute(0.0, 0.0)
}

fn icon_pill(label: &str, p: Paper, on_press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el().px(9.0)
        .py(4.5)
        .radius(7.0)
        .hover(p.ink.alpha(0.07))
        .press_scale(0.96)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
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

fn init_state() -> State {
    if is_tooling_run() {
        State::default()
    } else {
        State::launch()
    }
}

fn flush_on_exit(s: &mut State, _tx: &mut Tx) {
    s.flush_active();
    s.close_comparison();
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

fn main() {
    rune::gpu::register_wgsl_compiler();
    let spec = AppSpec::<State> {
        init: init_state,
        scenes: &[
            ("home", |s| {
                *s = State::default();
                s.screen = Screen::Home;
                s.theme_override = Some(false);
            }),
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
            ("palette", |s| {
                *s = State::default();
                s.screen = Screen::Editor;
                s.palette_open = true;
                s.theme_override = Some(false);
            }),
            ("folders", |s| {
                *s = folders_scene();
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
        ],
        poll: Some(poll_state),
        ..AppSpec::new("Matilde (Rune)", (1240.0, 820.0), init_state, view)
    };

    App::new(spec)
        .titlebar(Titlebar::new(42.0).traffic_lights(16.0, 14.0))
        .on_close(flush_on_exit)
        .on_quit(flush_on_exit)
        .add_static_font_with(NEWSREADER_ROMAN, FontFace::new())
        .add_static_font_with(NEWSREADER_ITALIC, FontFace::new())
        .run();
}
