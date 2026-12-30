//! Slash menu: the inline Markdown command picker, mirroring the macOS app's
//! `SlashMenu.swift` (`SlashCommand`) item set, sections, filtering and insertion rules.
//!
//! Typing `/` at the start of a line or after whitespace opens a floating frosted card
//! anchored under the caret. Typing narrows the query, Up/Down move the selection, Return
//! (or a click) replaces the `/query` span with the command's Markdown and selects its
//! placeholder, and Escape or deleting the `/` dismisses the menu.

use std::ops::Range;

use rune::{Align, Color, Cx, El, Key, KeyEvent, ScrollSpec, Side, TextEdit, Tx, col, el, icon, text};

use crate::icons;
use crate::model::State;
use crate::theme::{Paper, ui_font};
use crate::ui;

pub const SLASH_WIDTH: f32 = 236.0;
pub const SLASH_MAX_CONTENT_HEIGHT: f32 = 352.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlashSection {
    Format,
    Lists,
    Insert,
    Style,
}

impl SlashSection {
    /// Grouping order of the menu, matching `SlashCommand.matching` on the Mac.
    pub const ORDER: [SlashSection; 4] = [
        SlashSection::Format,
        SlashSection::Lists,
        SlashSection::Insert,
        SlashSection::Style,
    ];

    pub fn title(self) -> &'static str {
        match self {
            SlashSection::Format => "Format",
            SlashSection::Lists => "Lists",
            SlashSection::Insert => "Insert",
            SlashSection::Style => "Style",
        }
    }
}

#[derive(Clone, Copy)]
pub enum SlashGlyph {
    /// Headings draw their level as an `H1`–`H6` text badge.
    Heading(u8),
    Icon(&'static rune::Icon),
}

#[derive(Clone, Copy)]
pub struct SlashCommand {
    pub title: &'static str,
    pub section: SlashSection,
    pub keywords: &'static str,
    pub template: &'static str,
    pub placeholder: Option<&'static str>,
    /// Block commands get a newline before/after when they land mid-line.
    pub block: bool,
    pub glyph: SlashGlyph,
}

/// The complete command set, in the Mac app's order (headings, lists, inserts, inline style).
pub const COMMANDS: &[SlashCommand] = &[
    SlashCommand { title: "Heading 1", section: SlashSection::Format, keywords: "h1 title heading", template: "# Heading", placeholder: Some("Heading"), block: true, glyph: SlashGlyph::Heading(1) },
    SlashCommand { title: "Heading 2", section: SlashSection::Format, keywords: "h2 title heading", template: "## Heading", placeholder: Some("Heading"), block: true, glyph: SlashGlyph::Heading(2) },
    SlashCommand { title: "Heading 3", section: SlashSection::Format, keywords: "h3 title heading", template: "### Heading", placeholder: Some("Heading"), block: true, glyph: SlashGlyph::Heading(3) },
    SlashCommand { title: "Heading 4", section: SlashSection::Format, keywords: "h4 title heading", template: "#### Heading", placeholder: Some("Heading"), block: true, glyph: SlashGlyph::Heading(4) },
    SlashCommand { title: "Heading 5", section: SlashSection::Format, keywords: "h5 title heading", template: "##### Heading", placeholder: Some("Heading"), block: true, glyph: SlashGlyph::Heading(5) },
    SlashCommand { title: "Heading 6", section: SlashSection::Format, keywords: "h6 title heading", template: "###### Heading", placeholder: Some("Heading"), block: true, glyph: SlashGlyph::Heading(6) },
    SlashCommand { title: "Bullet list", section: SlashSection::Lists, keywords: "ul unordered bullet list", template: "- Item", placeholder: Some("Item"), block: true, glyph: SlashGlyph::Icon(&icons::LIST) },
    SlashCommand { title: "Numbered list", section: SlashSection::Lists, keywords: "ol ordered numbered list", template: "1. Item", placeholder: Some("Item"), block: true, glyph: SlashGlyph::Icon(&icons::LIST_NUMBERS) },
    SlashCommand { title: "Checkbox", section: SlashSection::Lists, keywords: "todo task checklist checkbox", template: "- [ ] Task", placeholder: Some("Task"), block: true, glyph: SlashGlyph::Icon(&icons::CHECKBOX) },
    SlashCommand { title: "Quote", section: SlashSection::Insert, keywords: "blockquote quote", template: "> Quote", placeholder: Some("Quote"), block: true, glyph: SlashGlyph::Icon(&icons::QUOTE) },
    SlashCommand { title: "Divider", section: SlashSection::Insert, keywords: "horizontal rule divider line hr", template: "---\n", placeholder: None, block: true, glyph: SlashGlyph::Icon(&icons::MINUS) },
    SlashCommand { title: "Placeholder", section: SlashSection::Insert, keywords: "tk placeholder later gap todo come back", template: "[TK to come]", placeholder: Some("to come"), block: false, glyph: SlashGlyph::Icon(&icons::PENCIL) },
    SlashCommand { title: "Code block", section: SlashSection::Insert, keywords: "fenced code block", template: "```\nCode\n```", placeholder: Some("Code"), block: true, glyph: SlashGlyph::Icon(&icons::BRACES) },
    SlashCommand { title: "Link", section: SlashSection::Insert, keywords: "url link", template: "[text](https://example.com)", placeholder: Some("https://example.com"), block: false, glyph: SlashGlyph::Icon(&icons::LINK) },
    SlashCommand { title: "Link to Note", section: SlashSection::Insert, keywords: "wiki mention reference", template: "[[", placeholder: None, block: false, glyph: SlashGlyph::Icon(&icons::FILE_TEXT) },
    SlashCommand { title: "Image", section: SlashSection::Insert, keywords: "local image picture photo", template: "![Image](image.png)", placeholder: Some("image.png"), block: true, glyph: SlashGlyph::Icon(&icons::PHOTO) },
    SlashCommand { title: "Bold", section: SlashSection::Style, keywords: "strong bold", template: "**text**", placeholder: Some("text"), block: false, glyph: SlashGlyph::Icon(&icons::BOLD) },
    SlashCommand { title: "Italic", section: SlashSection::Style, keywords: "emphasis italic", template: "*text*", placeholder: Some("text"), block: false, glyph: SlashGlyph::Icon(&icons::ITALIC) },
    SlashCommand { title: "Inline code", section: SlashSection::Style, keywords: "inline code monospace", template: "`code`", placeholder: Some("code"), block: false, glyph: SlashGlyph::Icon(&icons::CODE) },
];

/// The `/query` span before the caret (byte range in the body text) and its lowercased filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashQuery {
    pub range: Range<usize>,
    pub filter: String,
}

