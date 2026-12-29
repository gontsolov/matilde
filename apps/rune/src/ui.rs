//! Minimal design system for Rune: shared spacing, radius and typography tokens plus the
//! reusable surfaces the app is built from (modal shells, popover menus, buttons, fields).
//!
//! Every floating list (top-bar popovers and the slash menu) and every modal (feedback)
//! draws from these primitives so spacing, fonts, borders and highlights stay identical.

use std::rc::Rc;

use rune::{Color, Cursor, El, TextStyle, Tx, col, el, icon, row, text};

use crate::icons;
use crate::model::State;
use crate::shaders;
use crate::theme::{BUTTON_MOTION, Paper, serif, ui_font};

// ---------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------

/// Spacing scale (points).
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_SM: f32 = 8.0;
pub const SPACE_MD: f32 = 12.0;
pub const SPACE_LG: f32 = 16.0;
pub const SPACE_XL: f32 = 24.0;

/// Corner radii (points).
pub const RADIUS_SM: f32 = 6.0;
pub const RADIUS_MD: f32 = 8.0;
pub const RADIUS_LG: f32 = 10.0;
pub const RADIUS_XL: f32 = 14.0;
pub const RADIUS_PILL: f32 = 999.0;

/// Inset between a popover's border and its rows, and the height of a compact menu row.
pub const POPOVER_INSET: f32 = 5.0;
pub const MENU_ROW_HEIGHT: f32 = 28.0;
pub const MENU_HEADER_HEIGHT: f32 = 22.0;

// ---------------------------------------------------------------------------
// Typography
// ---------------------------------------------------------------------------

/// Title of a modal dialog.
pub fn modal_title_font() -> TextStyle {
    serif(22.0, 600.0, 28.0)
}

/// Quiet supporting line under a modal title.
pub fn modal_subtitle_font() -> TextStyle {
    ui_font(13.0, 400.0)
}

/// Small muted header above a group of menu rows.
pub fn section_header_font() -> TextStyle {
    ui_font(10.5, 600.0).tracking(0.5)
}

/// Label above a form field.
pub fn field_label_font() -> TextStyle {
    ui_font(11.5, 600.0)
}

/// Primary label in menus and rows.
pub fn menu_item_font() -> TextStyle {
    ui_font(12.5, 500.0)
}

/// Body copy in inputs and dialog content.
pub fn body_font() -> TextStyle {
    ui_font(13.0, 400.0)
}

/// Secondary hint or shortcut.
pub fn subtle_hint_font() -> TextStyle {
    ui_font(11.0, 400.0)
}

// ---------------------------------------------------------------------------
// Modals
// ---------------------------------------------------------------------------

fn backdrop_dim(dark: bool) -> Color {
    if dark {
        Color::srgba_u8(0, 0, 0, 40)
    } else {
        Color::srgba_u8(56, 36, 18, 28)
    }
}

/// Full-window modal backdrop: dims the paper, traps focus, closes on Escape or a click
/// outside the dialog, and centres `content`.
pub fn modal_shell(
    key: &str,
    dark: bool,
    content: El,
    close: impl Fn(&mut State) + 'static,
) -> El {
    col()
        .key(key)
        .w_full()
        .h_full()
        .fill(backdrop_dim(dark))
        .items_center()
        .justify_center()
        .modal(true, close)
        .child(content)
        .absolute(0.0, 0.0)
}

/// Frosted paper dialog card: rounded XL corners, warm translucent fill, lit top rim and a
/// soft two-layer shadow.
pub fn modal_card(width: f32, p: Paper) -> El {
    col()
        .w(width)
        .radius(RADIUS_XL)
        .fill(p.frost_fill)
        .backdrop_blur(shaders::frosted_blur())
        .border_gradient(1.0, p.frost_border_top, p.frost_border_bottom)
        .box_shadow(shaders::inner_highlight(p.frost_highlight))
        .box_shadow(shaders::inner_depth(p.frost_depth))
        .shadow(1.0, 3.0, p.shadow.alpha(0.22))
        .shadow(12.0, 44.0, p.shadow.alpha(0.28))
        .clip_rounded(RADIUS_XL)
        .padding(SPACE_XL)
        .gap(SPACE_LG)
}

