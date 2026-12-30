//! Lossless live Markdown styling and syntax concealment for Rune's `text_input`.
//!
//! Produces authored-byte `Span`s, `conceal` ranges, and `replace_ranges` without ever mutating
//! the underlying Markdown string.

use std::ops::Range;

use rune::{Color, Span};

use crate::divider::Divider;
use crate::theme::Paper;

/// Heading sizes (pt) matching the Mac app's Newsreader scale below the 31 pt document title.
const HEADING_SIZES: [f32; 6] = [27.0, 24.0, 21.5, 19.0, 19.0, 19.0];

#[derive(Debug, Default)]
pub struct StyledMarkdown {
    pub spans: Vec<Span>,
    pub conceal: Vec<Range<usize>>,
    pub replacements: Vec<(Range<usize>, String)>,
    pub checkboxes: Vec<Checkbox>,
    pub headings: Vec<Heading>,
    pub dividers: Vec<Divider>,
    /// Placeholders still to be written.
    pub gaps: Vec<crate::gaps::Gap>,
    lines: Vec<(Range<usize>, Option<Block>)>,
}

/// A heading with words in it, for the page's outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: usize,
    /// The heading's words in the note, without the `# `.
    pub range: Range<usize>,
    /// How it reads on the page.
    pub title: String,
}

/// What a line of writing is, for the space around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Paragraph,
    Heading(usize),
    List,
    Quote,
    Code,
    Divider,
    Image,
}

impl Block {
    /// Space above, below and between lines of the same kind, in ems of the writing size. The
    /// same scale as `Typography.spacing` in the Mac app.
    fn spacing(self) -> (f32, f32, Option<f32>) {
        match self {
            Block::Heading(1) => (2.0, 0.6, None),
            Block::Heading(2) => (1.6, 0.5, None),
            Block::Heading(3) => (1.3, 0.4, None),
            Block::Heading(_) => (1.1, 0.3, None),
            Block::Paragraph => (0.0, 0.85, Some(0.85)),
            Block::List => (0.0, 0.85, Some(0.3)),
            Block::Quote => (0.0, 0.85, Some(0.15)),
            Block::Code => (0.0, 0.85, Some(0.0)),
            Block::Divider => (1.0, 1.0, None),
            Block::Image => (0.0, 0.85, None),
        }
    }

    /// Space between two neighbouring blocks: the larger wish wins, like collapsing margins.
    fn gap(self, next: Block, text_size: f32) -> f32 {
        let (_, after, within) = self.spacing();
        let ems = match within {
            Some(within) if self == next => within,
            _ => after.max(next.spacing().0),
        };
        (ems * text_size).round()
    }
}

/// One checklist marker. `checklist::with_boxes` draws the box over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkbox {
    /// Line number, which identifies the box while it is on screen.
    pub line: usize,
    /// The whole `- [ ] ` marker.
    pub marker: Range<usize>,
    /// The byte between the brackets.
    pub mark: usize,
    pub checked: bool,
    /// Drawn faintly, with the rest of a softened paragraph.
    pub soft: bool,
}

/// Blank space shown in place of a checklist marker, wide enough for the box and its gap.
const CHECKBOX_SPACE: &str = "\u{2003}\u{2005}";

/// Analyze `text` into non-mutating visual spans, concealed syntax ranges, and marker
/// replacements. `caret` is the active selection `(start, end)` in UTF-8 bytes when focused.
#[allow(dead_code)]
pub fn style_markdown(text: &str, caret: Option<(usize, usize)>, paper: Paper) -> StyledMarkdown {
    style_markdown_with(text, caret, paper, 1.0)
}

