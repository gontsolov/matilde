//! Minimal design system for Rune: shared spacing, radius and typography tokens plus the
//! reusable surfaces the app is built from (modal shells, popover menus, buttons, fields).
//!
//! Every floating list (top-bar popovers, slash menu, context menus) uses `popover_card` and
//! `menu_row`. Every modal is a [`Dialog`]: one backdrop, card, header, field, choice and footer
//! layout, so a new dialog only supplies its words and its content. Don't hand-build either.

use std::rc::Rc;

use rune::{
    Anim, Color, Cursor, Curve, Easing, El, Icon, KeyEvent, TextStyle, Transition, Tx, col, el, icon, row, text,
};

use crate::icons;
use crate::model::State;
use crate::theme::{BUTTON_MOTION, Paper, serif, ui_font};

// ---------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------

/// Spacing scale (points).
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_SM: f32 = 8.0;
pub const SPACE_MD: f32 = 12.0;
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

/// Dialog widths: compact for short forms and messages, wide for long text and lists.
pub const DIALOG_COMPACT: f32 = 440.0;
pub const DIALOG_WIDE: f32 = 540.0;

/// Height shared by dialog buttons, single-line fields and choice chips.
pub const CONTROL_HEIGHT: f32 = 34.0;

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
    ui_font(10.5, 600.0)
}

/// Label above a form field.
pub fn field_label_font() -> TextStyle {
    ui_font(11.5, 600.0)
}

/// Primary label in menus and rows.
pub fn menu_item_font() -> TextStyle {
    ui_font(12.5, 500.0)
}

