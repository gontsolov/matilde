//! The native menu bar, mirroring the Mac app's commands with shortcuts that exist in Rune.
//!
//! Every item that shares a shortcut with the window's own key handling is marked keys_first:
//! pressing the keys reaches the focused field and the window's handlers first, so nothing fires
//! twice and the existing editing shortcuts (including Command-Backspace deleting text inside
//! an editor) keep their behaviour. Picking the item in the menu always runs its action.
//!
//! Format commands act on the focused editor (the open note, or the comparison pane when its
//! editor has focus) as one undoable Markdown edit.

use rune::{App, MenuItem, Shortcut, TextEdit, Tx};

use crate::exchange::ExportFormat;
use crate::markdown::{
    leading_indent, parse_blockquote, parse_bullet_list, parse_checklist, parse_heading,
    parse_numbered_list,
};
use crate::model::{Screen, State};

fn shortcut(value: &str) -> Shortcut {
    value.parse().expect("valid menu shortcut")
}

fn action_item(
    title: &str,
    id: &str,
    action: fn(&mut State, &mut Tx),
) -> MenuItem<State> {
    // Before a notes folder is chosen, only starting or choosing one makes sense.
    let on_welcome = matches!(id, "file-choose-folder" | "app-check-updates" | "help-whats-new");
    MenuItem::with_action(title, move |s: &mut State, tx: &mut Tx| {
        if on_welcome || s.screen != Screen::Welcome {
            action(s, tx);
        }
    })
    .id(id)
}

fn with_shortcut(mut item: MenuItem<State>, value: &str) -> MenuItem<State> {
    item = item.key_equivalent(shortcut(value)).keys_first();
    item
}

fn menu_item(
    menu: &str,
    title: &str,
    id: &str,
    shortcut_value: Option<&str>,
    action: fn(&mut State, &mut Tx),
) -> MenuItem<State> {
    let item = action_item(title, id, action).menu(menu);
    match shortcut_value {
        Some(value) => with_shortcut(item, value),
        None => item,
    }
}

/// Attach the standard macOS menus (Edit and Window) and every Rune command to a window app.
pub fn install(app: App<State>) -> App<State> {
    let mut app = app.standard_menus();
    for item in menu_items() {
        app = app.menu_item(item);
    }
    app
}

