//! What spell checking leaves alone in the writing: fenced and inline code, link destinations,
//! bare URLs and image references. Computing these ranges is cached per text revision so a frame
//! that only draws the page does no scanning.

use std::cell::RefCell;
use std::ops::Range;

use rune::TextEdit;

use crate::links;
use crate::pane::text_fingerprint;

/// Byte ranges of `text` to exclude from spell checking, in order.
pub fn skip_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut in_fence = false;
    let mut offset = 0usize;
    for raw_line in text.split('\n') {
        let line_start = offset;
        let line_end = line_start + raw_line.len();
        offset = line_end + 1;
        if raw_line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            if line_start < line_end {
                ranges.push(line_start..line_end);
            }
            continue;
        }
        if in_fence {
            if line_start < line_end {
                ranges.push(line_start..line_end);
            }
            continue;
        }
        if raw_line.is_empty() {
            continue;
        }
        scan_line(raw_line, line_start, &mut ranges);
    }
    ranges.sort_by_key(|range| range.start);
    ranges
}

fn scan_line(line: &str, line_start: usize, ranges: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        // Inline code: `...` (non-empty).
        if bytes[i] == b'`' {
            if let Some(rel) = line[i + 1..].find('`') {
                let close = i + 1 + rel;
                if close > i + 1 {
                    ranges.push(line_start + i..line_start + close + 1);
                    i = close + 1;
                    continue;
                }
            }
        }
        // Images: `![alt](reference)` is not prose at all.
        if bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[') {
            if let Some((_, url_end)) = links::link_at_bracket(line, i + 1) {
                ranges.push(line_start + i..line_start + url_end + 1);
                i = url_end + 1;
                continue;
            }
        }
        // Links: `[label](url)` — the label is prose, the destination is not.
        if bytes[i] == b'[' && (i == 0 || bytes[i - 1] != b'!') {
            if let Some((label_end, url_end)) = links::link_at_bracket(line, i) {
                ranges.push(line_start + label_end + 2..line_start + url_end + 1);
                i = url_end + 1;
                continue;
            }
        }
        // Bare URLs.
        if matches!(bytes[i], b'h' | b'H' | b'm' | b'M') {
            if let Some(end) = links::bare_url_end(line, i) {
                ranges.push(line_start + i..line_start + end);
                i = end;
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
}

struct Cache {
    rev: u64,
    len: usize,
    fingerprint: u64,
    ranges: Vec<Range<usize>>,
}

thread_local! {
    static CACHE: RefCell<Option<Cache>> = const { RefCell::new(None) };
}

/// [`skip_ranges`] for `edit`, recomputed only when its text revision changes.
pub fn skipped(edit: &TextEdit) -> Vec<Range<usize>> {
    let rev = edit.content_revision();
    let len = edit.text.len();
    let fingerprint = text_fingerprint(&edit.text);
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(entry) = cache.as_ref() {
            if entry.rev == rev && entry.len == len && entry.fingerprint == fingerprint {
                return entry.ranges.clone();
            }
        }
        let mut ranges = skip_ranges(&edit.text);
        // Notes to yourself aren't proofread.
        ranges.extend(crate::gaps::gaps_in(&edit.text).into_iter().map(|gap| gap.range));
        ranges.sort_by_key(|range| range.start);
        *cache = Some(Cache { rev, len, fingerprint, ranges: ranges.clone() });
        ranges
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered(text: &str, part: &str) -> bool {
        let at = text.find(part).unwrap();
        skip_ranges(text)
            .iter()
            .any(|range| range.start <= at && at < range.end)
    }

    #[test]
    fn skips_fenced_and_inline_code() {
        let text = "Prose with `mispell` inline.\n```rust\nfn mispell() {}\n```\nMisspell stays.";
        assert!(covered(text, "mispell`"));
        assert!(covered(text, "fn mispell"));
        assert!(covered(text, "```rust"));
        assert!(!covered(text, "Misspell"));
    }

    #[test]
    fn skips_link_destinations_bare_urls_and_images() {
        let text = "See [Matilde](https://matilde.page/mispell) and https://example.com/a-b, then ![diagram](.assets/mispell.png) and Neighbour stays.";
        assert!(!covered(text, "Matilde"));
        assert!(covered(text, "https://matilde.page/mispell"));
        assert!(covered(text, "https://example.com/a-b"));
        assert!(covered(text, "![diagram](.assets/mispell.png)"));
        assert!(covered(text, "diagram"));
        assert!(!covered(text, "Neighbour"));
        assert!(!covered(text, "and https"));
    }

    #[test]
    fn unicode_offsets_stay_on_char_boundaries() {
        let text = "# Über **café** `naïve`\n- [ ] Done 🎉 [lien](https://ex.test/ü)";
        for range in skip_ranges(text) {
            assert!(text.is_char_boundary(range.start) && text.is_char_boundary(range.end), "{range:?}");
        }
    }

    #[test]
    fn cache_reuses_the_same_revision_until_an_edit() {
        let mut edit = TextEdit::new("check `code` and https://ex.test");
        let first = skipped(&edit);
        assert_eq!(first, skipped(&edit));
        let end = edit.text.len();
        edit.set_caret(end);
        edit.insert(" `more`");
        let next = skipped(&edit);
        assert_eq!(next.len(), first.len() + 1);
    }
}