/// Label of a dialog button.
pub fn button_font() -> TextStyle {
    ui_font(13.0, 500.0)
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
// Dialogs
// ---------------------------------------------------------------------------

type KeyHandler = fn(&mut State, &KeyEvent, &mut Tx) -> bool;

/// Warm shade behind a dialog or the command palette: clearly sets the page back while the
/// paper still reads as paper.
fn backdrop_dim(dark: bool) -> Color {
    if dark {
        Color::srgba_u8(0, 0, 0, 150)
    } else {
        Color::srgba_u8(46, 38, 28, 96)
    }
}

/// Full-window backdrop behind `panel`. The panel is the modal, not the backdrop: that is what
/// makes a click anywhere on the backdrop count as outside and run `close`. Escape closes too.
/// `top` pins the panel that far from the top edge; `None` centres it.
pub fn backdrop(
    key: &str,
    top: Option<f32>,
    dark: bool,
    panel: El,
    close: impl Fn(&mut State) + 'static,
) -> El {
    let mut shade = col()
        .key(format!("{key}-backdrop"))
        .w_full()
        .h_full()
        .fill(backdrop_dim(dark))
        .items_center()
        .transition(Transition::opacity())
        .transition_motion(
            Curve::tween(0.12, Easing::EASE_OUT),
            Curve::tween(0.08, Easing::EASE_OUT),
        );
    shade = match top {
        Some(top) => shade.pt(top),
        None => shade.justify_center(),
    };
    shade
        .child(panel.modal(true, close))
        .absolute(0.0, 0.0)
}

/// The one dialog layout: serif title with an optional quiet line under it, close button,
/// evenly spaced sections, an inline error and a right-aligned footer on solid paper.
pub struct Dialog {
    key: &'static str,
    width: f32,
    title: String,
    subtitle: Option<String>,
    closable: bool,
    sections: Vec<El>,
    error: Option<String>,
    footer: Option<El>,
    on_key: Option<KeyHandler>,
    top: Option<f32>,
    picture: Option<El>,
}

impl Dialog {
    pub fn new(key: &'static str, title: impl Into<String>) -> Self {
        Self {
            key,
            width: DIALOG_COMPACT,
            title: title.into(),
            subtitle: None,
            closable: true,
            sections: Vec::new(),
            error: None,
            footer: None,
            on_key: None,
            top: None,
            picture: None,
        }
    }

    /// An illustration above the title.
    pub fn picture(mut self, picture: El) -> Self {
        self.picture = Some(picture);
        self
    }

    pub fn wide(mut self) -> Self {
        self.width = DIALOG_WIDE;
        self
    }

    /// An explicit dialog width for a layout of its own.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Hide the close button while the dialog must not be dismissed.
    pub fn closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    pub fn section(mut self, section: El) -> Self {
        self.sections.push(section);
        self
    }

    pub fn error(mut self, error: Option<&str>) -> Self {
        self.error = error.map(str::to_string);
        self
    }

    /// Footer actions. `leading` sits on the left (a quiet or destructive extra), `trailing`
    /// on the right with the primary action last.
    pub fn footer(mut self, leading: Option<El>, trailing: Vec<El>) -> Self {
        let mut actions = row().w_full().center_y().gap(SPACE_SM);
        if let Some(leading) = leading {
            actions = actions.child(leading);
        }
        actions = actions.child(el().grow(1.0));
        for button in trailing {
            actions = actions.child(button);
        }
        self.footer = Some(actions);
        self
    }

    /// Pin the dialog this far from the top, so it keeps its place while its content changes.
    pub fn top(mut self, top: f32) -> Self {
        self.top = Some(top);
        self
    }

    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
        self
    }

    pub fn build(self, p: Paper, dark: bool, close: impl Fn(&mut State) + 'static) -> El {
        let close: Rc<dyn Fn(&mut State)> = Rc::new(close);
        let mut panel = col()
            .key(format!("{}-panel", self.key))
            .w(self.width)
            .radius(RADIUS_XL)
            .fill(p.card)
            .border(1.0, p.hairline)
            .shadow(1.0, 3.0, p.shadow.alpha(if dark { 0.25 } else { 0.08 }))
            .shadow(18.0, 56.0, p.shadow.alpha(if dark { 0.35 } else { 0.16 }))
            .padding(SPACE_XL)
            .gap(DIALOG_SECTION_GAP)
            .instant_entrances();
        // Only a title on the first line has to leave room for the close button.
        let beside_close = self.closable && self.picture.is_none();
        if let Some(picture) = self.picture {
            panel = panel.child(picture);
        }
        panel = panel.child(dialog_header(&self.title, self.subtitle.as_deref(), beside_close, p));
        for section in self.sections {
            panel = panel.child(section);
        }
        if let Some(error) = &self.error {
            panel = panel.child(error_line(error, p));
        }
        if let Some(footer) = self.footer {
            panel = panel.child(footer);
        }
        if self.closable {
            // Last, so it stays above a picture that follows the pointer.
            let close = close.clone();
            panel = panel.child(
                close_button(p, move |s: &mut State| close(s))
                    .absolute(self.width - SPACE_XL - CLOSE_BUTTON, SPACE_XL),
            );
        }
        if let Some(handler) = self.on_key {
            panel = panel.on_key_preview(handler);
        }
        backdrop(self.key, self.top, dark, panel, move |s: &mut State| close(s))
    }
}

/// Space between the header, sections and footer of a dialog.
const DIALOG_SECTION_GAP: f32 = 20.0;

const CLOSE_BUTTON: f32 = 28.0;

/// The x in the top right corner of every dialog, with or without a picture.
fn close_button(p: Paper, close: impl Fn(&mut State) + 'static) -> El {
    el()
        .key("dialog-close")
        .size(CLOSE_BUTTON, CLOSE_BUTTON)
        .center()
        .radius(RADIUS_MD)
        .hover(p.ink.alpha(0.07))
        .press_scale(0.94)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label("Close")
        .help("Close")
        .on_press(move |s: &mut State, _tx: &mut Tx| close(s))
        .child(icon(&icons::CLOSE, 15.0).color(p.muted))
}

