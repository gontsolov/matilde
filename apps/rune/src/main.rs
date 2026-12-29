//! Matilde — Rune desktop app.
//! Paper-first writing experience with fanned Home cards, smooth zero-bounce transitions,
//! live concealed-syntax Markdown editing, margin comments, and ⌘K command palette.

#![forbid(unsafe_code)]

mod editor_rules;
mod markdown;
mod model;
mod shaders;
mod theme;
mod workspace;

use rune::text::FontFace;
use rune::{
    App, AppSpec, Color, Cursor, Cx, El, Key, KeyEvent, ScrollFade, ScrollSpec, TextEdit, Titlebar,
    Transition, Tx, col, el, row, text, text_input,
};

use crate::editor_rules::handle_editor_key;
use crate::markdown::style_markdown;
use crate::model::{Note, Screen, State, note_title_label, poll_state, sidebar_goal_label};
use crate::theme::{
    BUTTON_MOTION, CARD_MOTION, NEWSREADER_ITALIC, NEWSREADER_ROMAN, Paper, SIDEBAR_MOTION, serif,
    ui_font,
};

fn handle_global_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('k') {
        s.palette_open = !s.palette_open;
        if s.palette_open {
            s.palette_query = TextEdit::new("");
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
            .key(format!("card-{}", note.id))
            .matched(format!("note-surface-{}", note.id))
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
            .child(card_content);

        fan = fan.child(card);
    }

    let fan_wrap = el().w_full().h(230.0).clip_y().child(fan.w_full());

    col()
        .key("home-screen")
        .w_full()
        .h_full()
        .child(shaders::paper_surface(
            "home-paper",
            p.bg,
            p.preset,
            false,
        ))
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
    let sidebar_w = if s.sidebar_open { 252.0 } else { 0.0 };
    let mut sidebar_list = col().w_full().gap(2.0).px(10.0);
    for folder in &s.folders {
        let is_root = folder.is_empty();
        sidebar_list = sidebar_list.child(
            text(if is_root {
                "NOTES".to_string()
            } else {
                folder.clone()
            })
            .font(ui_font(10.5, 600.0).tracking(if is_root { 0.8 } else { 0.2 }))
            .color(p.muted.alpha(0.8))
            .px(10.0)
            .pt(if is_root { 8.0 } else { 12.0 })
            .pb(6.0),
        );
        for (i, note) in s.notes.iter().enumerate() {
            if note.folder != *folder {
                continue;
            }
            sidebar_list = sidebar_list.child(sidebar_note_row(i, note, i == active_idx, p));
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
        }))
        .child(icon_pill("+", p, |s, tx| s.create_note(tx)));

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

    // Main paper surface (matched to the Home card for shared-element glide)
    let title_input = text_input(&active_note.title, serif(31.0, 600.0, 38.0))
        .key(format!("title-{}", active_note.id))
        .label("Title")
        .placeholder("Untitled", p.muted.alpha(0.5))
        .single_line()
        .w_full()
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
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
        .on_edit(move |s: &mut State| &mut s.notes[active_idx].body)
        .on_input_key(move |s: &mut State, ev, _tx| {
            handle_editor_key(&mut s.notes[active_idx].body, ev)
        });

    let writing_column = col()
        .w(640.0)
        .max_w(640.0)
        .pt(72.0)
        .pb(120.0)
        .gap(14.0)
        .child(title_input)
        .child(goal_row)
        .child(el().w_full().h(6.0))
        .child(body_input);

    let mut page_group = row()
        .w_full()
        .justify_center()
        .items_start()
        .px(36.0)
        .gap(36.0)
        .child(writing_column);

    if s.margin_open && !active_note.comments.is_empty() {
        page_group = page_group.child(margin_column(s, active_note, p));
    }

    let scroll_canvas = col()
        .key(format!("canvas-scroll-{}", active_note.id))
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::strength(30.0).blur(14.0))
        .child(page_group);

    let top_title = {
        let t = active_note.title.text.trim();
        if t.is_empty() {
            "Untitled".to_string()
        } else {
            t.to_string()
        }
    };

    let top_bar = row()
        .key("editor-top-bar")
        .w_full()
        .h(48.0)
        .pl(if s.sidebar_open { 16.0 } else { 86.0 })
        .pr(16.0)
        .center_y()
        .justify_between()
        .backdrop_blur(shaders::frosted_blur())
        .gradient(p.frost_fill, p.bg.alpha(0.0))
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
        .child(
            text(top_title)
                .font(serif(14.0, 500.0, 18.0))
                .color(p.muted),
        )
        .child(
            row()
                .gap(6.0)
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

    let paper_stage = el()
        .key(format!("paper-stage-{}", active_note.id))
        .matched(format!("note-surface-{}", active_note.id))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.bg)
        .motion(CARD_MOTION)
        .child(shaders::paper_surface(
            format!("editor-paper-{}", active_note.id),
            p.bg,
            p.preset,
            false,
        ))
        .child(scroll_canvas)
        .child(top_bar);

    row()
        .key("editor-screen")
        .w_full()
        .h_full()
        .child(sidebar)
        .child(paper_stage)
}

fn sidebar_note_row(index: usize, note: &Note, selected: bool, p: Paper) -> El {
    let title = note_title_label(&note.title.text);
    let subtitle = sidebar_goal_label(&note.goal.text);
    col()
        .key(format!("sb-note-{}", note.id))
        .w_full()
        .px(8.0)
        .py(8.0)
        .gap(4.0)
        .radius(8.0)
        .fill(if selected {
            p.ink.alpha(0.07)
        } else {
            Color::TRANSPARENT
        })
        .hover(p.ink.alpha(0.045))
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.open_note(index))
        .child(
            text(title)
                .font(ui_font(13.0, if selected { 600.0 } else { 500.0 }))
                .color(p.ink)
                .w_full()
                .truncate(),
        )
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

    let panel = col()
        .key("palette-panel")
        .w(480.0)
        .padding(14.0)
        .gap(10.0)
        .radius(14.0)
        .fill(p.frost_fill)
        .backdrop_blur(shaders::frosted_blur())
        .border_gradient(1.0, p.frost_border_top, p.frost_border_bottom)
        .box_shadow(shaders::inner_highlight(p.frost_highlight))
        .box_shadow(shaders::inner_depth(p.frost_depth))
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
                .fill(p.sidebar.alpha(0.72))
                .color(p.ink)
                .caret(p.accent, p.accent.alpha(0.2))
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