/// The complete menu table, in menu-bar order.
pub fn menu_items() -> Vec<MenuItem<State>> {
    let mut items = Vec::new();

    // Matilde (the macOS application menu).
    if crate::updates::bundled() {
        items.push(action_item(
            "Check for Updates\u{2026}",
            "app-check-updates",
            check_updates_action,
        ));
    }
    items.push(with_shortcut(
        action_item("Settings\u{2026}", "settings", settings_action),
        "cmd+,",
    ));

    // File
    items.push(menu_item("File", "New Note", "file-new-note", Some("cmd+n"), new_note_action));
    items.push(menu_item("File", "New Window", "file-new-window", Some("shift+cmd+n"), new_window_action));
    items.push(menu_item(
        "File",
        "Open in New Window",
        "file-open-in-new-window",
        None,
        open_in_new_window_action,
    ));
    items.push(menu_item("File", "New Folder\u{2026}", "file-new-folder", None, new_folder_action));
    items.push(menu_item(
        "File",
        "Choose Notes Folder\u{2026}",
        "file-choose-folder",
        Some("cmd+o"),
        choose_folder_action,
    ));
    items.push(MenuItem::separator().menu("File"));
    items.push(menu_item("File", "Save", "file-save", Some("cmd+s"), save_action));
    items.push(menu_item("File", "Rename\u{2026}", "file-rename", None, rename_action));
    items.push(menu_item("File", "Duplicate", "file-duplicate", None, duplicate_action));
    items.push(menu_item("File", crate::finished::FINISH, "file-finish", None, crate::finished::toggle));
    items.push(MenuItem::separator().menu("File"));
    items.push(menu_item(
        "File",
        crate::margin_links::MENU_TITLE,
        "file-share-feedback",
        None,
        share_action,
    ));
    items.push(menu_item("File", "Import\u{2026}", "file-import", None, import_files_action));
    items.push(menu_item(
        "File",
        "Import Folder\u{2026}",
        "file-import-folder",
        None,
        import_folder_action,
    ));
    items.push(
        MenuItem::submenu(
            "Export",
            vec![
                action_item("PDF\u{2026}", "file-export-pdf", export_pdf_action),
                action_item("Word Document\u{2026}", "file-export-word", export_word_action),
                action_item("Markdown\u{2026}", "file-export-markdown", export_markdown_action),
            ],
        )
        .menu("File"),
    );
    items.push(MenuItem::separator().menu("File"));
    items.push(
        action_item("Move to Trash", "file-trash", trash_action)
            .menu("File")
            .shortcut_hint("\u{2318}\u{232b} in sidebar"),
    );

    // App::standard_menus supplies Undo, Redo, Cut, Copy, Paste and Select All.
    items.push(MenuItem::separator().menu("Edit"));
    items.push(menu_item("Edit", "Find\u{2026}", "edit-find", Some("cmd+f"), find_action));
    items.push(menu_item("Edit", "Find Next", "edit-find-next", Some("cmd+g"), find_next_action));
    items.push(menu_item(
        "Edit",
        "Find Previous",
        "edit-find-previous",
        Some("shift+cmd+g"),
        find_previous_action,
    ));

    // Format
    let mut headings = Vec::new();
    for level in 1..=6usize {
        headings.push(action_item(
            &format!("Heading {level}"),
            &format!("format-heading-{level}"),
            match level {
                1 => heading_1_action,
                2 => heading_2_action,
                3 => heading_3_action,
                4 => heading_4_action,
                5 => heading_5_action,
                _ => heading_6_action,
            },
        ));
    }
    items.push(MenuItem::submenu("Heading", headings).menu("Format"));
    items.push(MenuItem::separator().menu("Format"));
    items.push(menu_item("Format", "Bold", "format-bold", Some("cmd+b"), bold_action));
    items.push(menu_item("Format", "Italic", "format-italic", Some("cmd+i"), italic_action));
    items.push(MenuItem::separator().menu("Format"));
    items.push(menu_item("Format", "Bullet List", "format-bullet-list", None, bullet_list_action));
    items.push(menu_item(
        "Format",
        "Numbered List",
        "format-numbered-list",
        None,
        numbered_list_action,
    ));
    items.push(menu_item(
        "Format",
        "Checklist",
        "format-checklist",
        Some("shift+cmd+l"),
        checklist_action,
    ));
    items.push(menu_item("Format", "Quote", "format-quote", None, quote_action));
    items.push(MenuItem::separator().menu("Format"));
    items.push(menu_item(
        "Format",
        "Placeholder",
        "format-placeholder",
        Some("shift+cmd+t"),
        crate::gaps::insert_at_caret,
    ));
    items.push(menu_item(
        "Format",
        crate::note_links::MENU_TITLE,
        "format-link-note",
        None,
        crate::note_links::begin,
    ));
    items.push(menu_item("Format", "Code Block", "format-code-block", None, code_block_action));
    items.push(menu_item("Format", "Inline Code", "format-inline-code", None, inline_code_action));

    // View
    items.push(menu_item(
        "View",
        "Command Palette\u{2026}",
        "view-palette",
        Some("cmd+k"),
        palette_action,
    ));
    items.push(MenuItem::separator().menu("View"));
    items.push(menu_item("View", "Home", "view-home", None, home_action));
    items.push(menu_item("View", crate::note_links::BACK, "view-back", Some("cmd+["), crate::note_links::go_back));
    items.push(menu_item(
        "View",
        "Toggle Sidebar",
        "view-sidebar",
        Some("cmd+\\"),
        sidebar_action,
    ));
    items.push(menu_item("View", "Compare Draft", "view-compare", None, compare_action));
    items.push(menu_item(
        "View",
        "Toggle Stash",
        "view-stash",
        Some("shift+cmd+j"),
        stash_action,
    ));
    items.push(MenuItem::separator().menu("View"));
    items.push(menu_item(
        "View",
        "Next Note",
        "view-next-note",
        Some("ctrl+cmd+down"),
        next_note_action,
    ));
    items.push(menu_item(
        "View",
        "Previous Note",
        "view-previous-note",
        Some("ctrl+cmd+up"),
        previous_note_action,
    ));
    items.push(menu_item(
        "View",
        "Next Placeholder",
        "view-next-placeholder",
        Some("alt+cmd+t"),
        crate::gaps::next,
    ));
    items.push(menu_item(
        "View",
        crate::ribbon::MENU_TITLE,
        "view-ribbon",
        Some("shift+cmd+r"),
        crate::ribbon::leave,
    ));
    items.push(MenuItem::separator().menu("View"));
    items.push(menu_item(
        "View",
        "Ask Matilde\u{2026}",
        "view-ask-matilde",
        Some("shift+cmd+a"),
        ask_matilde_action,
    ));
    items.push(menu_item(
        "View",
        "Add Comment",
        "view-add-comment",
        Some("shift+cmd+k"),
        add_comment_action,
    ));
    items.push(menu_item(
        "View",
        "Branch Draft",
        "view-branch",
        Some("shift+cmd+b"),
        branch_action,
    ));
    items.push(menu_item(
        "View",
        "Read it Back",
        "view-read-it-back",
        Some("shift+cmd+p"),
        read_it_back_action,
    ));
    items.push(menu_item(
        "View",
        "Try Another Version",
        "view-another-version",
        Some("alt+cmd+v"),
        another_version_action,
    ));
    items.push(menu_item(
        "View",
        "Previous Version",
        "view-previous-version",
        Some("alt+cmd+left"),
        previous_version_action,
    ));
    items.push(menu_item(
        "View",
        "Next Version",
        "view-next-version",
        Some("alt+cmd+right"),
        next_version_action,
    ));
    items.push(menu_item(
        "View",
        "Focus Session\u{2026}",
        "view-writing-session",
        None,
        writing_session_action,
    ));
    items.push(menu_item("View", "Your Week\u{2026}", "view-week", None, week_action));

    // Window: Minimize and Close come from App::standard_menus.

    // Help
    items.push(menu_item("Help", "What\u{2019}s New", "help-whats-new", None, whats_new_action));
    items.push(menu_item("Help", "Send Feedback\u{2026}", "help-feedback", None, feedback_action));

    items
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn check_updates_action(_s: &mut State, _tx: &mut Tx) {
    crate::updates::check_now();
}

fn whats_new_action(s: &mut State, _tx: &mut Tx) {
    s.whats_new.open();
}

fn find_action(s: &mut State, tx: &mut Tx) {
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        crate::find::open(s, tx);
    }
}

