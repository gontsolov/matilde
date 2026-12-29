//! Markdown keyboard editing rules for Matilde's Rune body editor:
//! - ⌘B / ⌘I bold & italic toggling
//! - Smart Return (bullet, numbered, checklist, blockquote continuation + empty-item exit + fence awareness)
//! - Smart Backspace (cleanly deletes heading `# ` / empty list prefixes without leaving `#` behind)
//! - Tab / Shift+Tab (nested list indentation and outdentation)

use rune::{Key, KeyEvent, TextEdit};

use crate::markdown::{
    leading_indent, parse_blockquote, parse_bullet_list, parse_checklist, parse_heading,
    parse_numbered_list,
};

/// Handle a key event on the Markdown body `TextEdit`.
/// Returns `true` when the key was handled here, or `false` to let Rune's built-in text input
/// handle it (including normal `Return` -> newline via `.return_inserts_newline(true)`).
pub fn handle_editor_key(edit: &mut TextEdit, ev: &KeyEvent) -> bool {
    if ev.is_command('b') && !ev.mods.shift && !ev.mods.alt {
        toggle_wrap(edit, "**");
        return true;
    }
    if ev.is_command('i') && !ev.mods.shift && !ev.mods.alt {
        toggle_wrap(edit, "*");
        return true;
    }

    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }

    match ev.key {
        Key::Enter if !ev.mods.shift => handle_return(edit),
        Key::Backspace if !ev.mods.shift => handle_backspace(edit),
        Key::Tab => handle_tab(edit, ev.mods.shift),
        _ => false,
    }
}

/// Apply a single undoable text replacement `range -> replacement` and place the selection.
fn apply_edit(
    edit: &mut TextEdit,
    start: usize,
    end: usize,
    replacement: &str,
    new_anchor: usize,
    new_focus: usize,
) {
    edit.set_selection(start, end);
    edit.insert(replacement);
    edit.set_selection(new_anchor, new_focus);
}

/// Toggle an inline delimiter (`**` or `*`) around the active selection or current word.
pub fn toggle_wrap(edit: &mut TextEdit, delim: &str) {
    let (mut start, mut end) = edit.range();
    let dlen = delim.len();

    // If collapsed, expand to surrounding non-whitespace word if any.
    if start == end {
        let (ws, we) = word_bounds_at(&edit.text, start);
        if ws < we {
            start = ws;
            end = we;
        }
    }

    let text = edit.text.as_str();

    // Case 1: Delimiters sit immediately outside the selection.
    if start >= dlen
        && end + dlen <= text.len()
        && text.is_char_boundary(start - dlen)
        && text.is_char_boundary(end + dlen)
        && &text[start - dlen..start] == delim
        && &text[end..end + dlen] == delim
    {
        let inner = text[start..end].to_string();
        let new_start = start - dlen;
        let new_end = new_start + inner.len();
        apply_edit(edit, start - dlen, end + dlen, &inner, new_start, new_end);
        return;
    }

    // Case 2: Selection itself starts and ends with the delimiter.
    if end - start >= dlen * 2
        && text[start..end].starts_with(delim)
        && text[start..end].ends_with(delim)
    {
        let inner = text[start + dlen..end - dlen].to_string();
        let new_end = start + inner.len();
        apply_edit(edit, start, end, &inner, start, new_end);
        return;
    }

    // Case 3: Wrap selection (or insert empty pair with caret inside).
    let selected = text[start..end].to_string();
    let wrapped = format!("{delim}{selected}{delim}");
    let new_start = start + dlen;
    let new_end = new_start + selected.len();
    apply_edit(edit, start, end, &wrapped, new_start, new_end);
}

fn word_bounds_at(text: &str, byte: usize) -> (usize, usize) {
    let mut start = byte;
    while start > 0 {
        let prev = text[..start].chars().next_back().unwrap();
        if prev.is_whitespace() || prev == '*' || prev == '`' || prev == '[' || prev == ']' {
            break;
        }
        start -= prev.len_utf8();
    }
    let mut end = byte;
    while end < text.len() {
        let next = text[end..].chars().next().unwrap();
        if next.is_whitespace() || next == '*' || next == '`' || next == '[' || next == ']' {
            break;
        }
        end += next.len_utf8();
    }
    (start, end)
}

fn is_inside_code_fence(text: &str, line_idx: usize) -> bool {
    let mut in_fence = false;
    for (i, line) in text.split('\n').enumerate() {
        if i == line_idx {
            return in_fence;
        }
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
    }
    false
}