fn dialog_header(title: &str, subtitle: Option<&str>, beside_close: bool, p: Paper) -> El {
    let mut top = row().w_full().h(CLOSE_BUTTON).center_y().child(
        text(title.to_string())
            .font(modal_title_font())
            .color(p.ink)
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if beside_close {
        top = top.pr(CLOSE_BUTTON + SPACE_MD);
    }
    let mut header = col().w_full().gap(6.0).child(top);
    if let Some(subtitle) = subtitle {
        header = header.child(paragraph(subtitle, p));
    }
    header
}

/// Quiet wrapped copy inside a dialog.
pub fn paragraph(copy: &str, p: Paper) -> El {
    text(copy.to_string())
        .font(modal_subtitle_font())
        .color(p.muted)
        .w_full()
        .wrap()
}

/// Small print under a field or at the end of a form.
pub fn caption(copy: &str, p: Paper) -> El {
    text(copy.to_string())
        .font(ui_font(11.5, 400.0))
        .color(p.muted)
        .w_full()
        .wrap()
}

// ---------------------------------------------------------------------------
// Popovers and menus
// ---------------------------------------------------------------------------

/// Motion for anything that floats over the page (menus, their click-away layer, the selection
/// pill): it is there in full the moment it opens, follows its anchor without gliding, and
/// leaves with one very short fade. Rune's default is a third-of-a-second fade on every nested
/// element, which reads as a menu stuck at half opacity.
pub fn floating(layer: El) -> El {
    layer
        .instant_entrances()
        .instant_changes()
        .transition(Transition::opacity())
        .transition_motion(Anim::INSTANT, Curve::tween(0.07, Easing::EASE_OUT))
}

/// The shadow every menu, dropdown and floating bar shares: a tight one that grounds the edge
/// and a soft one that lifts it off the page. Never put `clip_rounded` on the same element:
/// Rune clips an element's own shadow away with it.
pub fn menu_shadow(card: El, p: Paper) -> El {
    let (contact, soft) = p.menu_shadow;
    card.shadow(1.0, 3.0, p.shadow.alpha(contact))
        .shadow(8.0, 28.0, p.shadow.alpha(soft))
}

/// Solid paper card for a floating menu (top-bar popovers, context menus, slash menu): LG
/// corners, hairline border and the menu shadow.
pub fn popover_card(width: f32, p: Paper) -> El {
    menu_shadow(floating(col()), p)
        .w(width)
        .padding(POPOVER_INSET)
        .gap(1.0)
        .radius(RADIUS_LG)
        .fill(p.card)
        .border(1.0, p.ink.alpha(0.11))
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
            text(crate::platform::keys(hint).into_owned())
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
        s.session.menu_open = false;
        on_press(s, tx);
    })
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

