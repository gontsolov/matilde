//! The page's outline: a few short lines at the left edge of the page, one for each heading, with
//! the part you are reading standing out. Resting the pointer on them opens the headings
//! themselves, and pressing one glides the page there.

use std::rc::Rc;

use rune::{
    Anim, Color, Cursor, Curve, Cx, Easing, El, ScrollPos, ScrollSource, ScrollSpec, Spring,
    TextHighlight, Tx, col, el, row, text,
};

use crate::gaps::{self, Gap};
use crate::markdown::Heading;
use crate::model::State;
use crate::theme::{Paper, serif, ui_font};
use crate::ui;

/// Where the lines start: inside the page's left margin, so they never reach the writing.
const LEFT: f32 = 6.0;
const INSET: f32 = 10.0;
const RAIL_WIDTH: f32 = 44.0;
const CARD_WIDTH: f32 = 248.0;
/// The distance between two lines, and the height of a heading once they are open.
const PITCH: f32 = 9.0;
const ROW_HEIGHT: f32 = 27.0;
const PADDING: f32 = 7.0;
const INDENT: f32 = 13.0;
/// Space between a pressed or hovered heading and the edge of the card.
const ROW_INSET: f32 = 5.0;
/// Where a heading lands when it is chosen: clear of the top bar.
const LANDING: f32 = 78.0;
/// A heading counts as reached a little below where it lands.
const READING: f32 = LANDING + 44.0;
/// How long the pointer rests on the lines before they open.
const INTENT: f32 = 0.04;
/// The card opens with a little give, and closes without any.
const OPENING: Spring = Spring::new(0.24, 0.16);
const CLOSING: Spring = Spring::new(0.20, 0.0);
/// Too little height for the lines to help.
const MIN_STAGE: f32 = 300.0;

#[derive(Default)]
pub struct OutlineState {
    /// The pointer is on the lines, so the headings show.
    pub open: bool,
    /// Offset, furthest offset and height of the page's scroll area, as last reported.
    scroll: [f32; 3],
    /// A chosen heading stays the current one until you scroll yourself, even when the page is
    /// too short to bring it all the way up.
    chosen: Option<(String, usize)>,
}

fn marker_key(field: &str, index: usize) -> String {
    format!("outline-mark-{field}-{index}")
}

/// Invisible, keyed ranges over the headings, for knowing where each one is on the page.
pub fn marker_highlights<'a>(
    field: &'a str,
    headings: &'a [Heading],
) -> impl Iterator<Item = TextHighlight> + 'a {
    headings.iter().enumerate().map(move |(index, heading)| {
        TextHighlight::new(heading.range.clone(), Color::TRANSPARENT)
            .pad(0.0)
            .key(marker_key(field, index))
    })
}

/// How far down the page each heading starts.
pub fn tops(field: &str, headings: &[Heading], page: &str, cx: &Cx<State>) -> Rc<[f32]> {
    let origin = cx.layout(page).map(|rect| rect[1]);
    headings
        .iter()
        .enumerate()
        .map(|(index, _)| {
            origin
                .zip(cx.layout(&marker_key(field, index)))
                .map_or(f32::INFINITY, |(origin, rect)| rect[1] - origin)
        })
        .collect()
}

/// The heading whose part is being read. Near the end of the note the reading line moves down the
/// window, so the last headings are reached even when nothing follows them.
fn reading(tops: &[f32], [offset, max, height]: [f32; 3]) -> Option<usize> {
    let span = max.min(height);
    let ending = if span > 1.0 { (1.0 - (max - offset) / span).clamp(0.0, 1.0) } else { 0.0 };
    let line = offset + READING + ending * (height - READING - 60.0).max(0.0);
    tops.iter().rposition(|top| *top <= line)
}

fn current(outline: &OutlineState, note: &str, tops: &[f32]) -> Option<usize> {
    match &outline.chosen {
        Some((chosen_in, index)) if chosen_in == note && *index < tops.len() => Some(*index),
        _ => reading(tops, outline.scroll),
    }
}

/// Offset, furthest offset and height of the page's scroll area, as last reported.
pub fn page_scroll(s: &State) -> [f32; 3] {
    s.outline.scroll
}

/// Follow the page's scroll. True when another heading became the current one.
pub fn scrolled(s: &mut State, note: &str, tops: &[f32], at: &ScrollPos) -> bool {
    let before = current(&s.outline, note, tops);
    if matches!(at.source, ScrollSource::Direct | ScrollSource::Momentum) {
        s.outline.chosen = None;
    }
    s.outline.scroll = [at.offset[1], at.max[1], at.viewport[1]];
    current(&s.outline, note, tops) != before
}