fn find_next_action(s: &mut State, tx: &mut Tx) {
    crate::find::step(s, tx, 1);
}

fn find_previous_action(s: &mut State, tx: &mut Tx) {
    crate::find::step(s, tx, -1);
}

fn settings_action(s: &mut State, _tx: &mut Tx) {
    s.open_settings();
}

fn new_note_action(s: &mut State, tx: &mut Tx) {
    s.create_note(tx);
}

fn new_window_action(s: &mut State, _tx: &mut Tx) {
    crate::open_window(s, None);
}

fn open_in_new_window_action(s: &mut State, _tx: &mut Tx) {
    if s.screen == Screen::Editor && s.notes.get(s.active).is_some() {
        crate::open_window(s, Some(s.active));
    }
}

fn new_folder_action(s: &mut State, _tx: &mut Tx) {
    s.open_new_folder_dialog("");
}

fn choose_folder_action(s: &mut State, tx: &mut Tx) {
    s.begin_choose_notes_folder(tx);
}

fn save_action(s: &mut State, _tx: &mut Tx) {
    s.flush_active();
}

fn rename_action(s: &mut State, _tx: &mut Tx) {
    if s.screen == Screen::Editor && s.notes.get(s.active).is_some() {
        s.open_rename_note_dialog(s.active);
    }
}

fn duplicate_action(s: &mut State, _tx: &mut Tx) {
    if s.screen == Screen::Editor && s.notes.get(s.active).is_some() {
        s.duplicate_note(s.active);
    }
}

fn import_files_action(_s: &mut State, tx: &mut Tx) {
    crate::start_import_files(tx);
}

fn import_folder_action(_s: &mut State, tx: &mut Tx) {
    crate::start_import_folder(tx);
}

fn export_pdf_action(s: &mut State, tx: &mut Tx) {
    crate::start_export(s, ExportFormat::Pdf, tx);
}

fn export_word_action(s: &mut State, tx: &mut Tx) {
    crate::start_export(s, ExportFormat::Word, tx);
}

fn export_markdown_action(s: &mut State, tx: &mut Tx) {
    crate::start_export(s, ExportFormat::Markdown, tx);
}

fn trash_action(s: &mut State, _tx: &mut Tx) {
    if s.screen == Screen::Editor && s.notes.get(s.active).is_some() {
        s.trash_active();
    }
}