/// Analyze like style_markdown, scaling every heading and code size by the writing text scale.
pub fn style_markdown_with(
    text: &str,
    caret: Option<(usize, usize)>,
    paper: Paper,
    scale: f32,
) -> StyledMarkdown {
    let scale = if scale.is_finite() { scale.clamp(0.5, 2.0) } else { 1.0 };
    let mut out = StyledMarkdown::default();
    if text.is_empty() {
        return out;
    }

    let mut in_fence = false;
    let mut offset = 0usize;
    // What each line is, for the space between them; None for an empty line.
    let mut blocks: Vec<(Range<usize>, Option<Block>)> = Vec::new();

    for (line, raw_line) in text.split('\n').enumerate() {
        let line_start = offset;
        let line_end = line_start + raw_line.len();
        let line_has_caret = caret.is_some_and(|(a, b)| a <= line_end && b >= line_start);

        let trimmed = raw_line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            blocks.push((line_start..line_end, Some(Block::Code)));
            if line_start < line_end {
                if !line_has_caret {
                    out.conceal.push(line_start..line_end);
                } else {
                    out.spans.push(
                        Span::new(line_start, line_end)
                            .mono()
                            .size(13.5 * scale)
                            .color(paper.muted.alpha(0.75)),
                    );
                }
            }
            offset = line_end + 1;
            continue;
        }

        if in_fence {
            blocks.push((line_start..line_end, Some(Block::Code)));
            if line_start < line_end {
                out.spans.push(
                    Span::new(line_start, line_end)
                        .mono()
                        .size(15.0 * scale)
                        .color(paper.ink)
                        .bg(paper.code_bg, 3.0),
                );
            }
            offset = line_end + 1;
            continue;
        }

        // A standalone image line: the image module shows the picture (or a quiet placeholder)
        // over the Markdown, so the line is left unstyled here.
        if parse_image_line(raw_line).is_some() {
            blocks.push((line_start..line_end, Some(Block::Image)));
            offset = line_end + 1;
            continue;
        }

        // Horizontal rule: `---`, `***`, or `___` (at least 3 chars, only whitespace otherwise).
        if is_horizontal_rule(raw_line) {
            blocks.push((line_start..line_end, Some(Block::Divider)));
            if !line_has_caret {
                replace_marker(&mut out, line_start..line_end, "\u{2003}");
                out.dividers.push(Divider { line, range: line_start..line_end, soft: false });
            } else {
                out.spans
                    .push(Span::new(line_start, line_end).color(paper.muted));
            }
            offset = line_end + 1;
            continue;
        }

        // Headings: `# `..`###### `
        if let Some((level, prefix_len)) = parse_heading(raw_line) {
            blocks.push((line_start..line_end, Some(Block::Heading(level))));
            let size = HEADING_SIZES[level - 1] * scale;
            let content_start = line_start + prefix_len;
            let has_text = !raw_line[prefix_len..].trim().is_empty();
            if has_text {
                // Conceal `# ` once the heading has text.
                out.conceal.push(line_start..content_start);
                out.headings.push(Heading {
                    level,
                    range: content_start..line_end,
                    title: crate::plain_line(raw_line),
                });
                out.spans.push(
                    Span::new(content_start, line_end)
                        .weight(600.0)
                        .size(size)
                        .color(paper.ink),
                );
                parse_inline(raw_line, line_start, prefix_len, paper, scale, &mut out);
            } else {
                // Empty heading: keep `# ` visible while typing, styled subtly.
                out.spans.push(
                    Span::new(line_start, content_start)
                        .weight(500.0)
                        .size(size)
                        .color(paper.muted.alpha(0.65)),
                );
            }
            offset = line_end + 1;
            continue;
        }

        // Blockquotes: `> `
        if let Some(prefix_len) = parse_blockquote(raw_line) {
            blocks.push((line_start..line_end, Some(Block::Quote)));
            let content_start = line_start + prefix_len;
            replace_marker(&mut out, line_start..content_start, "│ ");
            out.spans.push(
                Span::new(line_start, content_start)
                    .weight(500.0)
                    .color(paper.accent.alpha(0.75)),
            );
            if content_start < line_end {
                out.spans.push(
                    Span::new(content_start, line_end)
                        .italic()
                        .color(paper.muted),
                );
                parse_inline(raw_line, line_start, prefix_len, paper, scale, &mut out);
            }
            offset = line_end + 1;
            continue;
        }

        // Checklists: `<indent>- [ ] ` or `<indent>- [x] `
        if let Some((indent_len, marker_end, checked)) = parse_checklist(raw_line) {
            blocks.push((line_start..line_end, Some(Block::List)));
            let marker_start = line_start + indent_len;
            let content_start = line_start + marker_end;
            out.replacements
                .push((marker_start..content_start, CHECKBOX_SPACE.to_string()));
            out.checkboxes.push(Checkbox {
                line,
                marker: marker_start..content_start,
                mark: marker_start + 3,
                checked,
                soft: false,
            });
            if content_start < line_end {
                if checked {
                    out.spans
                        .push(Span::new(content_start, line_end).color(paper.muted));
                }
                parse_inline(raw_line, line_start, marker_end, paper, scale, &mut out);
            }
            offset = line_end + 1;
            continue;
        }

        // Bullet lists: `<indent>- ` or `<indent>* `
        if let Some((indent_len, marker_end)) = parse_bullet_list(raw_line) {
            blocks.push((line_start..line_end, Some(Block::List)));
            let marker_start = line_start + indent_len;
            let content_start = line_start + marker_end;
            replace_marker(&mut out, marker_start..content_start, "• ");
            out.spans.push(
                Span::new(marker_start, content_start)
                    .weight(600.0)
                    .color(paper.accent.alpha(0.8)),
            );
            if content_start < line_end {
                parse_inline(raw_line, line_start, marker_end, paper, scale, &mut out);
            }
            offset = line_end + 1;
            continue;
        }

        // Numbered lists: `<indent>1. `
        if let Some((indent_len, marker_end)) = parse_numbered_list(raw_line) {
            blocks.push((line_start..line_end, Some(Block::List)));
            let marker_start = line_start + indent_len;
            let content_start = line_start + marker_end;
            out.spans.push(
                Span::new(marker_start, content_start)
                    .weight(500.0)
                    .color(paper.accent.alpha(0.85)),
            );
            if content_start < line_end {
                parse_inline(raw_line, line_start, marker_end, paper, scale, &mut out);
            }
            offset = line_end + 1;
            continue;
        }

        // Normal paragraph line
        let block = (!raw_line.trim().is_empty()).then_some(Block::Paragraph);
        blocks.push((line_start..line_end, block));
        if line_start < line_end {
            parse_inline(raw_line, line_start, 0, paper, scale, &mut out);
        }
        offset = line_end + 1;
    }

    out.lines = blocks;
    out
}