/// Detect an active `/query` immediately before a collapsed caret.
///
/// Matches the Mac's `SlashCommand.query(in:selection:)`: the `/` must start a line or follow
/// whitespace, the query may not contain whitespace or another slash, and code contexts
/// (fenced blocks and inline code) never open the menu.
pub fn query(text: &str, selection: (usize, usize)) -> Option<SlashQuery> {
    let (anchor, focus) = selection;
    if anchor != focus || focus > text.len() || !text.is_char_boundary(focus) {
        return None;
    }
    let caret = focus;
    let line_start = text[..caret].rfind('\n').map(|index| index + 1).unwrap_or(0);
    let before = &text[line_start..caret];
    let slash_rel = before.rfind('/')?;
    let after_slash = &before[slash_rel + 1..];
    if after_slash.contains('/') || after_slash.chars().any(char::is_whitespace) {
        return None;
    }
    if slash_rel > 0 {
        let prev = before[..slash_rel].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let slash_at = line_start + slash_rel;
    if in_code_context(text, slash_at) {
        return None;
    }
    Some(SlashQuery {
        range: slash_at..caret,
        filter: after_slash.to_lowercase(),
    })
}

/// Whether `offset` sits inside a fenced code block or an inline code span.
pub(crate) fn in_code_context(text: &str, offset: usize) -> bool {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return false;
    }
    let line_start = text[..offset].rfind('\n').map(|index| index + 1).unwrap_or(0);
    let line_index = text[..line_start].matches('\n').count();
    let mut in_fence = false;
    for (index, line) in text.split('\n').enumerate() {
        if index == line_index {
            break;
        }
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
    }
    if in_fence {
        return true;
    }
    let ticks_before = text[line_start..offset].matches('`').count();
    ticks_before % 2 == 1
}