fn handle_return(edit: &mut TextEdit) -> bool {
    let (sel_start, sel_end) = edit.range();
    if sel_start != sel_end {
        return false;
    }

    let line_idx = edit.line_of_byte(sel_start);
    if is_inside_code_fence(&edit.text, line_idx) {
        return false;
    }

    let line_range = edit.line_range(line_idx);
    let line = &edit.text[line_range.clone()];
    let rel_caret = sel_start - line_range.start;

    // Checklist: `<indent>- [ ] ` or `<indent>- [x] `
    if let Some((indent, marker_end, _checked)) = parse_checklist(line) {
        if rel_caret < marker_end {
            return false;
        }
        if line[marker_end..].trim().is_empty() {
            // Exit empty checklist item cleanly.
            apply_edit(edit, line_range.start, line_range.end, "", line_range.start, line_range.start);
        } else {
            let bullet = &line[indent..indent + 1]; // `-` or `*`
            let prefix = format!("\n{}{bullet} [ ] ", &line[..indent]);
            let caret = sel_start + prefix.len();
            apply_edit(edit, sel_start, sel_start, &prefix, caret, caret);
        }
        return true;
    }

    // Bullet list: `<indent>- ` or `<indent>* `
    if let Some((_indent, marker_end)) = parse_bullet_list(line) {
        if rel_caret < marker_end {
            return false;
        }
        if line[marker_end..].trim().is_empty() {
            apply_edit(edit, line_range.start, line_range.end, "", line_range.start, line_range.start);
        } else {
            let prefix = format!("\n{}", &line[..marker_end]);
            let caret = sel_start + prefix.len();
            apply_edit(edit, sel_start, sel_start, &prefix, caret, caret);
        }
        return true;
    }

    // Numbered list: `<indent>1. `
    if let Some((indent, marker_end)) = parse_numbered_list(line) {
        if rel_caret < marker_end {
            return false;
        }
        if line[marker_end..].trim().is_empty() {
            apply_edit(edit, line_range.start, line_range.end, "", line_range.start, line_range.start);
        } else {
            let num_str = &line[indent..marker_end - 2];
            let next_num = num_str.parse::<u64>().unwrap_or(1).saturating_add(1);
            let prefix = format!("\n{}{next_num}. ", &line[..indent]);
            let caret = sel_start + prefix.len();
            apply_edit(edit, sel_start, sel_start, &prefix, caret, caret);
        }
        return true;
    }

    // Blockquote: `> `
    if let Some(marker_end) = parse_blockquote(line) {
        if rel_caret < marker_end {
            return false;
        }
        if line[marker_end..].trim().is_empty() {
            apply_edit(edit, line_range.start, line_range.end, "", line_range.start, line_range.start);
        } else {
            let prefix = "\n> ";
            let caret = sel_start + prefix.len();
            apply_edit(edit, sel_start, sel_start, prefix, caret, caret);
        }
        return true;
    }

    // Let Rune's `.return_inserts_newline(true)` insert a plain newline.
    false
}

fn handle_backspace(edit: &mut TextEdit) -> bool {
    let (sel_start, sel_end) = edit.range();
    if sel_start != sel_end {
        return false;
    }

    let line_idx = edit.line_of_byte(sel_start);
    if is_inside_code_fence(&edit.text, line_idx) {
        return false;
    }

    let line_range = edit.line_range(line_idx);
    let line = &edit.text[line_range.clone()];
    let rel_caret = sel_start - line_range.start;

    // Heading: backspacing right after `# ` (whether empty or before text) removes the entire `# `
    // prefix so a bare `#` is never left behind.
    if let Some((_level, prefix_len)) = parse_heading(line) {
        if rel_caret == prefix_len {
            apply_edit(
                edit,
                line_range.start,
                line_range.start + prefix_len,
                "",
                line_range.start,
                line_range.start,
            );
            return true;
        }
    }

    // Empty checklist / bullet / numbered / quote prefix right before caret: delete prefix cleanly.
    let prefix_end = parse_checklist(line)
        .map(|(indent, end, _)| (indent, end))
        .or_else(|| parse_bullet_list(line))
        .or_else(|| parse_numbered_list(line))
        .or_else(|| parse_blockquote(line).map(|end| (0, end)));

    if let Some((indent, marker_end)) = prefix_end {
        if rel_caret == marker_end && line[marker_end..].is_empty() {
            if indent >= 2 {
                // Outdent by 2 spaces first.
                let new_caret = sel_start - 2;
                apply_edit(
                    edit,
                    line_range.start,
                    line_range.start + 2,
                    "",
                    new_caret,
                    new_caret,
                );
            } else {
                // Remove the whole prefix.
                apply_edit(
                    edit,
                    line_range.start,
                    line_range.start + marker_end,
                    "",
                    line_range.start,
                    line_range.start,
                );
            }
            return true;
        }
    }

    false
}