/// Draws `shown` in place of an ASCII marker. The marker's last byte is concealed rather than
/// replaced: Rune only translates the places of line widgets (the space between lines) into what
/// is drawn when something in the field is concealed. Without this, a list alone in a note puts
/// that space under the wrong line.
pub fn replace_marker(out: &mut StyledMarkdown, marker: Range<usize>, shown: &str) {
    let end = if marker.len() > 1 { marker.end - 1 } else { marker.end };
    out.replacements.push((marker.start..end, shown.to_string()));
    if end < marker.end {
        out.conceal.push(end..marker.end);
    }
}

/// How much of its strength a softened paragraph keeps.
pub const SOFTENED: f32 = 0.32;

/// The whole paragraphs the selection touches; the text around them can be softened.
pub fn current_paragraphs(text: &str, selection: (usize, usize)) -> Range<usize> {
    let boundary = |at: usize| {
        let mut at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let (a, b) = (boundary(selection.0.min(selection.1)), boundary(selection.0.max(selection.1)));
    let start = text[..a].rfind('\n').map_or(0, |at| at + 1);
    let end = text[b..].find('\n').map_or(text.len(), |at| b + at);
    start..end
}

impl StyledMarkdown {
    /// The space below each line that has any, as (end of the line, points). It is only drawn:
    /// the Markdown never changes. Empty lines between two blocks, each `leading` points tall,
    /// count toward the space between them instead of adding to it.
    pub fn gaps(&self, text_size: f32, leading: f32) -> Vec<(usize, f32)> {
        let mut gaps: Vec<(usize, f32)> = Vec::new();
        let mut previous: Option<Block> = None;
        let mut blanks = 0;
        for (line, block) in &self.lines {
            let Some(block) = *block else {
                blanks += 1;
                continue;
            };
            if let (Some(previous), Some(last)) = (previous, gaps.last_mut()) {
                last.1 = (previous.gap(block, text_size) - blanks as f32 * leading).max(0.0);
            }
            // The last block keeps its space below, so a new line starts where its paragraph will.
            gaps.push((line.end, (block.spacing().1 * text_size).round()));
            previous = Some(block);
            blanks = 0;
        }
        gaps.retain(|(_, height)| *height > 0.0);
        gaps
    }

    /// Fades everything outside keep, for a focus session. Only colours change, so the page
    /// never reflows.
    pub fn soften_outside(&mut self, keep: Range<usize>, len: usize, ink: Color) {
        let mut ranges = Vec::new();
        if keep.start > 0 {
            ranges.push((0..keep.start.min(len), SOFTENED));
        }
        if keep.end < len {
            ranges.push((keep.end..len, SOFTENED));
        }
        self.fade_ranges(&ranges, ink);
    }

    /// Fades the given byte ranges by a factor (0..=1) of their alpha, leaving everything else
    /// as it was. `ranges` must be sorted and disjoint; a factor of 1.0 leaves a range alone.
    /// Only colours change (ink, background, underline), so the page never reflows. Checkboxes
    /// inside a faded range are drawn softly too.
    pub fn fade_ranges(&mut self, ranges: &[(Range<usize>, f32)], ink: Color) {
        let ranges: Vec<(Range<usize>, f32)> = ranges
            .iter()
            .filter(|(range, factor)| range.start < range.end && *factor < 1.0)
            .cloned()
            .collect();
        if ranges.is_empty() {
            return;
        }
        let fade = |color: Color, factor: f32| color.alpha(color.a * factor);
        // Plain text has no span of its own, so each faded range starts from softened ink.
        let mut spans: Vec<Span> = ranges
            .iter()
            .map(|(range, factor)| Span::new(range.start, range.end).color(fade(ink, *factor)))
            .collect();
        for span in self.spans.drain(..) {
            let (start, end) = (span.start as usize, span.end as usize);
            let mut cursor = start;
            while cursor < end {
                let faded = ranges
                    .iter()
                    .find(|(range, _)| range.start <= cursor && cursor < range.end)
                    .map(|(range, factor)| (end.min(range.end), Some(*factor)));
                let (piece_end, factor) = match faded {
                    Some((piece_end, factor)) => (piece_end, factor),
                    None => {
                        let piece_end = ranges
                            .iter()
                            .map(|(range, _)| range.start)
                            .filter(|&at| at > cursor && at < end)
                            .min()
                            .unwrap_or(end);
                        (piece_end, None)
                    }
                };
                let mut piece = span.clone();
                piece.start = cursor as u32;
                piece.end = piece_end as u32;
                if let Some(factor) = factor {
                    piece.color = piece.color.map(|color| fade(color, factor));
                    piece.bg = piece.bg.map(|color| fade(color, factor));
                    piece.underline = piece.underline.map(|color| fade(color, factor));
                }
                spans.push(piece);
                cursor = piece_end;
            }
        }
        self.spans = spans;
        for task in &mut self.checkboxes {
            task.soft = ranges.iter().any(|(range, _)| {
                range.start <= task.marker.start && task.marker.end <= range.end
            });
        }
        for divider in &mut self.dividers {
            divider.soft = ranges.iter().any(|(range, _)| {
                range.start <= divider.range.start && divider.range.end <= range.end
            });
        }
    }
}

/// A standalone image line: `![alt](reference)` with only spaces or tabs after it, matching the
/// Mac app's `EditorImage.linePattern`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageLine {
    /// The alt text between `![` and `]`.
    pub alt: Range<usize>,
    /// The reference between `(` and `)`.
    pub reference: Range<usize>,
    /// The whole `![alt](reference)` run.
    pub full: Range<usize>,
}