/// Commands matching `query`, grouped in the Mac app's section order.
pub fn matching(query: &str) -> Vec<SlashCommand> {
    let needle = query.trim().to_lowercase();
    let mut items = Vec::new();
    for section in SlashSection::ORDER {
        for command in COMMANDS.iter().filter(|command| command.section == section) {
            let section_hit = section.title().to_lowercase().contains(&needle);
            let title_hit = command.title.to_lowercase().contains(&needle);
            let keyword_hit = command.keywords.contains(&needle);
            if needle.is_empty() || title_hit || keyword_hit || section_hit {
                items.push(*command);
            }
        }
    }
    items
}

/// Replace the `/query` span with `command`'s Markdown, matching
/// `WritingTextView.insertSlashCommand` on the Mac: block commands get a newline before and
/// after when they land inside a line, and the placeholder word ends up selected.
pub fn insert(edit: &mut TextEdit, query: &SlashQuery, command: &SlashCommand) {
    let text = edit.text.clone();
    let start = query.range.start;
    let end = query.range.end;
    if start > end || end > text.len() || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return;
    }
    let prev = text[..start].chars().next_back();
    let next = text[end..].chars().next();
    let prefix = command.block && start > 0 && prev != Some('\n');
    let suffix = command.block && end < text.len() && next != Some('\n') && !command.template.ends_with('\n');
    let mut inserted = String::new();
    if prefix {
        inserted.push('\n');
    }
    let template_start = inserted.len();
    inserted.push_str(command.template);
    if suffix {
        inserted.push('\n');
    }
    edit.set_selection(start, end);
    edit.insert(&inserted);
    let (anchor, focus) = match command.placeholder.and_then(|placeholder| command.template.find(placeholder)) {
        Some(rel) => {
            let s = start + template_start + rel;
            (s, s + command.placeholder.map(str::len).unwrap_or(0))
        }
        None => {
            let end = start + inserted.len();
            (end, end)
        }
    };
    edit.set_selection(anchor, focus);
}

/// Menu state derived from the body text and caret each frame.
#[derive(Clone, Debug, Default)]
pub struct SlashState {
    /// Highlighted row, clamped when the filtered list shrinks.
    pub selection: usize,
    /// The full `/query` range the selection belongs to.
    last_range: Option<(usize, usize)>,
    /// Query location dismissed with Escape, so typing on keeps the menu closed.
    dismissed_at: Option<usize>,
}

impl SlashState {
    /// Re-derive the menu state after edits or caret moves. Returns true when visible state
    /// changed (the selection moved back to the first row, or the menu closed/reopened).
    pub fn sync(&mut self, body: Option<&TextEdit>) -> bool {
        let query = body
            .filter(|body| body.focused)
            .and_then(|body| query(&body.text, body.range()));
        match query {
            Some(query) => {
                let mut changed = false;
                if let Some(dismissed) = self.dismissed_at {
                    if dismissed != query.range.start {
                        self.dismissed_at = None;
                        changed = true;
                    }
                }
                let range = (query.range.start, query.range.end);
                if self.last_range != Some(range) {
                    self.last_range = Some(range);
                    self.selection = 0;
                    changed = true;
                }
                let count = matching(&query.filter).len();
                let clamped = if count == 0 { 0 } else { self.selection.min(count - 1) };
                if clamped != self.selection {
                    self.selection = clamped;
                    changed = true;
                }
                changed
            }
            None => {
                let changed = self.last_range.is_some() || self.dismissed_at.is_some() || self.selection != 0;
                self.last_range = None;
                self.dismissed_at = None;
                self.selection = 0;
                changed
            }
        }
    }

    pub fn reset(&mut self) {
        self.selection = 0;
        self.last_range = None;
        self.dismissed_at = None;
    }
}

/// The active query and its filtered commands when the menu should be visible.
pub fn visible(state: &SlashState, body: &TextEdit) -> Option<(SlashQuery, Vec<SlashCommand>)> {
    if !body.focused {
        return None;
    }
    let query = query(&body.text, body.range())?;
    if state.dismissed_at == Some(query.range.start) {
        return None;
    }
    let items = matching(&query.filter);
    if items.is_empty() {
        return None;
    }
    Some((query, items))
}

