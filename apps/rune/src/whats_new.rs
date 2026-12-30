//! WHAT'S NEW: the friendly changelog (changelog/*.md at the repo root), embedded at build
//! time by build.rs so it works offline. Mirrors Changelog.swift and the Mac app's What's New
//! window: releases as notes in a sidebar, newest first, and the selected one on paper in
//! Newsreader with Matilde's one-liner beneath. It never opens by itself.

use std::collections::HashMap;
use std::sync::LazyLock;

use rune::{Color, Cursor, El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};

use crate::icons;
use crate::model::State;
use crate::theme::{Paper, serif, ui_font};
use crate::ui;

mod generated {
    include!(concat!(env!("OUT_DIR"), "/changelog_entries.rs"));
}

/// A dialog wider than the shared wide default so the release list and the page can sit side by
/// side, as they do in the Mac app's What's New window.
const DIALOG_WIDTH: f32 = 760.0;
const LIST_WIDTH: f32 = 196.0;
const PANE_HEIGHT: f32 = 400.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph(String),
    Bullets(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub version: String,
    pub covers: Option<String>,
    /// (year, month, day), UTC, like the website.
    pub date: (i32, u32, u32),
    pub title: String,
    pub matilde: Option<String>,
    pub blocks: Vec<Block>,
}

impl Entry {
    /// "0.3.3", or "0.1.0 to 0.1.3" for an entry covering several small releases.
    pub fn version_label(&self) -> String {
        self.covers.clone().unwrap_or_else(|| self.version.clone())
    }

    /// "Version 0.3.3" or "Versions 0.1.0 to 0.1.3".
    pub fn version_title(&self) -> String {
        match &self.covers {
            Some(covers) => format!("Versions {covers}"),
            None => format!("Version {}", self.version),
        }
    }
}

/// Per-window What's New dialog state: whether it is open and which release is selected.
#[derive(Default)]
pub struct WhatsNewState {
    pub open: bool,
    pub selected: usize,
}

impl WhatsNewState {
    pub fn open(&mut self) {
        self.selected = 0;
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// Index into bundled() of the selected release, clamped to the entries present.
    pub fn selected_index(&self) -> usize {
        let count = bundled().len();
        if count == 0 {
            0
        } else {
            self.selected.min(count - 1)
        }
    }

    fn select(&mut self, index: usize) {
        if index < bundled().len() {
            self.selected = index;
        }
    }

    fn move_selection(&mut self, step: isize) {
        let count = bundled().len();
        if count == 0 {
            return;
        }
        let current = self.selected.min(count - 1) as isize;
        self.selected = (current + step).clamp(0, count as isize - 1) as usize;
    }
}

/// Every bundled entry, newest first. Entries that do not parse, or whose version does not
/// match the file name, are skipped, exactly as Changelog.load does.
pub fn bundled() -> &'static [Entry] {
    static ENTRIES: LazyLock<Vec<Entry>> = LazyLock::new(|| {
        let mut entries: Vec<Entry> = generated::BUNDLED
            .iter()
            .filter_map(|(stem, text)| {
                let entry = parse(text)?;
                (entry.version == *stem).then_some(entry)
            })
            .collect();
        entries.sort_by(|a, b| version_key(&b.version).cmp(&version_key(&a.version)));
        entries
    });
    &ENTRIES
}

// ---------------------------------------------------------------------------
// Parsing (the same rules as Changelog.swift and apps/macos/scripts/changelog.py)
// ---------------------------------------------------------------------------

/// Front matter (simple key: value lines) and the Markdown body.
pub fn parse(text: &str) -> Option<Entry> {
    let normalized = text.replace("\r\n", "\n");
    let mut lines = normalized.split('\n');
    if lines.next()? != "---" {
        return None;
    }
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut body_lines: Vec<&str> = Vec::new();
    let mut in_body = false;
    for line in lines {
        if in_body {
            body_lines.push(line);
            continue;
        }
        if line == "---" {
            in_body = true;
            continue;
        }
        let (key, value) = line.split_once(':')?;
        let key = key.trim_matches([' ', '\t']);
        if key.is_empty() {
            return None;
        }
        fields.insert(key.to_string(), value.trim_matches([' ', '\t']).to_string());
    }
    if !in_body {
        return None;
    }
    let version = fields.get("version")?.clone();
    parse_version(&version)?;
    let date = parse_date(fields.get("date")?)?;
    let title = fields.get("title")?.clone();
    if title.is_empty() {
        return None;
    }
    let blocks = parse_blocks(&body_lines.join("\n"));
    if blocks.is_empty() {
        return None;
    }
    Some(Entry {
        version,
        covers: non_empty(fields.get("covers")),
        date,
        title,
        matilde: non_empty(fields.get("matilde")),
        blocks,
    })
}