/// Parses a standalone image line (offsets relative to `line`).
pub fn parse_image_line(line: &str) -> Option<ImageLine> {
    let rest = line.strip_prefix("![")?;
    let close = rest.find(']')?;
    if rest[..close].contains('\n') {
        return None;
    }
    let after = rest[close + 1..].strip_prefix('(')?;
    let paren = after.find(')')?;
    let reference = &after[..paren];
    if reference.is_empty() || reference.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    let trailing = &after[paren + 1..];
    if !trailing.chars().all(|c| c == ' ' || c == '\t') {
        return None;
    }
    let alt_start = 2;
    let alt_end = alt_start + rest[..close].len();
    let ref_start = alt_end + 2;
    let ref_end = ref_start + reference.len();
    Some(ImageLine { alt: alt_start..alt_end, reference: ref_start..ref_end, full: 0..ref_end + 1 })
}

pub fn parse_heading(line: &str) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut hashes = 0usize;
    while hashes < bytes.len() && hashes < 6 && bytes[hashes] == b'#' {
        hashes += 1;
    }
    if hashes > 0 && hashes < bytes.len() && bytes[hashes] == b' ' {
        Some((hashes, hashes + 1))
    } else {
        None
    }
}

pub fn parse_blockquote(line: &str) -> Option<usize> {
    if line.starts_with("> ") {
        Some(2)
    } else {
        None
    }
}