fn glide(open: bool) -> Anim {
    // Passing over the lines on the way to the sidebar doesn't open them.
    let mut anim = Anim::from(if open { OPENING } else { CLOSING });
    anim.delay = if open { INTENT } else { 0.0 };
    anim
}

/// The lines and the headings trade places without being on top of each other: whichever leaves
/// is gone before the other shows.
fn trade(open: bool, showing: bool) -> Anim {
    let mut anim = Anim::new(Curve::tween(if showing { 0.12 } else { 0.05 }, Easing::EASE_OUT));
    anim.delay = if open { INTENT } else { 0.0 } + if showing { 0.04 } else { 0.0 };
    anim
}

/// What a line of the outline stands for: a heading, or a placeholder still to be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Heading(usize),
    Gap(usize),
}

/// Headings and placeholders in the order they are read.
fn stops(headings: &[Heading], gaps: &[Gap]) -> Vec<Stop> {
    let mut all: Vec<(usize, Stop)> = headings
        .iter()
        .enumerate()
        .map(|(index, heading)| (heading.range.start, Stop::Heading(index)))
        .chain(gaps.iter().enumerate().map(|(index, gap)| (gap.range.start, Stop::Gap(index))))
        .collect();
    all.sort_by_key(|(at, _)| *at);
    all.into_iter().map(|(_, stop)| stop).collect()
}

/// The lines, centred on the page's height. None for a note with fewer than two headings and no
/// placeholder.
#[allow(clippy::too_many_arguments)]
pub fn rail(
    s: &State,
    cx: &Cx<State>,
    note: &str,
    stage: &str,
    canvas: &str,
    headings: &[Heading],
    tops: &Rc<[f32]>,
    body: &str,
    gaps: &[Gap],
    p: Paper,
) -> Option<El> {
    let height = cx.layout(stage).map_or(800.0, |rect| rect[3]);
    if (headings.len() < 2 && gaps.is_empty()) || height < MIN_STAGE {
        return None;
    }
    let open = s.outline.open;
    let anim = glide(open);
    let now = current(&s.outline, note, tops);
    let top_level = headings.iter().map(|heading| heading.level).min().unwrap_or(1);
    let stops = stops(headings, gaps);
    let pitch = PITCH.min(height * 0.6 / stops.len() as f32);
    let tallest = height - 140.0;
    let overflows = stops.len() as f32 * ROW_HEIGHT + PADDING * 2.0 > tallest;

    let mut list = col().key("outline-list").w_full().px(ROW_INSET).py(PADDING);
    let mut depth_here = 0.0;
    for stop in stops {
        let index = match stop {
            Stop::Heading(index) => index,
            Stop::Gap(index) => {
                let words = body.get(gaps[index].hint.clone()).unwrap_or_default().trim();
                list = list.child(gap_row(index, words, depth_here, pitch, open, anim, p));
                continue;
            }
        };
        let heading = &headings[index];
        let title = gaps::without_brackets(&heading.title);
        let depth = (heading.level - top_level).min(3) as f32;
        depth_here = depth;
        let here = now == Some(index);
        let length = [18.0, 12.0, 8.0, 6.0][depth as usize] + if here { 6.0 } else { 0.0 };
        let line = el()
            .key(format!("outline-line-{index}"))
            .h(1.5)
            .radius(0.75)
            .fill(if here { p.ink.alpha(0.68) } else { p.muted.alpha(0.26) })
            .animated_width(length, Curve::tween(0.22, Easing::EASE_IN_OUT))
            .opacity(if open { 0.0 } else { 1.0 })
            .opacity_motion(trade(open, !open));
        let name = text(title.clone())
            .font(ui_font(12.5, if here { 600.0 } else { 450.0 }))
            .color(if here { p.ink } else { p.muted })
            .truncate()
            .w(CARD_WIDTH - INSET * 2.0 - depth * INDENT)
            .key(format!("outline-name-{index}"))
            .opacity(if open { 1.0 } else { 0.0 })
            .opacity_motion(trade(open, open))
            .absolute(INSET - ROW_INSET + depth * INDENT, (ROW_HEIGHT - 17.0) / 2.0);
        let note = note.to_string();
        let canvas = canvas.to_string();
        let tops = tops.clone();
        list = list.child(
            row()
                .key(format!("outline-row-{index}"))
                .w_full()
                .animated_height(if open { ROW_HEIGHT } else { pitch }, anim)
                .px(INSET - ROW_INSET)
                .center_y()
                .radius(ui::RADIUS_SM)
                .hover(if open { p.ink.alpha(0.05) } else { Color::TRANSPARENT })
                .cursor(Cursor::Pointer)
                .role("link")
                .label(title)
                // Finding your way leaves the caret in the writing.
                .preserve_focus_on_press(true)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let Some(top) = tops.get(index).filter(|top| top.is_finite()) else { return };
                    s.outline.chosen = Some((note.clone(), index));
                    tx.animated();
                    tx.scroll_to(canvas.clone(), 0.0, (top - LANDING).max(0.0));
                })
                .child(line)
                .child(name),
        );
    }
    let mut window = col().w_full().max_h(tallest).clip_rounded(ui::RADIUS_LG);
    if open && overflows {
        window = window.key("outline-window").scroll(ScrollSpec::default());
    } else {
        window = window.key("outline-window");
    }

    let card = ui::menu_shadow(el(), p)
        .key("outline-card")
        .w_full()
        .h_full()
        .absolute(0.0, 0.0)
        .radius(ui::RADIUS_LG)
        .fill(p.card)
        .border(1.0, p.ink.alpha(0.10))
        .opacity(if open { 1.0 } else { 0.0 })
        .opacity_motion(anim);

    Some(
        col()
            .key("outline-layer")
            .h_full()
            .justify_center()
            .absolute(LEFT, 0.0)
            .child(
                el()
                    .key("outline-rail")
                    .role("navigation")
                    .label("Headings")
                    .animated_width(if open { CARD_WIDTH } else { RAIL_WIDTH }, anim)
                    .on_hover_change(move |s: &mut State, inside, tx: &mut Tx| {
                        s.outline.open = inside;
                        tx.animated();
                        if let (true, true, Some(now)) = (inside, overflows, now) {
                            tx.scroll_center_in("outline-window", format!("outline-row-{now}"));
                        }
                    })
                    .child(card)
                    .child(window.child(list)),
            ),
    )
}