/// Modal heading: serif title, optional subtitle and a quiet close button on the right.
pub fn modal_header(
    title: &str,
    subtitle: Option<&str>,
    p: Paper,
    on_close: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let mut heading = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(SPACE_XS)
        .child(text(title.to_string()).font(modal_title_font()).color(p.ink));
    if let Some(subtitle) = subtitle {
        heading = heading.child(
            text(subtitle.to_string())
                .font(modal_subtitle_font())
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    }
    row()
        .w_full()
        .items_start()
        .gap(SPACE_MD)
        .child(heading)
        .child(
            el()
                .size(28.0, 28.0)
                .center()
                .radius(7.0)
                .hover(p.ink.alpha(0.07))
                .press_scale(0.94)
                .motion(BUTTON_MOTION)
                .cursor(Cursor::Pointer)
                .label("Close")
                .help("Close")
                .on_press(on_close)
                .child(icon(&icons::CLOSE, 15.0).color(p.muted)),
        )
}

// ---------------------------------------------------------------------------
// Popovers and menus
// ---------------------------------------------------------------------------

/// Frosted paper card for a floating menu (top-bar popovers, slash menu): rounded LG corners,
/// warm translucent fill, hairline border and a soft two-layer shadow.
pub fn popover_card(width: f32, p: Paper) -> El {
    col()
        .w(width)
        .padding(POPOVER_INSET)
        .gap(1.0)
        .radius(RADIUS_LG)
        .fill(p.frost_fill)
        .backdrop_blur(shaders::frosted_blur())
        .border(1.0, p.hairline)
        .shadow(8.0, 22.0, p.shadow.alpha(0.55))
        .clip_rounded(RADIUS_LG)
}

/// Small muted section header inside a menu.
pub fn menu_section_header(label: &str, p: Paper) -> El {
    row()
        .w_full()
        .h(MENU_HEADER_HEIGHT)
        .pl(10.0)
        .pb(3.0)
        .items_end()
        .child(
            text(label.to_string())
                .font(section_header_font())
                .color(p.muted),
        )
}

/// Hairline between groups of menu rows.
pub fn menu_divider(p: Paper) -> El {
    el().w_full().h(1.0).my(3.0).fill(p.hairline)
}

/// The shared row chrome for popover and slash-menu rows: optional leading glyph, primary
/// label, optional trailing hint and a quiet selection/hover highlight.
pub fn menu_row_base(
    leading: Option<El>,
    label: &str,
    hint: &str,
    destructive: bool,
    selected: bool,
    p: Paper,
) -> El {
    let mut label_row = row().grow(1.0).min_w(0.0).center_y().gap(SPACE_SM);
    if let Some(leading) = leading {
        label_row = label_row.child(leading);
    }
    label_row = label_row.child(
        text(label.to_string())
            .font(menu_item_font())
            .color(if destructive { p.accent } else { p.ink })
            .truncate(),
    );
    let mut item = row()
        .w_full()
        .px(10.0)
        .py(6.5)
        .radius(RADIUS_SM)
        .center_y()
        .justify_between()
        .gap(SPACE_MD)
        .fill(if selected {
            p.ink.alpha(0.06)
        } else {
            Color::TRANSPARENT
        })
        .hover(p.ink.alpha(0.06))
        .cursor(Cursor::Pointer)
        .child(label_row);
    if !hint.is_empty() {
        item = item.child(
            text(hint.to_string())
                .font(subtle_hint_font())
                .color(p.muted.alpha(0.75)),
        );
    }
    item
}

/// A top-bar menu row: label on the left, optional shortcut/hint on the right. Pressing it
/// dismisses the open top-bar menus and runs `on_press`.
pub fn menu_row(
    label: &str,
    hint: &str,
    destructive: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    menu_row_base(None, label, hint, destructive, false, p).on_press(move |s: &mut State, tx: &mut Tx| {
        s.assist_menu_open = false;
        s.more_menu_open = false;
        on_press(s, tx);
    })
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

/// Warm dark pill button for the primary action in a dialog. Disabled buttons keep the
/// shape but drop the press handler and soften the fill.
pub fn primary_button(
    label: &str,
    enabled: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let mut button = el()
        .px(16.0)
        .py(7.0)
        .radius(RADIUS_PILL)
        .fill(if enabled {
            p.button_bg
        } else {
            p.button_bg.alpha(0.32)
        })
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .label(label)
        .help(label)
        .child(
            text(label.to_string())
                .font(ui_font(12.5, 500.0))
                .color(if enabled {
                    p.button_ink
                } else {
                    p.button_ink.alpha(0.55)
                }),
        );
    if enabled {
        button = button
            .hover(p.button_bg.alpha(0.88))
            .cursor(Cursor::Pointer)
            .on_press(on_press);
    }
    button
}

/// Quiet text button (Cancel, secondary actions).
pub fn ghost_button(
    label: &str,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el()
        .px(10.0)
        .py(6.0)
        .radius(RADIUS_MD)
        .hover(p.ink.alpha(0.07))
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label(label)
        .help(label)
        .on_press(on_press)
        .child(
            text(label.to_string())
                .font(ui_font(12.5, 500.0))
                .color(p.muted),
        )
}

/// Clean segmented track control (for example Bug | Idea | Something else). The active
/// segment sits on a raised paper pill.
pub fn segmented_control(
    options: &[&str],
    selected: usize,
    p: Paper,
    on_select: impl Fn(&mut State, usize) + 'static,
) -> El {
    let on_select: Rc<dyn Fn(&mut State, usize)> = Rc::new(on_select);
    let mut track = row()
        .w_full()
        .padding(3.0)
        .gap(2.0)
        .radius(RADIUS_LG)
        .fill(p.ink.alpha(0.055))
        .border(1.0, p.hairline.alpha(0.6));
    for (index, label) in options.iter().enumerate() {
        let choose = on_select.clone();
        let is_selected = index == selected;
        let mut segment = el()
            .key(format!("segment-{index}"))
            .grow(1.0)
            .h(28.0)
            .center()
            .radius(RADIUS_MD)
            .hover(p.ink.alpha(0.04))
            .press_scale(0.98)
            .motion(BUTTON_MOTION)
            .cursor(Cursor::Pointer)
            .label(*label)
            .help(*label)
            .on_press(move |s: &mut State, _tx: &mut Tx| choose(s, index))
            .child(
                text((*label).to_string())
                    .font(ui_font(12.5, if is_selected { 600.0 } else { 500.0 }))
                    .color(if is_selected { p.ink } else { p.muted }),
            );
        if is_selected {
            segment = segment
                .fill(p.card)
                .border(1.0, p.hairline)
                .shadow(1.0, 2.0, p.shadow.alpha(0.45));
        }
        track = track.child(segment);
    }
    track
}

// ---------------------------------------------------------------------------
// Form controls
// ---------------------------------------------------------------------------

/// Field label above an input.
pub fn field_label(label: &str, p: Paper) -> El {
    text(label.to_string())
        .font(field_label_font())
        .color(p.muted)
}

/// Warm hairline box around a text input. The border turns to the warm brown accent while
/// the field has focus.
pub fn input_box(field: El, focused: bool, p: Paper) -> El {
    el()
        .w_full()
        .px(SPACE_MD)
        .py(SPACE_SM)
        .radius(RADIUS_MD)
        .fill(p.sidebar)
        .border(
            if focused { 2.0 } else { 1.0 },
            if focused {
                p.accent
            } else {
                p.muted.alpha(0.25)
            },
        )
        .child(field)
}

/// A quiet inline error line with an alert glyph.
pub fn error_line(message: &str, p: Paper) -> El {
    row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(icon(&icons::ALERT_CIRCLE, 14.0).color(p.accent))
        .child(
            text(message.to_string())
                .font(ui_font(12.0, 400.0))
                .color(p.accent)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}