fn non_empty(value: Option<&String>) -> Option<String> {
    value.filter(|value| !value.is_empty()).cloned()
}

/// Paragraphs and bullet lists. A line starting with "- " is a bullet; any other line continues
/// the bullet or paragraph above it; a blank line ends both.
fn parse_blocks(body: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut open = false;
    for raw in body.split('\n') {
        let line = raw.trim_matches([' ', '\t']);
        if line.is_empty() {
            open = false;
            continue;
        }
        if let Some(item) = line.strip_prefix("- ") {
            let item = item.trim_matches([' ', '\t']).to_string();
            if open {
                if let Some(Block::Bullets(items)) = blocks.last_mut() {
                    items.push(item);
                    continue;
                }
            }
            blocks.push(Block::Bullets(vec![item]));
        } else if open {
            match blocks.last_mut() {
                Some(Block::Paragraph(value)) => {
                    value.push(' ');
                    value.push_str(line);
                }
                Some(Block::Bullets(items)) => {
                    if let Some(last) = items.last_mut() {
                        last.push(' ');
                        last.push_str(line);
                    }
                }
                None => blocks.push(Block::Paragraph(line.to_string())),
            }
        } else {
            blocks.push(Block::Paragraph(line.to_string()));
        }
        open = true;
    }
    blocks
}

/// (major, minor, patch) for "0.3.3"; None for anything else.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut numbers = [0u32; 3];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        numbers[index] = part.parse().ok()?;
    }
    Some((numbers[0], numbers[1], numbers[2]))
}

fn version_key(text: &str) -> (u32, u32, u32) {
    parse_version(text).unwrap_or((0, 0, 0))
}

fn parse_date(text: &str) -> Option<(i32, u32, u32)> {
    if text.len() != 10 {
        return None;
    }
    let mut parts = text.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    chrono::NaiveDate::from_ymd_opt(year, month, day)?;
    Some((year, month, day))
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];
const SHORT_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "22 November 2026", like the website, for the release day whatever the time zone.
pub fn date_text(date: (i32, u32, u32)) -> String {
    let (year, month, day) = date;
    let name = MONTHS.get((month as usize).wrapping_sub(1)).copied().unwrap_or("");
    format!("{day} {name} {year}")
}

/// "22 Nov 2026", for sidebar rows.
fn short_date_text(date: (i32, u32, u32)) -> String {
    let (year, month, day) = date;
    let name = SHORT_MONTHS
        .get((month as usize).wrapping_sub(1))
        .copied()
        .unwrap_or("");
    format!("{day} {name} {year}")
}