fn palette_action(s: &mut State, _tx: &mut Tx) {
    if s.palette_open {
        s.palette_open = false;
    } else {
        crate::open_palette(s);
    }
}

fn home_action(s: &mut State, _tx: &mut Tx) {
    s.go_home();
}

fn sidebar_action(s: &mut State, _tx: &mut Tx) {
    s.sidebar_open = !s.sidebar_open;
}

fn compare_action(s: &mut State, _tx: &mut Tx) {
    if s.comparison.is_some() {
        s.close_comparison();
    } else if s.screen == Screen::Editor {
        s.toggle_comparison();
    }
}

fn stash_action(s: &mut State, tx: &mut Tx) {
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        s.stash_toggle(tx);
    }
}

fn next_note_action(s: &mut State, _tx: &mut Tx) {
    s.cycle_note(true);
}

fn previous_note_action(s: &mut State, _tx: &mut Tx) {
    s.cycle_note(false);
}

fn ask_matilde_action(s: &mut State, tx: &mut Tx) {
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        s.ask_matilde_shortcut(tx);
    }
}

fn add_comment_action(s: &mut State, tx: &mut Tx) {
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        s.add_comment_shortcut(tx);
    }
}

fn read_it_back_action(s: &mut State, tx: &mut Tx) {
    if s.proof.open {
        crate::proof::close(s, tx);
    } else if s.screen == Screen::Editor && !s.notes.is_empty() {
        crate::proof::open(s, tx);
    }
}

fn branch_action(s: &mut State, _tx: &mut Tx) {
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        s.branch_active();
    }
}

fn another_version_action(s: &mut State, tx: &mut Tx) {
    if s.screen == Screen::Editor && !s.notes.is_empty() {
        crate::versions::try_another_version(s, tx, None);
    }
}

fn previous_version_action(s: &mut State, tx: &mut Tx) {
    crate::versions::flip_at_caret(s, tx, -1);
}

fn next_version_action(s: &mut State, tx: &mut Tx) {
    crate::versions::flip_at_caret(s, tx, 1);
}

fn writing_session_action(s: &mut State, tx: &mut Tx) {
    if s.session.is_active() {
        s.end_writing_session(tx);
    } else if s.screen == Screen::Editor && !s.notes.is_empty() {
        s.session.open_setup();
    }
}

fn week_action(s: &mut State, _tx: &mut Tx) {
    s.open_writing_week();
}

fn share_action(s: &mut State, _tx: &mut Tx) {
    s.open_share();
}

fn feedback_action(s: &mut State, _tx: &mut Tx) {
    s.open_feedback();
}

fn bold_action(s: &mut State, _tx: &mut Tx) {
    edit_body(s, |edit| crate::editor_rules::toggle_wrap(edit, "**"));
}

fn italic_action(s: &mut State, _tx: &mut Tx) {
    edit_body(s, |edit| crate::editor_rules::toggle_wrap(edit, "*"));
}

fn inline_code_action(s: &mut State, _tx: &mut Tx) {
    edit_body(s, |edit| crate::editor_rules::toggle_wrap(edit, "`"));
}

fn heading_action(s: &mut State, level: usize) {
    edit_body(s, |edit| {
        transform_block(edit, |line, _| heading_line(line, level));
    });
}

fn heading_1_action(s: &mut State, _tx: &mut Tx) {
    heading_action(s, 1);
}
fn heading_2_action(s: &mut State, _tx: &mut Tx) {
    heading_action(s, 2);
}
fn heading_3_action(s: &mut State, _tx: &mut Tx) {
    heading_action(s, 3);
}
fn heading_4_action(s: &mut State, _tx: &mut Tx) {
    heading_action(s, 4);
}
fn heading_5_action(s: &mut State, _tx: &mut Tx) {
    heading_action(s, 5);
}
fn heading_6_action(s: &mut State, _tx: &mut Tx) {
    heading_action(s, 6);
}

fn bullet_list_action(s: &mut State, _tx: &mut Tx) {
    edit_body(s, |edit| {
        transform_block(edit, |line, _| bullet_line(line));
    });
}

fn numbered_list_action(s: &mut State, _tx: &mut Tx) {
    edit_body(s, |edit| {
        transform_block(edit, |line, _| numbered_line(line));
    });
}