pub fn parse_checklist(line: &str) -> Option<(usize, usize, bool)> {
    let indent = leading_indent(line);
    let rest = &line[indent..];
    if rest.starts_with("- [ ] ") || rest.starts_with("* [ ] ") {
        Some((indent, indent + 6, false))
    } else if rest.starts_with("- [x] ")
        || rest.starts_with("- [X] ")
        || rest.starts_with("* [x] ")
        || rest.starts_with("* [X] ")
    {
        Some((indent, indent + 6, true))
    } else {
        None
    }
}

pub fn parse_bullet_list(line: &str) -> Option<(usize, usize)> {
    if parse_checklist(line).is_some() {
        return None;
    }
    let indent = leading_indent(line);
    let rest = &line[indent..];
    if rest.starts_with("- ") || rest.starts_with("* ") {
        Some((indent, indent + 2))
    } else {
        None
    }
}

pub fn parse_numbered_list(line: &str) -> Option<(usize, usize)> {
    let indent = leading_indent(line);
    let rest = &line[indent..];
    let bytes = rest.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0 && digits + 1 < bytes.len() && bytes[digits] == b'.' && bytes[digits + 1] == b' '
    {
        Some((indent, indent + digits + 2))
    } else {
        None
    }
}

pub fn leading_indent(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ' || b == b'\t').count()
}

fn is_horizontal_rule(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    if !matches!(first, b'-' | b'*' | b'_') {
        return false;
    }
    trimmed.bytes().all(|b| b == first)
}