fn handle_tab(edit: &mut TextEdit, shift: bool) -> bool {
    let (sel_start, sel_end) = edit.range();
    let line_idx = edit.line_of_byte(sel_start);
    if is_inside_code_fence(&edit.text, line_idx) {
        return false;
    }

    let line_range = edit.line_range(line_idx);
    let line = &edit.text[line_range.clone()];

    let is_list = parse_checklist(line).is_some()
        || parse_bullet_list(line).is_some()
        || parse_numbered_list(line).is_some();
    if !is_list {
        return false;
    }

    if shift {
        let indent = leading_indent(line);
        if indent == 0 {
            return true;
        }
        let remove = if line.starts_with("  ") { 2 } else { 1 };
        let new_start = sel_start.saturating_sub(remove).max(line_range.start);
        let new_end = sel_end.saturating_sub(remove).max(line_range.start);
        apply_edit(
            edit,
            line_range.start,
            line_range.start + remove,
            "",
            new_start,
            new_end,
        );
    } else {
        apply_edit(
            edit,
            line_range.start,
            line_range.start,
            "  ",
            sel_start + 2,
            sel_end + 2,
        );
    }
    true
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

    #[test]
    fn cmd_b_toggles_bold_on_selection_and_word() {
        let mut edit = TextEdit::new("hello world");
        edit.set_selection(6, 11);
        assert!(handle_editor_key(
            &mut edit,
            &KeyEvent {
                key: Key::Command('b'),
                mods: Mods::CMD,
            }
        ));
        assert_eq!(edit.text, "hello **world**");
        assert_eq!(edit.range(), (8, 13));

        // Toggle again removes bold.
        assert!(handle_editor_key(
            &mut edit,
            &KeyEvent {
                key: Key::Command('b'),
                mods: Mods::CMD,
            }
        ));
        assert_eq!(edit.text, "hello world");
        assert_eq!(edit.range(), (6, 11));
    }

    #[test]
    fn return_continues_and_exits_lists_and_checklists() {
        let mut edit = TextEdit::new("- [x] Ship Milestone 1");
        let end = edit.text.len();
        edit.set_caret(end);
        assert!(handle_editor_key(&mut edit, &key(Key::Enter)));
        assert_eq!(edit.text, "- [x] Ship Milestone 1\n- [ ] ");

        // Pressing Enter again on the empty item exits the list.
        assert!(handle_editor_key(&mut edit, &key(Key::Enter)));
        assert_eq!(edit.text, "- [x] Ship Milestone 1\n");
    }

    #[test]
    fn return_increments_numbered_list_without_overflow() {
        let mut edit = TextEdit::new("1. First");
        edit.set_caret(8);
        assert!(handle_editor_key(&mut edit, &key(Key::Enter)));
        assert_eq!(edit.text, "1. First\n2. ");
    }

    #[test]
    fn backspace_removes_heading_prefix_cleanly() {
        let mut edit = TextEdit::new("## Heading");
        edit.set_caret(3); // right after `## `
        assert!(handle_editor_key(&mut edit, &key(Key::Backspace)));
        assert_eq!(edit.text, "Heading");
        assert_eq!(edit.range(), (0, 0));
    }

    #[test]
    fn tab_and_shift_tab_nest_and_unnest_lists() {
        let mut edit = TextEdit::new("- Child item");
        edit.set_caret(12);
        assert!(handle_editor_key(&mut edit, &key(Key::Tab)));
        assert_eq!(edit.text, "  - Child item");
        assert_eq!(edit.range(), (14, 14));

        assert!(handle_editor_key(
            &mut edit,
            &KeyEvent {
                key: Key::Tab,
                mods: Mods::SHIFT,
            }
        ));
        assert_eq!(edit.text, "- Child item");
        assert_eq!(edit.range(), (12, 12));
    }

    #[test]
    fn plain_paragraph_return_falls_through_to_rune_newline() {
        let mut edit = TextEdit::new("Just a paragraph.");
        edit.set_caret(17);
        assert!(!handle_editor_key(&mut edit, &key(Key::Enter)));
    }
}