/// Warm dark pill for the primary action in a dialog. Disabled buttons keep the shape but
/// drop the press handler and soften the fill.
pub fn primary_button(
    label: &str,
    enabled: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let mut button = el()
        .h(CONTROL_HEIGHT)
        .px(18.0)
        .center()
        .radius(RADIUS_PILL)
        .fill(if enabled {
            p.button_bg
        } else {
            p.button_bg.alpha(0.32)
        })
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .label(label)
        .child(
            text(label.to_string())
                .font(button_font())
                .color(if enabled {
                    p.button_ink
                } else {
                    p.button_ink.alpha(0.7)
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
        .h(CONTROL_HEIGHT)
        .px(14.0)
        .center()
        .radius(RADIUS_PILL)
        .hover(p.ink.alpha(0.07))
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label(label)
        .on_press(on_press)
        .child(text(label.to_string()).font(button_font()).color(p.muted))
}

/// Compact outlined button at the end of a settings row.
pub fn row_button(
    label: &str,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el()
        .h(28.0)
        .px(SPACE_MD)
        .center()
        .radius(RADIUS_MD)
        .fill(p.ink.alpha(0.055))
        .border(1.0, p.hairline)
        .hover(p.ink.alpha(0.10))
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label(label)
        .on_press(on_press)
        .child(text(label.to_string()).font(ui_font(12.5, 500.0)).color(p.ink))
}

/// Small inline text action beside a field label (Reset to default).
pub fn link_button(
    label: &str,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el()
        .px(6.0)
        .py(2.0)
        .radius(RADIUS_SM)
        .hover(p.ink.alpha(0.07))
        .cursor(Cursor::Pointer)
        .label(label)
        .on_press(on_press)
        .child(text(label.to_string()).font(ui_font(11.5, 500.0)).color(p.muted))
}

/// One selectable pill in a set of choices. The chosen one takes the primary button's fill.
pub fn choice_chip(
    label: &str,
    selected: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el()
        .key(format!("choice-{label}"))
        .h(30.0)
        .px(14.0)
        .center()
        .radius(RADIUS_PILL)
        .fill(if selected { p.button_bg } else { p.ink.alpha(0.055) })
        .hover(if selected { p.button_bg } else { p.ink.alpha(0.10) })
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .label(label)
        .on_press(on_press)
        .child(
            text(label.to_string())
                .font(ui_font(12.5, 500.0))
                .color(if selected { p.button_ink } else { p.ink.alpha(0.85) }),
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
        .border(1.0, p.hairline);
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
                .shadow(1.0, 2.0, p.shadow.alpha(0.10));
        }
        track = track.child(segment);
    }
    track
}

/// Tabs at the top of a dialog: plain labels, the open one on a soft tint. Lighter than
/// [`segmented_control`], which is for choosing a value.
pub fn tab_bar(
    titles: &[&str],
    selected: usize,
    p: Paper,
    on_select: impl Fn(&mut State, usize) + 'static,
) -> El {
    let on_select: Rc<dyn Fn(&mut State, usize)> = Rc::new(on_select);
    let mut bar = row().w_full().gap(SPACE_XS);
    for (index, title) in titles.iter().enumerate() {
        let choose = on_select.clone();
        let active = index == selected;
        bar = bar.child(
            el()
                .key(format!("tab-{index}"))
                .h(30.0)
                .px(SPACE_MD)
                .center()
                .radius(RADIUS_MD)
                .fill(p.ink.alpha(if active { 0.08 } else { 0.0 }))
                .hover(p.ink.alpha(if active { 0.08 } else { 0.05 }))
                .motion(BUTTON_MOTION)
                .cursor(Cursor::Pointer)
                .label(*title)
                .on_press(move |s: &mut State, _tx: &mut Tx| choose(s, index))
                .child(
                    text((*title).to_string())
                        .font(button_font())
                        .color(if active { p.ink } else { p.muted }),
                ),
        );
    }
    bar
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

/// Recessed paper box around a text input. The border warms to the accent on focus.
pub fn input_box(field: El, focused: bool, p: Paper) -> El {
    el()
        .w_full()
        .min_h(CONTROL_HEIGHT + 2.0)
        .px(SPACE_MD)
        .py(SPACE_SM)
        .radius(RADIUS_MD)
        .fill(p.sidebar)
        .border(
            if focused { 1.5 } else { 1.0 },
            if focused {
                p.accent.alpha(0.65)
            } else {
                p.ink.alpha(0.14)
            },
        )
        .child(field)
}

/// A labelled form field: label (with an optional small action on the right) above its box.
pub fn field(label: &str, action: Option<El>, input: El, focused: bool, p: Paper) -> El {
    let mut heading = row()
        .w_full()
        .h(18.0)
        .center_y()
        .child(field_label(label, p))
        .child(el().grow(1.0));
    if let Some(action) = action {
        heading = heading.child(action);
    }
    col()
        .w_full()
        .gap(6.0)
        .child(heading)
        .child(input_box(input, focused, p))
}

/// Shared look of the text inside a dialog field. Callers add key, label and edit handler.
pub fn style_input(input: El, p: Paper) -> El {
    input
        .w_full()
        .min_w(0.0)
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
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

/// The quiet outlined box a comment or reply is written in: the text, then one icon action.
pub fn composer_box(field: El, action: El, p: Paper) -> El {
    row()
        .w_full()
        .gap(6.0)
        .pl(11.0)
        .pr(SPACE_XS)
        .py(SPACE_XS)
        .items_end()
        .radius(RADIUS_LG)
        .fill(p.ink.alpha(0.045))
        .border(1.0, p.ink.alpha(0.08))
        .child(el().grow(1.0).min_w(0.0).py(4.5).child(field))
        .child(action)
}

/// The composer's icon action (send, done, stop). Faint while there is nothing to act on.
pub fn composer_action(
    glyph: &'static Icon,
    label: &str,
    enabled: bool,
    p: Paper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let button = el()
        .size(26.0, 26.0)
        .center()
        .radius(RADIUS_PILL)
        .label(label)
        .child(icon(glyph, 20.0).color(p.accent.alpha(if enabled { 1.0 } else { 0.35 })));
    if enabled {
        button.cursor(Cursor::Pointer).help(label).on_press(on_press)
    } else {
        button
    }
}