/// Scan inline Markdown constructs (`code`, `***bold+italic***`, `**bold**`, `*italic*`,
/// `[label](url)`) on a single line starting at `from` (relative to `line`).
fn parse_inline(
    line: &str,
    line_start: usize,
    from: usize,
    paper: Paper,
    scale: f32,
    out: &mut StyledMarkdown,
) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = from;

    while i < len {
        // 1. Inline code: `...`
        if bytes[i] == b'`' {
            if let Some(rel_end) = line[i + 1..].find('`') {
                let close = i + 1 + rel_end;
                if close > i + 1 {
                    out.conceal.push((line_start + i)..(line_start + i + 1));
                    out.conceal
                        .push((line_start + close)..(line_start + close + 1));
                    out.spans.push(
                        Span::new(line_start + i + 1, line_start + close)
                            .mono()
                            .size(15.5 * scale)
                            .color(paper.ink)
                            .bg(paper.code_bg, 2.5),
                    );
                    i = close + 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        // 1b. Bare URLs: styled like links, as NSDataDetector does on the Mac.
        if matches!(bytes[i], b'h' | b'H' | b'm' | b'M') {
            if let Some(end) = crate::links::bare_url_end(line, i) {
                out.spans.push(
                    Span::new(line_start + i, line_start + end)
                        .color(paper.accent)
                        .underline(paper.accent.alpha(0.45)),
                );
                i = end;
                continue;
            }
        }

        // 2. Placeholders and links: [TK words], [label](url)
        if bytes[i] == b'[' {
            if let Some(gap) = crate::gaps::gap_at(line, i) {
                crate::gaps::style(line, line_start, &gap, paper, out);
                i = gap.range.end;
                continue;
            }
            if let Some((close_bracket, close_paren)) = parse_link_at(line, i) {
                if close_bracket > i + 1 {
                    out.conceal.push((line_start + i)..(line_start + i + 1));
                    out.conceal
                        .push((line_start + close_bracket)..(line_start + close_paren + 1));
                    out.spans.push(
                        Span::new(line_start + i + 1, line_start + close_bracket)
                            .color(paper.accent)
                            .underline(paper.accent.alpha(0.45)),
                    );
                    i = close_paren + 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        // 3. Bold + italic: ***...***
        if i + 2 < len && &bytes[i..i + 3] == b"***" {
            if let Some(close) = find_closing_delim(line, i + 3, "***") {
                out.conceal.push((line_start + i)..(line_start + i + 3));
                out.conceal
                    .push((line_start + close)..(line_start + close + 3));
                out.spans.push(
                    Span::new(line_start + i + 3, line_start + close)
                        .bold()
                        .italic(),
                );
                i = close + 3;
                continue;
            }
        }

        // 4. Bold: **...**
        if i + 1 < len && &bytes[i..i + 2] == b"**" {
            if let Some(close) = find_closing_delim(line, i + 2, "**") {
                out.conceal.push((line_start + i)..(line_start + i + 2));
                out.conceal
                    .push((line_start + close)..(line_start + close + 2));
                out.spans
                    .push(Span::new(line_start + i + 2, line_start + close).bold());
                // Allow nested italic inside bold
                parse_nested_italic(line, line_start, i + 2, close, out);
                i = close + 2;
                continue;
            }
        }

        // 5. Italic: *...*
        if bytes[i] == b'*' && (i + 1 >= len || bytes[i + 1] != b' ') {
            if let Some(close) = find_single_star(line, i + 1) {
                out.conceal.push((line_start + i)..(line_start + i + 1));
                out.conceal
                    .push((line_start + close)..(line_start + close + 1));
                out.spans
                    .push(Span::new(line_start + i + 1, line_start + close).italic());
                i = close + 1;
                continue;
            }
        }

        // Advance by one UTF-8 character.
        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
}

fn parse_nested_italic(
    line: &str,
    line_start: usize,
    start: usize,
    end: usize,
    out: &mut StyledMarkdown,
) {
    let sub = &line[..end];
    let bytes = sub.as_bytes();
    let mut i = start;
    while i < end {
        if bytes[i] == b'*' && (i + 1 < end && bytes[i + 1] != b' ' && bytes[i + 1] != b'*') {
            if let Some(close) = find_single_star(sub, i + 1) {
                out.conceal.push((line_start + i)..(line_start + i + 1));
                out.conceal
                    .push((line_start + close)..(line_start + close + 1));
                out.spans
                    .push(Span::new(line_start + i + 1, line_start + close).italic());
                i = close + 1;
                continue;
            }
        }
        let ch = sub[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
}

fn find_closing_delim(line: &str, start: usize, delim: &str) -> Option<usize> {
    let rest = &line[start..];
    if rest.is_empty() || rest.starts_with(' ') {
        return None;
    }
    let rel = rest.find(delim)?;
    if rel == 0 || rest.as_bytes()[rel - 1] == b' ' {
        return None;
    }
    Some(start + rel)
}

fn find_single_star(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'*' {
            let prev_star = i > start && bytes[i - 1] == b'*';
            let next_star = i + 1 < bytes.len() && bytes[i + 1] == b'*';
            if !prev_star && !next_star && i > start && bytes[i - 1] != b' ' {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn parse_link_at(line: &str, open_bracket: usize) -> Option<(usize, usize)> {
    let rest = &line[open_bracket + 1..];
    let rel_close_bracket = rest.find("](")?;
    let close_bracket = open_bracket + 1 + rel_close_bracket;
    let url_start = close_bracket + 2;
    let rel_close_paren = line[url_start..].find(')')?;
    if rel_close_paren == 0 {
        return None;
    }
    Some((close_bracket, url_start + rel_close_paren))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_conceals_hashes_only_when_non_empty() {
        let p = Paper::of(false);
        let filled = style_markdown("## Quiet Tools", None, p);
        assert_eq!(filled.conceal, vec![0..3]);
        assert!(filled.spans.iter().any(|s| s.start == 3 && s.end == 14 && s.size == Some(24.0)));

        let empty = style_markdown("## ", None, p);
        assert!(empty.conceal.is_empty());
        assert_eq!(empty.spans.len(), 1);
    }

    #[test]
    fn inline_bold_italic_code_and_link_conceal_losslessly() {
        let p = Paper::of(false);
        let doc = "Write **bold**, *italic*, `code`, and [Matilde](https://matilde.page).";
        let styled = style_markdown(doc, None, p);

        // Bold delimiters
        assert!(styled.conceal.contains(&(6..8)));
        assert!(styled.conceal.contains(&(12..14)));
        // Italic delimiters
        assert!(styled.conceal.contains(&(16..17)));
        assert!(styled.conceal.contains(&(23..24)));
        // Inline code backticks
        assert!(styled.conceal.contains(&(26..27)));
        assert!(styled.conceal.contains(&(31..32)));
        // Link `[` and `](url)`
        assert!(styled.conceal.contains(&(38..39)));
        assert!(styled.conceal.contains(&(46..69)));
        assert!(styled.spans.iter().any(|s| s.start == 39 && s.end == 46 && s.underline.is_some()));
    }

    #[test]
    fn unicode_and_emoji_ranges_stay_on_char_boundaries() {
        let p = Paper::of(false);
        let doc = "# Über **café ☕** & *naïve*\n- [x] Done 🎉";
        let styled = style_markdown(doc, None, p);
        for r in &styled.conceal {
            assert!(doc.is_char_boundary(r.start) && doc.is_char_boundary(r.end));
        }
        for (r, _) in &styled.replacements {
            assert!(doc.is_char_boundary(r.start) && doc.is_char_boundary(r.end));
        }
        for s in &styled.spans {
            assert!(doc.is_char_boundary(s.start as usize) && doc.is_char_boundary(s.end as usize));
        }
    }

    #[test]
    fn headings_read_as_they_do_on_the_page() {
        let text = "# One\n~\n## A *soft* [link](https://a.b)\n~~~\n# not a heading\n~~~\n### \n### Über".replace("~~~", "```");
        let styled = style_markdown(&text, None, Paper::of(false));
        let found: Vec<_> = styled.headings.iter().map(|h| (h.level, h.title.as_str())).collect();
        assert_eq!(found, [(1, "One"), (2, "A soft link"), (3, "Über")]);
        assert_eq!(&text[styled.headings[2].range.clone()], "Über");
    }

    #[test]
    fn fenced_code_ignores_markdown_inside_block() {
        let p = Paper::of(false);
        let doc = "```rust\n# not a heading\n**not bold**\n```";
        let styled = style_markdown(doc, None, p);
        // Only the two fence lines are concealed (caret is None).
        assert_eq!(styled.conceal.len(), 2);
        assert!(styled.spans.iter().all(|s| s.mono));
    }

    #[test]
    fn softening_keeps_the_current_paragraph_and_never_moves_the_text() {
        let paper = Paper::of(false);
        let text = "First *café*\nSecond **bold** line\n- [ ] Task\n";
        let faded = |styled: &StyledMarkdown, at: usize| {
            styled
                .spans
                .iter()
                .rev()
                .find(|span| (span.start as usize..span.end as usize).contains(&at) && span.color.is_some())
                .and_then(|span| span.color)
                .is_some_and(|color| color.a < 0.5)
        };
        let second = text.find("Second").unwrap();
        let task = text.find("Task").unwrap();

        let keep = current_paragraphs(text, (second + 3, second + 3));
        assert_eq!(&text[keep.clone()], "Second **bold** line");
        let mut styled = style_markdown(text, Some((second, second)), paper);
        let plain = style_markdown(text, Some((second, second)), paper);
        styled.soften_outside(keep, text.len(), paper.ink);
        assert!(faded(&styled, 0) && faded(&styled, task) && !faded(&styled, second));
        assert_eq!(styled.conceal, plain.conceal);
        assert!(styled.checkboxes[0].soft);

        // It follows the caret, and a selection keeps every paragraph it touches.
        let keep = current_paragraphs(text, (task, second));
        assert_eq!(keep, second..text.len() - 1);
        // Never outside the text or inside a character.
        assert_eq!(current_paragraphs(text, (999, 999)), text.len()..text.len());
        let inside = text.find('é').unwrap() + 1;
        assert_eq!(current_paragraphs(text, (inside, inside)).start, 0);
        assert_eq!(current_paragraphs("", (0, 0)), 0..0);
    }

    #[test]
    fn paragraphs_are_spaced_like_the_mac_app() {
        let p = Paper::of(false);
        let gaps = |text: &str| style_markdown(text, None, p).gaps(19.0, 28.0);
        // One Return is enough to set paragraphs apart; the last keeps its space below.
        assert_eq!(gaps("One\nTwo"), vec![(3, 16.0), (7, 16.0)]);
        assert_eq!(gaps("One\n"), vec![(3, 16.0)]);
        // An empty line takes the place of the space instead of adding to it.
        assert_eq!(gaps("One\n\nTwo"), vec![(8, 16.0)]);
        assert_eq!(gaps("One\n\n## Two"), vec![(3, 2.0), (11, 10.0)]);
        assert_eq!(gaps("One\n\n# Two"), vec![(3, 10.0), (10, 11.0)]);
        assert_eq!(gaps("# A\nB"), vec![(3, 11.0), (5, 16.0)]);
        // List items and quotes sit closer together, and code lines touch.
        assert_eq!(gaps("- a\n- b\nC"), vec![(3, 6.0), (7, 16.0), (9, 16.0)]);
        assert_eq!(gaps("```\nx\n\ny\n```\nC"), vec![(12, 16.0), (14, 16.0)]);
        assert!(gaps("").is_empty() && gaps("\n\n").is_empty());
    }
}
