//! What a ⌘K result matched: the words to mark in its title, or the passage inside the note.

use std::ops::Range;

/// Characters kept before a match, so it reads in context and never runs off the row.
const LEAD: usize = 28;
/// Enough to fill the row after the match.
const TAIL: usize = 110;

/// Text with the part that matched marked, in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matched {
    pub text: String,
    pub range: Range<usize>,
}

/// First place `query` (already lowercased) appears in `text`, ignoring case, as a byte range of
/// `text` itself. Lowercasing a copy would move offsets for letters like "İ".
pub fn find(text: &str, query: &str) -> Option<Range<usize>> {
    let first = query.chars().next()?;
    text.char_indices().find_map(|(start, c)| {
        if c != first && c.to_lowercase().next() != Some(first) {
            return None;
        }
        let mut wanted = query.chars().peekable();
        for (at, c) in text[start..].char_indices() {
            for lower in c.to_lowercase() {
                if wanted.next_if_eq(&lower).is_none() {
                    // A letter that lowers to several characters may finish the query early.
                    return wanted.peek().is_none().then(|| start..start + at + c.len_utf8());
                }
            }
            if wanted.peek().is_none() {
                return Some(start..start + at + c.len_utf8());
            }
        }
        None
    })
}

/// The first passage of a note that contains `query`, as it reads on the page. When only the
/// Markdown itself matches, such as a link's address, that is what the passage shows.
pub fn passage(body: &str, query: &str, plain: impl Fn(&str) -> String) -> Option<Matched> {
    let mut hidden = None;
    for line in body.lines() {
        if find(line, query).is_none() {
            continue;
        }
        if let Some(found) = excerpt(&plain(line), query) {
            return Some(found);
        }
        if hidden.is_none() {
            hidden = excerpt(line, query);
        }
    }
    hidden
}

/// One line around the match, starting at a word.
pub fn excerpt(line: &str, query: &str) -> Option<Matched> {
    let line = line.trim();
    let found = find(line, query)?;
    let lead = line[..found.start].char_indices().rev().nth(LEAD).map_or(0, |(at, _)| at);
    let start = if lead == 0 {
        0
    } else {
        // Step to the next word, unless the text before the match is one long word.
        line[lead..found.start].find(' ').map_or(lead, |space| lead + space + 1)
    };
    let end = line[found.end..].char_indices().nth(TAIL).map_or(line.len(), |(at, _)| found.end + at);
    let mark = if start > 0 { "…" } else { "" };
    let shift = |at: usize| at - start + mark.len();
    Some(Matched {
        range: shift(found.start)..shift(found.end),
        text: format!("{mark}{}", &line[start..end]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_ignoring_case_without_moving_offsets() {
        assert_eq!(find("EDIT-31 scratch", "edit"), Some(0..4));
        assert_eq!(find("İİ Édit", "édit"), Some(5..10));
        assert_eq!(find("credit", "edit"), Some(2..6));
        assert_eq!(find("aab", "ab"), Some(1..3));
        assert_eq!(find("edi", "edit"), None);
        assert_eq!(find("edit", ""), None);
    }

    #[test]
    fn passages_keep_the_match_near_the_start() {
        let long = format!("{} the Editor of all things {}", "word ".repeat(40), "tail ".repeat(60));
        let found = excerpt(&long, "editor").unwrap();
        assert_eq!(&found.text[found.range.clone()], "Editor");
        assert!(found.text.starts_with("…word "));
        assert!(found.range.start < 40 && found.text.chars().count() < 160);
        let short = excerpt("  An edit", "edit").unwrap();
        assert_eq!((short.text.as_str(), short.range), ("An edit", 3..7));
        let unbroken = excerpt(&format!("{}edit", "é".repeat(90)), "edit").unwrap();
        assert_eq!(&unbroken.text[unbroken.range.clone()], "edit");
    }

    #[test]
    fn passages_prefer_what_the_page_shows() {
        let plain = |line: &str| line.replace("(edit.png)", "");
        let body = "[a](edit.png)\nMy edit";
        assert_eq!(passage(body, "edit", plain).unwrap().text, "My edit");
        assert_eq!(passage("[a](edit.png)", "edit", plain).unwrap().text, "[a](edit.png)");
        assert_eq!(passage("nothing", "edit", plain), None);
    }
}