fn checklist_action(s: &mut State, _tx: &mut Tx) {
    edit_body(s, |edit| {
        transform_block(edit, |line, _| checklist_line(line));
    });
}

fn quote_action(s: &mut State, _tx: &mut Tx) {
    edit_body(s, |edit| {
        transform_block(edit, |line, _| quote_line(line));
    });
}

fn code_block_action(s: &mut State, _tx: &mut Tx) {
    edit_body(s, toggle_code_block);
}

// ---------------------------------------------------------------------------
// Markdown formatting
// ---------------------------------------------------------------------------

/// Edit the focused editor: the comparison pane while its body has focus, otherwise the open
/// note in the editor screen. Saves immediately and keeps undo in one step.
fn edit_body(s: &mut State, transform: impl FnOnce(&mut TextEdit)) {
    let comparison_focused = s.comparison.as_ref().is_some_and(|comparison| comparison.body.focused);
    if comparison_focused {
        if let Some(comparison) = s.comparison.as_mut() {
            transform(&mut comparison.body);
        }
        s.flush_comparison();
        return;
    }
    if s.screen != Screen::Editor || s.notes.is_empty() {
        return;
    }
    if let Some(note) = s.notes.get_mut(s.active) {
        transform(&mut note.body);
    }
    s.flush_active();
}

fn block_bounds(text: &str, start: usize, end: usize) -> (usize, usize) {
    let start = start.min(text.len());
    let end = end.min(text.len());
    let block_start = text[..start].rfind('\n').map(|index| index + 1).unwrap_or(0);
    let effective_end =
        if end > start && end > 0 && text.as_bytes()[end - 1] == b'\n' { end - 1 } else { end };
    let block_end = text[effective_end..]
        .find('\n')
        .map(|index| effective_end + index)
        .unwrap_or(text.len());
    (block_start, block_end)
}

fn transform_block(edit: &mut TextEdit, transform: impl Fn(&str, usize) -> String) {
    let (anchor, focus) = edit.range();
    let (selection_start, selection_end) = if anchor <= focus { (anchor, focus) } else { (focus, anchor) };
    let text = edit.text.clone();
    let (block_start, block_end) = block_bounds(&text, selection_start, selection_end);
    let block = &text[block_start..block_end];
    let mut changed = false;
    let lines: Vec<String> = block
        .split('\n')
        .enumerate()
        .map(|(index, line)| {
            let output = transform(line, index);
            if output != line {
                changed = true;
            }
            output
        })
        .collect();
    if !changed {
        return;
    }
    let new_block = lines.join("\n");
    edit.set_selection(block_start, block_end);
    edit.insert(&new_block);
    let new_end = block_start + new_block.len();
    if selection_start == selection_end {
        edit.set_selection(new_end, new_end);
    } else {
        edit.set_selection(block_start, new_end);
    }
}

fn split_indent(line: &str) -> (&str, &str) {
    let indent = leading_indent(line).min(line.len());
    let (leading, rest) = line.split_at(indent);
    (leading, rest)
}

fn heading_line(line: &str, level: usize) -> String {
    let (indent, rest) = split_indent(line);
    if let Some((existing, prefix_len)) = parse_heading(rest) {
        if existing == level {
            return format!("{indent}{}", &rest[prefix_len..]);
        }
        return format!("{indent}{} {}", "#".repeat(level), &rest[prefix_len..]);
    }
    format!("{indent}{} {rest}", "#".repeat(level))
}

fn bullet_line(line: &str) -> String {
    let (indent, rest) = split_indent(line);
    if let Some((_, prefix_len, _)) = parse_checklist(rest) {
        return format!("{indent}- {}", &rest[prefix_len..]);
    }
    if let Some((_, prefix_len)) = parse_bullet_list(rest) {
        return format!("{indent}{}", &rest[prefix_len..]);
    }
    if let Some((_, prefix_len)) = parse_numbered_list(rest) {
        return format!("{indent}- {}", &rest[prefix_len..]);
    }
    format!("{indent}- {rest}")
}

fn numbered_line(line: &str) -> String {
    let (indent, rest) = split_indent(line);
    if let Some((_, prefix_len, _)) = parse_checklist(rest) {
        return format!("{indent}1. {}", &rest[prefix_len..]);
    }
    if let Some((_, prefix_len)) = parse_bullet_list(rest) {
        return format!("{indent}1. {}", &rest[prefix_len..]);
    }
    if let Some((_, prefix_len)) = parse_numbered_list(rest) {
        return format!("{indent}{}", &rest[prefix_len..]);
    }
    format!("{indent}1. {rest}")
}