/// Keys while the slash menu is open. Returns true when the key was consumed by the menu
/// (Up/Down move the selection, Return accepts, Escape dismisses); otherwise the key goes on
/// to the normal editor rules.
pub fn handle_key(state: &mut SlashState, body: &mut TextEdit, ev: &KeyEvent) -> bool {
    let Some((query, items)) = visible(state, body) else {
        return false;
    };
    let plain = !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift;
    let count = items.len();
    match ev.key {
        Key::Escape => {
            state.dismissed_at = Some(query.range.start);
            true
        }
        Key::Up if plain => {
            let current = state.selection.min(count - 1);
            state.selection = (current + count - 1) % count;
            true
        }
        Key::Down if plain => {
            let current = state.selection.min(count - 1);
            state.selection = (current + 1) % count;
            true
        }
        Key::Enter if plain => {
            let index = state.selection.min(count - 1);
            insert(body, &query, &items[index]);
            state.reset();
            true
        }
        _ => false,
    }
}

/// Accept the `item_index`-th match of the body's current `/query`. Used by clicks on the
/// floating menu; a stale click (the query moved or was dismissed) is ignored.
pub fn accept(state: &mut State, note_index: usize, item_index: usize, tx: &mut Tx) {
    if let Some(note) = state.notes.get_mut(note_index) {
        let body_id = note.id;
        let accepted = match visible(&state.slash, &note.body) {
            Some((query, items)) => {
                if let Some(command) = items.get(item_index) {
                    insert(&mut note.body, &query, command);
                    true
                } else {
                    false
                }
            }
            None => false,
        };
        state.slash.reset();
        if accepted {
            tx.focus(format!("body-{body_id}"), false);
        }
    }
}

fn content_height(items: &[SlashCommand]) -> f32 {
    let mut sections = 0usize;
    let mut previous: Option<SlashSection> = None;
    for command in items {
        if previous != Some(command.section) {
            sections += 1;
            previous = Some(command.section);
        }
    }
    items.len() as f32 * ui::MENU_ROW_HEIGHT + sections as f32 * ui::MENU_HEADER_HEIGHT
}

fn glyph_el(command: &SlashCommand, p: Paper) -> El {
    let tint = p.muted.alpha(0.75);
    let slot = el().w(16.0).h(16.0).center();
    match command.glyph {
        SlashGlyph::Heading(level) => slot.child(
            text(format!("H{level}"))
                .font(ui_font(12.0, 500.0))
                .color(tint),
        ),
        SlashGlyph::Icon(glyph) => slot.child(icon(glyph, 16.0).color(tint)),
    }
}