/// Bold and link Markdown from an entry, read as plain text: the dialog keeps one serif voice.
fn inline_plain(value: &str) -> String {
    let stripped = value.replace("**", "");
    let mut out = String::with_capacity(stripped.len());
    let mut rest = stripped.as_str();
    while let Some(start) = rest.find('[') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(close) = after.find(']') {
            let label = &after[..close];
            let tail = &after[close + 1..];
            if let Some(tail) = tail.strip_prefix('(') {
                if let Some(end) = tail.find(')') {
                    out.push_str(label);
                    rest = &tail[end + 1..];
                    continue;
                }
            }
        }
        out.push('[');
        rest = after;
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// The dialog
// ---------------------------------------------------------------------------

fn handle_key(s: &mut State, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    let plain = !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift;
    match ev.key {
        Key::Escape => {
            s.whats_new.close();
            true
        }
        Key::Up if plain => {
            s.whats_new.move_selection(-1);
            true
        }
        Key::Down if plain => {
            s.whats_new.move_selection(1);
            true
        }
        _ => false,
    }
}

/// The in-app dialog: releases in a sidebar, the selected release on paper, and Continue Writing.
pub fn modal(s: &State, p: Paper, dark: bool) -> El {
    let entries = bundled();
    let selected = s.whats_new.selected_index();

    let mut list = col().w_full().gap(1.0).padding(ui::SPACE_XS);
    list = list.child(
        row()
            .h(26.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .child(icon(&icons::LIST, 15.0).color(p.muted))
            .child(text("Releases").font(ui_font(11.5, 500.0)).color(p.muted)),
    );
    for (index, entry) in entries.iter().enumerate() {
        list = list.child(release_row(entry, index, index == selected, p));
    }
    let sidebar = col()
        .key("whats-new-list")
        .w(LIST_WIDTH)
        .h(PANE_HEIGHT)
        .radius(ui::RADIUS_LG)
        .fill(p.sidebar)
        .clip_rounded(ui::RADIUS_LG)
        .scroll(ScrollSpec::default())
        .scroll_margin(24.0)
        .child(list);

    let page_scroll = col()
        .key("whats-new-page")
        .grow(1.0)
        .min_w(0.0)
        .h(PANE_HEIGHT)
        .scroll(ScrollSpec::default())
        .scroll_margin(28.0)
        .child(page_for(entries.get(selected), p));

    let panes = row()
        .w_full()
        .h(PANE_HEIGHT)
        .gap(ui::SPACE_XL)
        .items_start()
        .child(sidebar)
        .child(page_scroll);

    ui::Dialog::new("whats-new", "What's New in Matilde")
        .width(DIALOG_WIDTH)
        .section(panes)
        .footer(
            None,
            vec![ui::primary_button("Continue Writing", true, p, |s: &mut State, _tx| {
                s.whats_new.close();
            })],
        )
        .on_key(handle_key)
        .build(p, dark, |s: &mut State| s.whats_new.close())
}

fn release_row(entry: &Entry, index: usize, selected: bool, p: Paper) -> El {
    row()
        .key(format!("whats-new-release-{index}"))
        .w_full()
        .px(8.0)
        .py(8.0)
        .radius(ui::RADIUS_SM)
        .fill(if selected {
            p.ink.alpha(0.075)
        } else {
            Color::TRANSPARENT
        })
        .hover(if selected {
            p.ink.alpha(0.075)
        } else {
            p.ink.alpha(0.035)
        })
        .cursor(Cursor::Pointer)
        .label(format!(
            "{}, {}, {}",
            entry.title,
            entry.version_title(),
            date_text(entry.date)
        ))
        .on_press(move |s: &mut State, _tx: &mut Tx| s.whats_new.select(index))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(entry.title.clone())
                        .font(ui_font(12.5, if selected { 600.0 } else { 500.0 }))
                        .color(p.ink)
                        .truncate(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(entry.version_label())
                                .font(ui_font(11.5, 400.0))
                                .color(p.muted)
                                .truncate()
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(
                            text(short_date_text(entry.date))
                                .font(ui_font(11.5, 400.0))
                                .color(p.muted),
                        ),
                ),
        )
}

fn page_for(entry: Option<&Entry>, p: Paper) -> El {
    let Some(entry) = entry else {
        return col().w_full().padding(24.0).child(
            text("The release notes aren't included in this copy of Matilde. They're also at matilde.page/changelog.")
                .font(serif(15.0, 400.0, 21.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    };
    let mut page = col().w_full().gap(0.0);
    page = page.child(
        text(entry.title.clone())
            .font(serif(26.0, 600.0, 33.0))
            .color(p.ink)
            .w_full()
            .wrap(),
    );
    page = page.child(
        text(format!("{} \u{00b7} {}", entry.version_title(), date_text(entry.date)))
            .font(serif(14.5, 400.0, 20.0))
            .color(p.muted)
            .w_full()
            .pt(6.0),
    );
    let mut body = col().w_full().gap(13.0).pt(20.0);
    for block in &entry.blocks {
        body = body.child(match block {
            Block::Paragraph(value) => text(inline_plain(value))
                .font(serif(16.0, 400.0, 24.0))
                .color(p.ink)
                .w_full()
                .wrap(),
            Block::Bullets(items) => {
                let mut bullets = col().w_full().gap(8.0);
                for item in items {
                    bullets = bullets.child(
                        row()
                            .w_full()
                            .gap(9.0)
                            .items_start()
                            .child(
                                text("\u{2022}")
                                    .font(serif(16.0, 400.0, 24.0))
                                    .color(p.muted),
                            )
                            .child(
                                text(inline_plain(item))
                                    .font(serif(16.0, 400.0, 24.0))
                                    .color(p.ink)
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .wrap(),
                            ),
                    );
                }
                bullets
            }
        });
    }
    page = page.child(body);
    if let Some(line) = &entry.matilde {
        page = page.child(matilde_card(entry, line, p).pt(24.0).pb(8.0));
    }
    page
}

/// Matilde's one-liner, styled like a margin comment card.
fn matilde_card(entry: &Entry, line: &str, p: Paper) -> El {
    col()
        .w(300.0)
        .gap(0.0)
        .padding(14.0)
        .radius(ui::RADIUS_LG)
        .fill(p.bg)
        .border(1.0, p.ink.alpha(0.09))
        .child(
            row()
                .w_full()
                .gap(9.0)
                .items_start()
                .child(el().w(2.0).h(18.0).fill(p.accent.alpha(0.5)))
                .child(
                    text(entry.title.clone())
                        .font(serif(13.5, 400.0, 18.0).italic())
                        .color(p.muted)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        )
        .child(
            text("MATILDE")
                .font(ui_font(10.5, 600.0))
                .color(p.muted)
                .pt(10.0),
        )
        .child(
            text(line.to_string())
                .font(ui_font(12.5, 400.0))
                .color(p.ink)
                .w_full()
                .wrap()
                .pt(3.0),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "---\nversion: 9.9.9\ncovers: 9.9.0 to 9.9.9\ndate: 2026-11-22\ntitle: A quiet release\nmatilde: Share it with someone you trust.\nvideo: finished-seal\nvideo-alt: A note is finished and sealed.\n---\n\nA warm opening paragraph that\ncontinues on the next line.\n\n- One **bold** bullet.\n- A second bullet\n  that wraps.\n\nA closing paragraph.\n";

    #[test]
    fn parses_front_matter_and_blocks_like_the_mac_app() {
        let entry = parse(SAMPLE).expect("sample parses");
        assert_eq!(entry.version, "9.9.9");
        assert_eq!(entry.covers.as_deref(), Some("9.9.0 to 9.9.9"));
        assert_eq!(entry.version_label(), "9.9.0 to 9.9.9");
        assert_eq!(entry.version_title(), "Versions 9.9.0 to 9.9.9");
        assert_eq!(entry.date, (2026, 11, 22));
        assert_eq!(date_text(entry.date), "22 November 2026");
        assert_eq!(short_date_text(entry.date), "22 Nov 2026");
        assert_eq!(entry.title, "A quiet release");
        assert_eq!(
            entry.matilde.as_deref(),
            Some("Share it with someone you trust.")
        );
        assert_eq!(
            entry.blocks,
            vec![
                Block::Paragraph(
                    "A warm opening paragraph that continues on the next line.".to_string()
                ),
                Block::Bullets(vec![
                    "One **bold** bullet.".to_string(),
                    "A second bullet that wraps.".to_string(),
                ]),
                Block::Paragraph("A closing paragraph.".to_string()),
            ]
        );
        assert_eq!(inline_plain("One **bold** bullet."), "One bold bullet.");
        assert_eq!(
            inline_plain("collected at [matilde.page/changelog](https://matilde.page/changelog)."),
            "collected at matilde.page/changelog."
        );
    }

    #[test]
    fn beta_notes_accept_video_fields_without_showing_them() {
        let entry = parse(include_str!("../changelog/0.1.4.md")).expect("beta 0.1.4 parses");
        assert_eq!(entry.version, "0.1.4");
        assert_eq!(entry.title, "Signed, sealed, linked");
        let shown = format!("{:?}", entry.blocks);
        assert!(!shown.contains("finished-seal"), "video field leaked into the text");
        assert!(!shown.contains("video"), "video-alt field leaked into the text");
        assert!(!shown.contains("red seal below the last line, and pressing"), "alt text leaked into the text");
        assert!(shown.contains("A little ceremony"), "the entry itself is shown: {shown}");
    }

    #[test]
    fn rejects_entries_that_break_the_format() {
        assert!(parse("no front matter").is_none());
        assert!(parse("---\nversion: 1.0\ndate: 2026-11-22\ntitle: T\n---\n\nBody").is_none());
        assert!(parse("---\nversion: 1.0.0\ndate: 2026-13-40\ntitle: T\n---\n\nBody").is_none());
        assert!(parse("---\nversion: 1.0.0\ndate: 2026-11-22\ntitle: T\n---\n\n   ").is_none());
        assert!(parse("---\nversion: 1.0.0\ndate: 2026-11-22\n---\n\nBody").is_none());
        assert!(parse("---\nversion: 1.0.0\ndate: 2026-11-22\ntitle: T\n---").is_none());
    }

    #[test]
    fn bundled_changelog_is_embedded_newest_first() {
        let entries = bundled();
        assert!(!entries.is_empty(), "changelog/*.md is embedded by build.rs");
        for entry in entries {
            assert!(parse_version(&entry.version).is_some(), "{}", entry.version);
            assert!(!entry.title.is_empty());
            assert!(!entry.blocks.is_empty());
            assert!(parse_date(&format!(
                "{:04}-{:02}-{:02}",
                entry.date.0, entry.date.1, entry.date.2
            ))
            .is_some());
        }
        for pair in entries.windows(2) {
            assert!(
                version_key(&pair[0].version) > version_key(&pair[1].version),
                "{} should come before {}",
                pair[0].version,
                pair[1].version
            );
        }
        let newest = &entries[0];
        assert_eq!(newest.version, "0.3.6");
        assert!(date_text(newest.date).contains("December 2026"));
    }

    #[test]
    fn selection_stays_within_the_entries() {
        let mut state = WhatsNewState::default();
        state.open();
        assert!(state.open);
        assert_eq!(state.selected_index(), 0);
        state.move_selection(1);
        assert_eq!(state.selected_index(), 1);
        state.move_selection(10_000);
        assert_eq!(state.selected_index(), bundled().len() - 1);
        state.move_selection(-1);
        assert_eq!(state.selected_index(), bundled().len() - 2);
        state.select(usize::MAX);
        assert!(state.selected_index() < bundled().len());
        state.close();
        assert!(!state.open);
    }
}