fn checklist_line(line: &str) -> String {
    let (indent, rest) = split_indent(line);
    if let Some((_, prefix_len, _)) = parse_checklist(rest) {
        return format!("{indent}{}", &rest[prefix_len..]);
    }
    if let Some((_, prefix_len)) = parse_bullet_list(rest) {
        return format!("{indent}- [ ] {}", &rest[prefix_len..]);
    }
    if let Some((_, prefix_len)) = parse_numbered_list(rest) {
        return format!("{indent}- [ ] {}", &rest[prefix_len..]);
    }
    format!("{indent}- [ ] {rest}")
}

fn quote_line(line: &str) -> String {
    let (indent, rest) = split_indent(line);
    if let Some(prefix_len) = parse_blockquote(rest) {
        return format!("{indent}{}", &rest[prefix_len..]);
    }
    format!("{indent}> {rest}")
}

fn enclosing_fence(text: &str, selection_start: usize, selection_end: usize) -> Option<(usize, usize)> {
    let fence = "```";
    let mut open: Option<usize> = None;
    let mut cursor = 0usize;
    for line in text.split('\n') {
        let start = cursor;
        let end = start + line.len();
        if line.trim_start().starts_with(fence) {
            match open.take() {
                Some(open_start) => {
                    if selection_start >= open_start && selection_end <= end {
                        return Some((open_start, end));
                    }
                }
                None => open = Some(start),
            }
        }
        cursor = end + 1;
    }
    None
}