/// A placeholder in the outline: a pencil dot, opening to its words. Pressing it takes it, so the
/// next key writes there.
fn gap_row(index: usize, words: &str, depth: f32, pitch: f32, open: bool, anim: Anim, p: Paper) -> El {
    let empty = words.is_empty();
    let words = if empty { gaps::EMPTY } else { words }.to_string();
    let dot = el()
        .key(format!("outline-gap-dot-{index}"))
        .size(4.0, 4.0)
        .radius(2.0)
        .fill(p.accent.alpha(0.72))
        .opacity(if open { 0.0 } else { 1.0 })
        .opacity_motion(trade(open, !open));
    let name = text(words.clone())
        .font(serif(14.0, 400.0, 18.0).italic())
        .color(if empty { p.muted } else { p.accent })
        .truncate()
        .w(CARD_WIDTH - INSET * 2.0 - depth * INDENT)
        .key(format!("outline-gap-name-{index}"))
        .opacity(if open { 1.0 } else { 0.0 })
        .opacity_motion(trade(open, open))
        .absolute(INSET - ROW_INSET + depth * INDENT, (ROW_HEIGHT - 18.0) / 2.0);
    row()
        .key(format!("outline-gap-{index}"))
        .w_full()
        .animated_height(if open { ROW_HEIGHT } else { pitch }, anim)
        .px(INSET - ROW_INSET)
        .center_y()
        .radius(ui::RADIUS_SM)
        .hover(if open { p.ink.alpha(0.05) } else { Color::TRANSPARENT })
        .cursor(Cursor::Pointer)
        .role("link")
        .label(format!("Placeholder: {words}"))
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut State, tx: &mut Tx| gaps::take(s, index, tx))
        .child(dot)
        .child(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_stand_between_the_headings_around_them() {
        let body = "# One\n\n[TK a]\n\n## Two\n\nWords.\n\n[TK]";
        let heading = |at: usize, end: usize| Heading { range: at..end, title: String::new(), level: 1 };
        let two = body.find("## Two").unwrap();
        let found = stops(&[heading(0, 5), heading(two, two + 6)], &gaps::gaps_in(body));
        assert_eq!(found, [Stop::Heading(0), Stop::Gap(0), Stop::Heading(1), Stop::Gap(1)]);
    }

    #[test]
    fn the_current_heading_follows_the_scroll_to_the_very_end() {
        let tops = [200.0, 900.0, 1500.0, 1580.0];
        let at = |offset| reading(&tops, [offset, 1000.0, 800.0]);
        assert_eq!(at(0.0), None);
        assert_eq!(at(100.0), Some(0));
        assert_eq!(at(1000.0), Some(3));
        let mut last = None;
        for offset in 0..=1000 {
            let now = at(offset as f32);
            assert!(now >= last);
            last = now;
        }
        // A note that fits its window is read from the top.
        assert_eq!(reading(&[100.0, 300.0], [0.0, 0.0, 800.0]), Some(0));
        assert_eq!(reading(&[], [0.0, 0.0, 800.0]), None);
    }
}