/// The floating slash menu anchored just below the caret's line, clamped to the body editor.
/// Attach the returned element at the root so it never shifts the text.
pub fn floating_menu(s: &State, cx: &mut Cx<State>, p: Paper) -> Option<El> {
    let note = s.notes.get(s.active)?;
    let body_key = format!("body-{}", note.id);
    let (_, items) = visible(&s.slash, &note.body)?;
    // Reading the caret makes the view re-run whenever it moves, so the card follows the
    // query line a frame after each edit.
    let caret = cx.caret(&body_key)?;
    let selected = s.slash.selection.min(items.len() - 1);

    let mut list = col().w_full().gap(0.0);
    let mut previous: Option<SlashSection> = None;
    for (item_index, command) in items.iter().enumerate() {
        if previous != Some(command.section) {
            list = list.child(ui::menu_section_header(command.section.title(), p));
            previous = Some(command.section);
        }
        let is_selected = item_index == selected;
        let row = ui::menu_row_base(
            Some(glyph_el(command, p)),
            command.title,
            "",
            false,
            is_selected,
            p,
        )
        .key(format!("slash-row-{item_index}"))
        .h(ui::MENU_ROW_HEIGHT)
        .py(0.0)
        // The selection is the only highlight, and only a moving pointer takes it: rows scrolled
        // under a resting one leave the arrow keys in charge.
        .hover(Color::TRANSPARENT)
        .on_pointer_move_local(move |s: &mut State, _at, tx| {
            if s.slash.selection == item_index {
                tx.live_only();
            }
            s.slash.selection = item_index;
        })
        .on_press(move |s: &mut State, tx: &mut Tx| {
            accept(s, s.active, item_index, tx);
        });
        list = list.child(row);
    }

    let content = content_height(&items);
    let visible_height = content.min(SLASH_MAX_CONTENT_HEIGHT);
    let scroller = if content > visible_height {
        col().key("slash-list").w_full().h(visible_height).scroll(ScrollSpec::default()).scroll_margin(ui::MENU_HEADER_HEIGHT).child(list)
    } else {
        el().w_full().child(list)
    };
    let card = ui::popover_card(SLASH_WIDTH, p)
        .key("slash-menu")
        // The menu is open only while the writing has focus, so a press must leave it there.
        .preserve_focus_on_press(true)
        .gap(0.0)
        .child(scroller);

    Some(
        card.anchored_rect(caret, Side::Bottom, Align::Start, 4.0)
            .anchored_in(format!("paper-stage-{}", note.id))
            .anchored_margin(8.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn key(k: Key) -> KeyEvent {
        KeyEvent {
            key: k,
            mods: Mods::NONE,
        }
    }

    fn titles(items: &[SlashCommand]) -> Vec<&'static str> {
        items.iter().map(|item| item.title).collect()
    }

    fn command(title: &str) -> SlashCommand {
        *COMMANDS
            .iter()
            .find(|command| command.title == title)
            .unwrap_or_else(|| panic!("missing command {title}"))
    }

    #[test]
    fn query_detects_start_of_line_and_after_whitespace() {
        assert_eq!(
            query("/", (1, 1)),
            Some(SlashQuery { range: 0..1, filter: String::new() })
        );
        assert_eq!(
            query("Hello /", (7, 7)),
            Some(SlashQuery { range: 6..7, filter: String::new() })
        );
        assert_eq!(
            query("Hello /h1", (9, 9)),
            Some(SlashQuery { range: 6..9, filter: "h1".into() })
        );
        assert_eq!(
            query("one\n/quote", (10, 10)),
            Some(SlashQuery { range: 4..10, filter: "quote".into() })
        );
        // A slash inside a word or followed by whitespace is ordinary text.
        assert_eq!(query("a/b", (3, 3)), None);
        assert_eq!(query("hello /a b", (10, 10)), None);
        assert_eq!(query("Hello world", (5, 5)), None);
        // Only a collapsed caret opens the menu.
        assert_eq!(query("Hello /", (5, 7)), None);
    }

    #[test]
    fn query_ignores_code_contexts() {
        let fenced = "```\n/\n```";
        assert_eq!(query(fenced, (5, 5)), None);
        let fenced_after = "```\ncode\n```\n/h";
        assert_eq!(
            query(fenced_after, (fenced_after.len(), fenced_after.len())),
            Some(SlashQuery { range: 13..15, filter: "h".into() })
        );
        let inline = "`/code`";
        assert_eq!(query(inline, (2, 2)), None);
    }

    #[test]
    fn matching_filters_by_title_section_and_keywords() {
        assert_eq!(matching("").len(), COMMANDS.len());
        let sections: Vec<SlashSection> = matching("").iter().map(|item| item.section).collect();
        let mut sorted = sections.clone();
        sorted.sort_by_key(|section| SlashSection::ORDER.iter().position(|s| s == section));
        assert_eq!(sections, sorted);

        assert_eq!(titles(&matching("h1")), vec!["Heading 1"]);
        assert_eq!(titles(&matching("todo")), vec!["Checkbox", "Placeholder"]);
        assert_eq!(titles(&matching("quote")), vec!["Quote"]);
        assert_eq!(titles(&matching("hr")), vec!["Divider"]);
        assert_eq!(titles(&matching("code")), vec!["Code block", "Inline code"]);
        assert_eq!(
            titles(&matching("lists")),
            vec!["Bullet list", "Numbered list", "Checkbox"]
        );
        assert_eq!(matching("format").len(), 6);
        assert_eq!(titles(&matching("format"))[0], "Heading 1");
        assert!(titles(&matching("insert")).contains(&"Quote"));
        assert_eq!(titles(&matching("style")), vec!["Bold", "Italic", "Inline code"]);
    }

    fn insert_at(text: &str, caret: usize, command_title: &str) -> TextEdit {
        let mut edit = TextEdit::new(text);
        edit.set_caret(caret);
        let found = query(&edit.text, edit.range()).expect("query");
        insert(&mut edit, &found, &command(command_title));
        edit
    }

    #[test]
    fn insert_heading_selects_its_placeholder() {
        let edit = insert_at("/h1", 3, "Heading 1");
        assert_eq!(edit.text, "# Heading");
        assert_eq!(edit.range(), (2, 9));

        let edit = insert_at("Intro\n/h3", 9, "Heading 3");
        assert_eq!(edit.text, "Intro\n### Heading");
        assert_eq!(edit.range(), (10, 17));
    }

    #[test]
    fn insert_checklist_on_word_boundary_adds_leading_newline() {
        let edit = insert_at("Hello /todo", 11, "Checkbox");
        assert_eq!(edit.text, "Hello \n- [ ] Task");
        assert_eq!(&edit.text[edit.range().0..edit.range().1], "Task");
        assert_eq!(edit.range(), (13, 17));
    }

    #[test]
    fn insert_quote_mid_line_wraps_with_newlines() {
        let edit = insert_at("Hello /quote world", 12, "Quote");
        assert_eq!(edit.text, "Hello \n> Quote\n world");
        assert_eq!(&edit.text[edit.range().0..edit.range().1], "Quote");
        assert_eq!(edit.range(), (9, 14));
    }

    #[test]
    fn insert_inline_commands_do_not_add_newlines() {
        let edit = insert_at("say /bold now", 9, "Bold");
        assert_eq!(edit.text, "say **text** now");
        assert_eq!(&edit.text[edit.range().0..edit.range().1], "text");

        let edit = insert_at("/link", 5, "Link");
        assert_eq!(edit.text, "[text](https://example.com)");
        assert_eq!(
            &edit.text[edit.range().0..edit.range().1],
            "https://example.com"
        );
    }

    #[test]
    fn insert_divider_leaves_caret_at_end() {
        let edit = insert_at("/divider", 8, "Divider");
        assert_eq!(edit.text, "---\n");
        assert_eq!(edit.range(), (4, 4));
    }

    #[test]
    fn keyboard_navigation_accepts_and_dismisses() {
        let mut body = TextEdit::new("/");
        body.focused = true;
        body.set_caret(1);
        let mut state = SlashState::default();
        state.sync(Some(&body));

        // Down moves to the next command (Heading 2), Up wraps back.
        assert!(handle_key(&mut state, &mut body, &key(Key::Down)));
        assert_eq!(state.selection, 1);
        assert!(handle_key(&mut state, &mut body, &key(Key::Up)));
        assert_eq!(state.selection, 0);
        assert!(handle_key(&mut state, &mut body, &key(Key::Up)));
        assert_eq!(state.selection, matching("").len() - 1);
        assert!(handle_key(&mut state, &mut body, &key(Key::Down)));
        assert_eq!(state.selection, 0);

        // Return inserts the highlighted command and closes the menu.
        assert!(handle_key(&mut state, &mut body, &key(Key::Enter)));
        assert_eq!(body.text, "# Heading");
        assert_eq!(body.range(), (2, 9));
        assert!(visible(&state, &body).is_none());
    }

    #[test]
    fn escape_dismisses_until_the_query_changes() {
        let mut body = TextEdit::new("/h");
        body.focused = true;
        body.set_caret(2);
        let mut state = SlashState::default();
        state.sync(Some(&body));
        assert!(visible(&state, &body).is_some());
        assert!(handle_key(&mut state, &mut body, &key(Key::Escape)));
        assert!(visible(&state, &body).is_none());

        // Typing more at the same location keeps it dismissed.
        body.insert("1");
        state.sync(Some(&body));
        assert!(visible(&state, &body).is_none());

        // A new query location (a fresh line) opens it again.
        body.insert("\n/");
        state.sync(Some(&body));
        assert!(visible(&state, &body).is_some());
    }

    #[test]
    fn sync_resets_selection_when_the_filter_changes() {
        let mut body = TextEdit::new("/h");
        body.focused = true;
        body.set_caret(2);
        let mut state = SlashState::default();
        state.sync(Some(&body));
        state.selection = 2;
        state.sync(Some(&body));
        assert_eq!(state.selection, 2);
        body.insert("1");
        state.sync(Some(&body));
        assert_eq!(state.selection, 0);
        assert_eq!(titles(&matching("h1")), vec!["Heading 1"]);
    }
}