fn toggle_code_block(edit: &mut TextEdit) {
    let (anchor, focus) = edit.range();
    let (selection_start, selection_end) = if anchor <= focus { (anchor, focus) } else { (focus, anchor) };
    let text = edit.text.clone();
    if let Some((fence_start, fence_end)) = enclosing_fence(&text, selection_start, selection_end) {
        let block = &text[fence_start..fence_end];
        let lines: Vec<&str> = block.split('\n').collect();
        if lines.len() >= 2 {
            let inner = lines[1..lines.len() - 1].join("\n");
            let mut offset = selection_start.saturating_sub(fence_start + 4);
            offset = offset.min(inner.len());
            while offset > 0 && !inner.is_char_boundary(offset) {
                offset -= 1;
            }
            edit.set_selection(fence_start, fence_end);
            edit.insert(&inner);
            if selection_start == selection_end {
                edit.set_selection(fence_start + offset, fence_start + offset);
            } else {
                edit.set_selection(fence_start, fence_start + inner.len());
            }
            return;
        }
    }
    let (block_start, block_end) = block_bounds(&text, selection_start, selection_end);
    let block = &text[block_start..block_end];
    let fence = "```";
    let new_block = format!("{fence}\n{block}\n{fence}");
    edit.set_selection(block_start, block_end);
    edit.insert(&new_block);
    let new_end = block_start + new_block.len();
    if selection_start == selection_end {
        let caret = block_start + 4;
        edit.set_selection(caret, caret);
    } else {
        edit.set_selection(block_start, new_end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library;
    use std::collections::HashSet;

    fn find<'a>(items: &'a [MenuItem<State>], id: &str) -> &'a MenuItem<State> {
        fn walk<'a>(items: &'a [MenuItem<State>], id: &str) -> Option<&'a MenuItem<State>> {
            for item in items {
                if item.item_id() == id || item.title() == id {
                    return Some(item);
                }
                if let Some(children) = item.children() {
                    if let Some(found) = walk(children, id) {
                        return Some(found);
                    }
                }
            }
            None
        }
        walk(items, id).unwrap_or_else(|| panic!("missing menu item {id}"))
    }

    fn invoke(state: &mut State, id: &str) {
        let items = menu_items();
        let item = find(&items, id);
        let mut tx = Tx::default();
        assert!(item.invoke(state, &mut tx));
    }

    #[test]
    fn the_menu_table_has_unique_ids_and_no_duplicate_shortcuts() {
        fn collect(items: &[MenuItem<State>], ids: &mut HashSet<String>, shortcuts: &mut HashSet<String>) {
            for item in items {
                if !item.is_separator() {
                    assert!(ids.insert(item.item_id().to_string()), "duplicate id {}", item.item_id());
                }
                if let Some(shortcut) = item.key_equivalent_shortcut() {
                    assert!(
                        shortcuts.insert(shortcut.to_string()),
                        "duplicate shortcut {shortcut} on {}",
                        item.title()
                    );
                    assert!(item.is_keys_first(), "{} should let the window see its keys first", item.title());
                }
                if let Some(children) = item.children() {
                    collect(children, ids, shortcuts);
                }
            }
        }
        let items = menu_items();
        let mut ids = HashSet::new();
        let mut shortcuts = HashSet::new();
        collect(&items, &mut ids, &mut shortcuts);
        for expected in [
            "settings",
            "file-new-note",
            "file-new-window",
            "file-open-in-new-window",
            "file-new-folder",
            "file-import",
            "file-share-feedback",
            "file-export-pdf",
            "file-rename",
            "file-duplicate",
            "file-trash",
            "format-bold",
            "format-italic",
            "format-heading-1",
            "format-bullet-list",
            "format-checklist",
            "format-quote",
            "format-code-block",
            "view-home",
            "view-sidebar",
            "view-compare",
            "view-stash",
            "view-next-note",
            "view-previous-note",
            "help-feedback",
        ] {
            assert!(ids.contains(expected), "missing {expected}");
        }
        // Command-Backspace stays available to text editors; the menu item never claims it.
        assert!(find(&items, "file-trash").key_equivalent_shortcut().is_none());
        assert_eq!(
            find(&items, "settings").key_equivalent_shortcut().unwrap().to_string(),
            shortcut("cmd+,").to_string()
        );
        assert_eq!(find(&items, "view-next-note").key_equivalent_shortcut().unwrap().to_string(), shortcut("ctrl+cmd+down").to_string());
        assert_eq!(find(&items, "view-previous-note").key_equivalent_shortcut().unwrap().to_string(), shortcut("ctrl+cmd+up").to_string());
    }

    fn sample_editor() -> State {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.active = 0;
        state.notes[0].body = TextEdit::new("A quiet morning.").with_return_inserts_newline(true);
        state.notes[0].body.set_selection(2, 7);
        state
    }

    #[test]
    fn format_items_edit_the_open_note_as_markdown() {
        let mut state = sample_editor();
        invoke(&mut state, "format-bold");
        assert_eq!(state.notes[0].body.text, "A **quiet** morning.");

        let mut state = sample_editor();
        state.notes[0].body = TextEdit::new("First line\nSecond line").with_return_inserts_newline(true);
        state.notes[0].body.set_selection(0, 0);
        invoke(&mut state, "format-heading-2");
        assert_eq!(state.notes[0].body.text, "## First line\nSecond line");
        invoke(&mut state, "format-heading-2");
        assert_eq!(state.notes[0].body.text, "First line\nSecond line");

        invoke(&mut state, "format-bullet-list");
        assert_eq!(state.notes[0].body.text, "- First line\nSecond line");
        invoke(&mut state, "format-checklist");
        assert!(state.notes[0].body.text.starts_with("- [ ] First line"));
        invoke(&mut state, "format-quote");
        assert!(state.notes[0].body.text.starts_with("> - [ ] First line"));
        invoke(&mut state, "format-code-block");
        assert!(state.notes[0].body.text.starts_with("```\n"));
        invoke(&mut state, "format-code-block");
        assert!(!state.notes[0].body.text.starts_with("```"));
    }

    #[test]
    fn navigation_and_view_items_work_from_the_menu() {
        let mut state = sample_editor();
        let sidebar = state.sidebar_open;
        invoke(&mut state, "view-sidebar");
        assert_eq!(state.sidebar_open, !sidebar);
        invoke(&mut state, "view-compare");
        assert!(state.comparison.is_some());
        invoke(&mut state, "view-compare");
        assert!(state.comparison.is_none());
        invoke(&mut state, "view-home");
        assert_eq!(state.screen, Screen::Home);
        invoke(&mut state, "settings");
        assert!(state.assist.settings.open);
    }

    #[test]
    fn file_items_open_the_small_dialogs() {
        let mut state = sample_editor();
        invoke(&mut state, "file-new-folder");
        assert!(matches!(state.library.dialog, Some(library::LibraryDialog::NewFolder { .. })));
        state.close_library_dialog();
        invoke(&mut state, "file-rename");
        assert!(matches!(state.library.dialog, Some(library::LibraryDialog::RenameNote { .. })));
    }
}
