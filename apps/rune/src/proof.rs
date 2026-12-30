//! Read it back: the note on a differently tinted proof sheet, in a different typeface and
//! measure, where one sentence stands out and the rest softens. It can read aloud sentence by
//! sentence (macOS `say`), step silently, and return straight to the sentence in the editor.

use std::ops::Range;

use rune::{
    Color, Cursor, Cx, Curve, Easing, El, Family, Key, KeyEvent, ScrollFade, ScrollSpec, Span,
    TextEdit, TextHighlight, TextStyle, Transition, Tx, WakeKey, col, el, icon, rich, row, text,
};

use crate::icons;
use crate::markdown::{
    parse_blockquote, parse_bullet_list, parse_checklist, parse_heading, parse_image_line,
    parse_numbered_list,
};
use crate::model::{Screen, State, note_title_label};
use crate::shaders;
use crate::theme::{BUTTON_MOTION, Paper, ui_font};
use crate::ui;
use crate::voice::{self, Download, Reader, Utterance};

/// How much strength the rest of the page keeps while a sentence is in front.
const SOFTENED: f32 = 0.32;

/// Reading speeds offered by the floating control, in multiples of the base pace.
const SPEEDS: [f32; 4] = [0.8, 1.0, 1.2, 1.5];
const SPEED_LABELS: [&str; 4] = ["0.8×", "1×", "1.2×", "1.5×"];
/// Base words per minute handed to `say` at 1×.
const BASE_WPM: f32 = 175.0;

/// Sentences prepared while one is being read, so the natural voice never pauses to think.
const AHEAD: usize = 2;

/// Wakes the proof view to notice when the spoken sentence has finished.
const PROOF_WAKE: WakeKey = WakeKey::new(72);
const VOICE_WAKE: WakeKey = WakeKey::new(73);

pub const SCROLL_KEY: &str = "proof-scroll";
const COLUMN_KEY: &str = "proof-column";
const OVERLAY_KEY: &str = "proof-overlay";
const VOICE_KEY: &str = "proof-voice";
const VOICE_MENU_WIDTH: f32 = 232.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Typewriter monospace: a galley proof.
    Typed,
    /// Clean sans: a plain read.
    Plain,
}

impl Look {
    fn body_font(self) -> TextStyle {
        match self {
            Look::Typed => TextStyle::new(15.5, 400.0).family(Family::SystemMono).lh(28.5),
            Look::Plain => TextStyle::new(18.5, 400.0).family(Family::Sans).lh(32.5),
        }
    }

    fn line_height(self) -> f32 {
        self.body_font().line_height
    }

    fn title_font(self) -> TextStyle {
        match self {
            Look::Typed => TextStyle::new(26.0, 600.0).family(Family::SystemMono).lh(34.0),
            Look::Plain => TextStyle::new(31.0, 600.0).family(Family::Sans).lh(38.0),
        }
    }

    fn heading_font(self, level: usize) -> TextStyle {
        match self {
            Look::Typed => {
                let size = match level {
                    1 => 23.0,
                    2 => 19.5,
                    3 => 17.5,
                    _ => 16.5,
                };
                TextStyle::new(size, 600.0).family(Family::SystemMono).lh(size * 1.4)
            }
            Look::Plain => {
                let size = match level {
                    1 => 29.0,
                    2 => 24.0,
                    3 => 21.0,
                    _ => 19.5,
                };
                TextStyle::new(size, 600.0).family(Family::Sans).lh(size * 1.32)
            }
        }
    }

    fn quote_font(self) -> TextStyle {
        match self {
            Look::Typed => self.body_font(),
            Look::Plain => self.body_font().italic(),
        }
    }

    fn marker_font(self) -> TextStyle {
        match self {
            Look::Typed => TextStyle::new(14.0, 500.0).family(Family::SystemMono).lh(28.5),
            Look::Plain => TextStyle::new(15.5, 500.0).family(Family::Sans).lh(32.5),
        }
    }

    fn code_font(self) -> TextStyle {
        TextStyle::new(13.0, 400.0).family(Family::SystemMono).lh(20.5)
    }

    /// About thirty ems: narrower than the editor's 640-point page.
    fn measure(self) -> f32 {
        30.0 * self.body_font().size
    }

    fn paragraph_gap(self) -> f32 {
        match self {
            Look::Typed => 17.0,
            Look::Plain => 19.0,
        }
    }

    fn heading_space(self, level: usize) -> f32 {
        match self {
            Look::Typed => match level {
                1 => 26.0,
                2 => 22.0,
                3 => 18.0,
                _ => 15.0,
            },
            Look::Plain => match level {
                1 => 30.0,
                2 => 25.0,
                3 => 21.0,
                _ => 18.0,
            },
        }
    }

    fn heading_gap(self) -> f32 {
        match self {
            Look::Typed => 10.0,
            Look::Plain => 12.0,
        }
    }

    fn title_gap(self) -> f32 {
        match self {
            Look::Typed => 34.0,
            Look::Plain => 40.0,
        }
    }
}

// ---------------------------------------------------------------------------
// Document model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListMarker {
    Bullet,
    Number(u32),
    Check { checked: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    Heading(usize),
    ListItem { marker: ListMarker, depth: usize },
    Quote,
    Divider,
    Code,
}

/// One inline styling run in a block's display text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleRange {
    pub range: Range<usize>,
    pub italic: bool,
    pub bold: bool,
    pub code: bool,
    /// A `[TK …]` placeholder: soft italic, and left out of speech.
    pub placeholder: bool,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub kind: BlockKind,
    /// Clean display text, without Markdown syntax.
    pub text: String,
    pub styles: Vec<StyleRange>,
    /// Indices into [`ProofDoc::sentences`].
    pub sentences: Range<usize>,
}

#[derive(Clone, Debug)]
pub struct Sentence {
    /// Index of the block it sits in.
    pub block: usize,
    /// Byte range in its block's display text.
    pub range: Range<usize>,
    /// Byte range in the note's Markdown body, for the caret on the way back.
    pub source: Range<usize>,
    /// What is spoken; placeholders leave a gap.
    pub speech: String,
}

#[derive(Clone, Debug, Default)]
pub struct ProofDoc {
    pub blocks: Vec<Block>,
    pub sentences: Vec<Sentence>,
}


#[derive(Clone, Copy, Default)]
struct StyleFlags {
    bold: bool,
    italic: bool,
    code: bool,
}

#[derive(Default)]
struct InlineOut {
    text: String,
    /// For each display byte, its byte in the Markdown source.
    origin: Vec<usize>,
    styles: Vec<StyleRange>,
    /// Source byte just after the last emitted character.
    end: usize,
}

fn push_char(out: &mut InlineOut, c: char, source: usize) {
    let n = c.len_utf8();
    out.text.push(c);
    for _ in 0..n {
        out.origin.push(source);
    }
    out.end = source + n;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Collect {
    Paragraph,
    Quote,
}

struct Pending {
    kind: Collect,
    /// Source byte ranges of each line's content, without its Markdown mark.
    lines: Vec<(usize, usize)>,
}

fn trim_offsets(text: &str) -> (usize, usize) {
    let lead = text.len() - text.trim_start().len();
    let tail = text.trim_end().len();
    (lead, tail.max(lead))
}

fn is_divider(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    matches!(first, b'-' | b'*' | b'_') && trimmed.bytes().all(|b| b == first)
}

/// Parse a Markdown note into clean read-only blocks and speakable sentences.
pub fn parse_document(markdown: &str) -> ProofDoc {
    let mut doc = ProofDoc::default();
    let mut pending: Option<Pending> = None;
    let mut in_fence = false;
    let mut fence_lines: Vec<String> = Vec::new();
    let mut offset = 0usize;

    for raw in markdown.split('\n') {
        let line_start = offset;
        let line_end = line_start + raw.len();
        offset = line_end + 1;
        let trimmed = raw.trim();

        if in_fence {
            if trimmed.starts_with("```") {
                in_fence = false;
                let code = fence_lines.join("\n");
                fence_lines.clear();
                if !code.trim().is_empty() {
                    doc.blocks.push(Block {
                        kind: BlockKind::Code,
                        text: code,
                        styles: Vec::new(),
                        sentences: doc.sentences.len()..doc.sentences.len(),
                    });
                }
            } else {
                fence_lines.push(raw.to_string());
            }
            continue;
        }

        if trimmed.starts_with("```") {
            flush_pending(&mut doc, &mut pending, markdown);
            in_fence = true;
            fence_lines.clear();
            continue;
        }
        if trimmed.is_empty() {
            flush_pending(&mut doc, &mut pending, markdown);
            continue;
        }
        if parse_image_line(raw).is_some() {
            flush_pending(&mut doc, &mut pending, markdown);
            continue;
        }
        if is_divider(raw) {
            flush_pending(&mut doc, &mut pending, markdown);
            doc.blocks.push(Block {
                kind: BlockKind::Divider,
                text: String::new(),
                styles: Vec::new(),
                sentences: doc.sentences.len()..doc.sentences.len(),
            });
            continue;
        }
        if let Some((level, prefix)) = parse_heading(raw) {
            flush_pending(&mut doc, &mut pending, markdown);
            let (lead, tail) = trim_offsets(&raw[prefix..]);
            let from = line_start + prefix + lead;
            let to = line_start + prefix + tail;
            if to > from {
                build_block(
                    &mut doc,
                    BlockKind::Heading(level),
                    &[(from, to)],
                    markdown,
                    true,
                );
            }
            continue;
        }
        if let Some(prefix) = parse_blockquote(raw) {
            let (lead, tail) = trim_offsets(&raw[prefix..]);
            let from = line_start + prefix + lead;
            let to = line_start + prefix + tail;
            match &mut pending {
                Some(Pending { kind: Collect::Quote, lines }) => {
                    if to > from {
                        lines.push((from, to));
                    }
                }
                _ => {
                    flush_pending(&mut doc, &mut pending, markdown);
                    let mut lines = Vec::new();
                    if to > from {
                        lines.push((from, to));
                    }
                    pending = Some(Pending { kind: Collect::Quote, lines });
                }
            }
            continue;
        }
        if let Some((indent, marker_end, checked)) = parse_checklist(raw) {
            flush_pending(&mut doc, &mut pending, markdown);
            let depth = (indent / 2).min(3);
            let (from, to) = list_content(raw, line_start, marker_end);
            if to > from {
                build_block(
                    &mut doc,
                    BlockKind::ListItem { marker: ListMarker::Check { checked }, depth },
                    &[(from, to)],
                    markdown,
                    false,
                );
            }
            continue;
        }
        if let Some((indent, marker_end)) = parse_bullet_list(raw) {
            flush_pending(&mut doc, &mut pending, markdown);
            let depth = (indent / 2).min(3);
            let (from, to) = list_content(raw, line_start, marker_end);
            if to > from {
                build_block(
                    &mut doc,
                    BlockKind::ListItem { marker: ListMarker::Bullet, depth },
                    &[(from, to)],
                    markdown,
                    false,
                );
            }
            continue;
        }
        if let Some((indent, marker_end)) = parse_numbered_list(raw) {
            flush_pending(&mut doc, &mut pending, markdown);
            let depth = (indent / 2).min(3);
            let number = raw[indent..marker_end - 2].parse::<u32>().unwrap_or(1);
            let (from, to) = list_content(raw, line_start, marker_end);
            if to > from {
                build_block(
                    &mut doc,
                    BlockKind::ListItem { marker: ListMarker::Number(number), depth },
                    &[(from, to)],
                    markdown,
                    false,
                );
            }
            continue;
        }

        // Plain paragraph line, joined with neighbours into one paragraph.
        let (lead, tail) = trim_offsets(raw);
        let from = line_start + lead;
        let to = line_start + tail;
        if to > from {
            match &mut pending {
                Some(Pending { kind: Collect::Paragraph, lines }) => lines.push((from, to)),
                _ => {
                    flush_pending(&mut doc, &mut pending, markdown);
                    pending = Some(Pending {
                        kind: Collect::Paragraph,
                        lines: vec![(from, to)],
                    });
                }
            }
        }
    }

    if in_fence && !fence_lines.is_empty() {
        let code = fence_lines.join("\n");
        if !code.trim().is_empty() {
            doc.blocks.push(Block {
                kind: BlockKind::Code,
                text: code,
                styles: Vec::new(),
                sentences: doc.sentences.len()..doc.sentences.len(),
            });
        }
    }
    flush_pending(&mut doc, &mut pending, markdown);
    doc
}

fn list_content(raw: &str, line_start: usize, marker_end: usize) -> (usize, usize) {
    let rest = &raw[marker_end..];
    let lead = rest.len() - rest.trim_start().len();
    let (_, tail) = trim_offsets(rest);
    (line_start + marker_end + lead, line_start + marker_end + tail)
}

fn flush_pending(doc: &mut ProofDoc, pending: &mut Option<Pending>, markdown: &str) {
    let Some(pending) = pending.take() else { return };
    if pending.lines.is_empty() {
        return;
    }
    let kind = match pending.kind {
        Collect::Paragraph => BlockKind::Paragraph,
        Collect::Quote => BlockKind::Quote,
    };
    build_block(doc, kind, &pending.lines, markdown, false);
}

fn build_block(
    doc: &mut ProofDoc,
    kind: BlockKind,
    parts: &[(usize, usize)],
    markdown: &str,
    single_sentence: bool,
) {
    let mut inline = InlineOut::default();
    for (index, &(from, to)) in parts.iter().enumerate() {
        if index > 0 {
            push_char(&mut inline, ' ', from.saturating_sub(1));
        }
        parse_inline(&mut inline, markdown, 0, from, to, StyleFlags::default());
    }
    if inline.text.trim().is_empty() {
        return;
    }

    let ranges = if single_sentence {
        let whole = trim_range(&inline.text, 0, inline.text.len());
        if whole.is_empty() { Vec::new() } else { vec![whole] }
    } else {
        split_sentences(&inline.text)
    };
    let first = doc.sentences.len();
    for range in ranges {
        let source_start = inline.origin.get(range.start).copied().unwrap_or(inline.end);
        let source_end = inline.origin.get(range.end).copied().unwrap_or(inline.end);
        let source_end = source_end.max(source_start);
        let speech = speech_text(&inline.text, &range, &inline.styles);
        doc.sentences.push(Sentence {
            block: doc.blocks.len(),
            range,
            source: source_start..source_end,
            speech,
        });
    }
    let end = doc.sentences.len();
    doc.blocks.push(Block {
        kind,
        text: inline.text,
        styles: inline.styles,
        sentences: first..end,
    });
}

/// What is read aloud for a sentence: placeholders leave a gap, spacing is tidied.
fn speech_text(text: &str, range: &Range<usize>, styles: &[StyleRange]) -> String {
    let mut cuts: Vec<Range<usize>> = styles
        .iter()
        .filter(|style| style.placeholder)
        .map(|style| style.range.clone())
        .filter(|cut| cut.start < range.end && cut.end > range.start)
        .collect();
    cuts.sort_by_key(|cut| cut.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for cut in cuts {
        let cut = cut.start.max(range.start)..cut.end.min(range.end);
        match merged.last_mut() {
            Some(last) if cut.start <= last.end => last.end = last.end.max(cut.end),
            _ => merged.push(cut),
        }
    }
    let mut spoken = String::new();
    let mut cursor = range.start;
    for cut in merged {
        if cut.start > cursor {
            spoken.push_str(&text[cursor..cut.start]);
        }
        cursor = cursor.max(cut.end);
    }
    if cursor < range.end {
        spoken.push_str(&text[cursor..range.end]);
    }
    spoken.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// Inline Markdown → clean text with style runs
// ---------------------------------------------------------------------------

fn parse_inline(
    out: &mut InlineOut,
    src: &str,
    base: usize,
    from: usize,
    to: usize,
    style: StyleFlags,
) {
    let mut i = from;
    while i < to {
        let c = src[i..to].chars().next().unwrap();
        if c == '\\' && i + 1 < to {
            let next = src[i + 1..to].chars().next().unwrap();
            if !next.is_alphanumeric() {
                push_char(out, next, base + i + 1);
                i += 1 + next.len_utf8();
                continue;
            }
        }
        if c == '!' && src[i..to].starts_with("![") {
            if let Some((_, end)) = link_parts(src, i + 1, to) {
                i = end;
                continue;
            }
        }
        if c == '[' {
            if src[i..to].starts_with("[TK ") {
                if let Some(close_rel) = src[i..to].find(']') {
                    let close = i + close_rel;
                    let before = out.text.len();
                    let mut inner = InlineOut {
                        text: String::new(),
                        origin: Vec::new(),
                        styles: Vec::new(),
                        end: out.end,
                    };
                    parse_inline(
                        &mut inner,
                        src,
                        base,
                        i + 4,
                        close,
                        StyleFlags { italic: true, bold: style.bold, code: style.code },
                    );
                    let offset = out.text.len();
                    out.text.push_str(&inner.text);
                    out.origin.extend_from_slice(&inner.origin);
                    for mut item in inner.styles {
                        item.range = offset + item.range.start..offset + item.range.end;
                        out.styles.push(item);
                    }
                    if !inner.text.is_empty() {
                        out.end = inner.end;
                    }
                    let end = out.text.len();
                    if end > before {
                        out.styles.push(StyleRange {
                            range: before..end,
                            italic: true,
                            bold: false,
                            code: false,
                            placeholder: true,
                        });
                    }
                    i = close + 1;
                    continue;
                }
            }
            if let Some((label_end, end)) = link_parts(src, i, to) {
                parse_inline(out, src, base, i + 1, label_end, style);
                i = end;
                continue;
            }
        }
        if c == '`' {
            if let Some(close_rel) = src[i + 1..to].find('`') {
                let inner_to = i + 1 + close_rel;
                let before = out.text.len();
                let mut j = i + 1;
                while j < inner_to {
                    let ch = src[j..inner_to].chars().next().unwrap();
                    push_char(out, ch, base + j);
                    j += ch.len_utf8();
                }
                if out.text.len() > before {
                    out.styles.push(StyleRange {
                        range: before..out.text.len(),
                        italic: style.italic,
                        bold: style.bold,
                        code: true,
                        placeholder: false,
                    });
                }
                i = inner_to + 1;
                continue;
            }
        }
        if src[i..to].starts_with("~~") {
            if let Some(close_rel) = src[i + 2..to].find("~~") {
                let inner_to = i + 2 + close_rel;
                parse_inline(out, src, base, i + 2, inner_to, style);
                i = inner_to + 2;
                continue;
            }
        }

        let mut emphasized = false;
        for (marker, bold, italic) in [
            ("***", true, true),
            ("___", true, true),
            ("**", true, false),
            ("__", true, false),
            ("*", false, true),
            ("_", false, true),
        ] {
            if !src[i..to].starts_with(marker) {
                continue;
            }
            let len = marker.len();
            if marker.starts_with('_') && !underscore_can_open(src, i, len, to) {
                continue;
            }
            let Some(close) = find_closer(src, i + len, to, marker) else {
                continue;
            };
            if src[i + len..close].trim().is_empty() {
                continue;
            }
            if marker.starts_with('_') && !underscore_can_close(src, close, len, to) {
                continue;
            }
            let nested = StyleFlags {
                bold: style.bold || bold,
                italic: style.italic || italic,
                code: style.code,
            };
            let before = out.text.len();
            parse_inline(out, src, base, i + len, close, nested);
            let end = out.text.len();
            if end > before {
                out.styles.push(StyleRange {
                    range: before..end,
                    italic: nested.italic,
                    bold: nested.bold,
                    code: nested.code,
                    placeholder: false,
                });
            }
            i = close + len;
            emphasized = true;
            break;
        }
        if emphasized {
            continue;
        }
        push_char(out, c, base + i);
        i += c.len_utf8();
    }
}

fn link_parts(src: &str, at: usize, to: usize) -> Option<(usize, usize)> {
    if !src[at..to].starts_with('[') {
        return None;
    }
    let close = at + 1 + src[at + 1..to].find(']')?;
    let after = close + 1;
    if !src[after..to].starts_with('(') {
        return None;
    }
    let paren = after + 1 + src[after + 1..to].find(')')?;
    Some((close, paren + 1))
}

fn find_closer(src: &str, from: usize, to: usize, marker: &str) -> Option<usize> {
    let ch = marker.as_bytes()[0];
    let need = marker.len();
    let bytes = src.as_bytes();
    let mut i = from;
    while i < to {
        if bytes[i] == ch {
            let mut run = 0;
            while i + run < to && bytes[i + run] == ch {
                run += 1;
            }
            let fits = match need {
                1 => run == 1,
                2 => run >= 2,
                _ => run >= 3,
            };
            if fits {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

fn underscore_can_open(src: &str, at: usize, len: usize, to: usize) -> bool {
    let before = src[..at].chars().next_back();
    let after = src[at + len..to].chars().next();
    !before.is_some_and(|c| c.is_alphanumeric()) && after.is_some_and(|c| !c.is_whitespace())
}

fn underscore_can_close(src: &str, at: usize, len: usize, to: usize) -> bool {
    let before = src[..at].chars().next_back();
    let after = src[at + len..to].chars().next();
    before.is_some_and(|c| !c.is_whitespace()) && !after.is_some_and(|c| c.is_alphanumeric())
}

// ---------------------------------------------------------------------------
// Sentence splitting
// ---------------------------------------------------------------------------

fn skip_ws(text: &str, mut i: usize) -> usize {
    while i < text.len() {
        let c = text[i..].chars().next().unwrap();
        if c.is_whitespace() {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    i
}

fn trim_range(text: &str, start: usize, end: usize) -> Range<usize> {
    let mut a = start.min(end);
    let b = end;
    while a < b {
        let c = text[a..b].chars().next().unwrap();
        if c.is_whitespace() {
            a += c.len_utf8();
        } else {
            break;
        }
    }
    let mut e = b;
    while e > a {
        let c = text[a..e].chars().next_back().unwrap();
        if c.is_whitespace() {
            e -= c.len_utf8();
        } else {
            break;
        }
    }
    a..e
}

fn is_terminator(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…' | '。' | '！' | '？')
}

fn is_closer(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '”' | '“' | '’' | '»' | '›' | ')' | ']' | '}' | '）' | '」' | '』'
    )
}

fn is_opening_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '“' | '„' | '«' | '‹' | '(' | '¿' | '¡')
}

const ABBREVIATIONS: &[&str] = &[
    // English titles and everyday abbreviations.
    "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "e.g", "i.e", "eg", "ie",
    "no", "nos", "fig", "figs", "inc", "ltd", "co", "corp", "approx", "dept", "est", "min", "max",
    "vol", "ch", "pp", "al", "ed", "eds", "rev", "gen", "col", "capt", "lt", "sgt", "gov", "sen",
    "rep", "hon", "pres", "jan", "feb", "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct",
    "nov", "dec", "mon", "tue", "tues", "wed", "thu", "thur", "thurs", "fri", "sat", "sun",
    "a.m", "p.m", "am", "pm", "ph.d", "u.s", "u.k", "u.s.a",
    // German and other dotted abbreviations.
    "z.b", "d.h", "u.a", "bzw", "ca", "vgl", "nr", "abs", "bspw", "bzgl", "ggf", "inkl", "exkl",
    "usw", "u.ä", "u.ü", "s.o", "s.u", "geb", "gest", "hr", "fr", "dipl", "ing", "mio", "mrd",
    "tsd", "jh", "jhd", "evtl", "ggfs", "uvm", "ähnl", "allg", "einschl", "zzgl", "engl", "frz",
    "zzt", "v.a", "i.d.r", "u.a.m", "dgl", "ebd", "resp", "ggü", "inkl", "lt", "str", "pl",
];

const MONTHS: &[&str] = &[
    "januar", "februar", "märz", "april", "mai", "juni", "juli", "august", "september",
    "oktober", "november", "dezember", "january", "february", "march", "april", "may",
    "june", "july", "august", "september", "october", "november", "december",
];

/// The word just before a period, including internal dots such as `e.g` or `z.B`.
fn token_before(text: &str, at: usize) -> &str {
    let mut start = at;
    while start > 0 {
        let prev = text[..start].chars().next_back().unwrap();
        if prev.is_alphanumeric() {
            start -= prev.len_utf8();
            continue;
        }
        if prev == '.' && start >= 2 {
            let before = text[..start - 1].chars().next_back().unwrap();
            if before.is_alphanumeric() {
                start -= 1;
                continue;
            }
        }
        break;
    }
    &text[start..at]
}

fn sentence_ends_here(text: &str, run_start: usize, run: &str, next_start: usize) -> bool {
    if run.contains('!') || run.contains('?') {
        return true;
    }
    let ellipsis = run.contains('…') || (run.len() >= 2 && run.chars().all(|c| c == '.'));
    if ellipsis {
        return match text[next_start..].chars().next() {
            None => true,
            Some(c) => c.is_uppercase() || c.is_ascii_digit() || is_opening_quote(c),
        };
    }
    let token = token_before(text, run_start);
    if token.is_empty() {
        return true;
    }
    let lower = token.to_lowercase();
    if ABBREVIATIONS.contains(&lower.as_str()) {
        return false;
    }
    let letters: Vec<char> = token.chars().filter(|c| c.is_alphanumeric()).collect();
    if letters.len() == 1 && letters[0].is_alphabetic() {
        // An initial (J. K. Rowling) or the second part of `z. B.`.
        return false;
    }
    if token.chars().all(|c| c.is_ascii_digit()) {
        let next_word: String = text[next_start..]
            .chars()
            .take_while(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        if MONTHS.contains(&next_word.as_str()) || next_word == "uhr" {
            return false;
        }
    }
    true
}

/// Split clean text into sentence ranges (UTF-8 byte ranges, trimmed). Abbreviations, initials,
/// decimals, ellipses, closing quotes and German/Cyrillic text are handled.
pub fn split_sentences(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let len = text.len();
    let mut start = skip_ws(text, 0);
    let mut i = start;
    while i < len {
        let c = text[i..].chars().next().unwrap();
        if !is_terminator(c) {
            i += c.len_utf8();
            continue;
        }
        let run_start = i;
        let mut j = i + c.len_utf8();
        loop {
            let Some(next) = text[j..].chars().next() else { break };
            if is_terminator(next) {
                j += next.len_utf8();
            } else {
                break;
            }
        }
        let mut boundary_end = j;
        loop {
            let Some(next) = text[boundary_end..].chars().next() else { break };
            if is_closer(next) {
                boundary_end += next.len_utf8();
            } else {
                break;
            }
        }
        let next_start = skip_ws(text, boundary_end);
        let run = &text[run_start..j];
        let cjk = run.chars().any(|c| matches!(c, '。' | '！' | '？'));
        let boundary_ok = if cjk || next_start >= len {
            true
        } else if next_start == boundary_end {
            // No space after the mark: a decimal, domain or abbreviation written without one.
            false
        } else {
            sentence_ends_here(text, run_start, run, next_start)
        };
        if boundary_ok {
            let range = trim_range(text, start, boundary_end);
            if range.start < range.end {
                out.push(range);
            }
            start = next_start;
            i = next_start;
        } else {
            i = boundary_end.max(j);
        }
    }
    let tail = trim_range(text, start, len);
    if tail.start < tail.end {
        out.push(tail);
    }
    out
}

// ---------------------------------------------------------------------------
// Speech
// ---------------------------------------------------------------------------

/// Who reads the sentences aloud. On a Mac that is [`Reader`], with the natural voice or the
/// Mac's own; elsewhere the page stays silent and offers stepping only. Tests and headless
/// scenes use [`Voice::Fake`].
pub enum Voice {
    Silent,
    Reader(Reader),
    Fake(FakeVoice),
}

pub struct FakeVoice {
    pub spoken: Vec<(String, u32)>,
    pending: Option<u64>,
    release: bool,
}

impl FakeVoice {
    pub fn new() -> Self {
        Self { spoken: Vec::new(), pending: None, release: false }
    }

    /// Pretend the current utterance has ended, as the system voice does when it finishes.
    #[allow(dead_code)]
    pub fn finish(&mut self) {
        self.release = true;
    }
}

impl Default for FakeVoice {
    fn default() -> Self {
        Self::new()
    }
}

impl Voice {
    pub fn available(&self) -> bool {
        !matches!(self, Voice::Silent)
    }

    /// Whether the control should offer reading aloud: a voice is ready, or one can be started
    /// lazily.
    pub fn can_speak(&self) -> bool {
        self.available() || voice::say_path().is_some()
    }

    fn speak(&mut self, utterance: Utterance) {
        match self {
            Voice::Silent => {}
            Voice::Reader(reader) => reader.speak(utterance),
            Voice::Fake(fake) => {
                fake.pending = Some(utterance.generation);
                fake.spoken.push((utterance.text, (BASE_WPM * utterance.speed).round() as u32));
                fake.release = false;
            }
        }
    }

    fn stop(&mut self) {
        match self {
            Voice::Silent => {}
            Voice::Reader(reader) => reader.stop(),
            Voice::Fake(fake) => {
                fake.pending = None;
                fake.release = false;
            }
        }
    }

    fn take_finished(&mut self) -> Option<u64> {
        match self {
            Voice::Silent => None,
            Voice::Reader(reader) => reader.take_finished(),
            Voice::Fake(fake) => {
                if fake.release {
                    fake.release = false;
                    fake.pending.take()
                } else {
                    None
                }
            }
        }
    }
}

fn ensure_voice(proof: &mut ProofState) {
    if matches!(proof.voice, Voice::Silent)
        && let Some(reader) = Reader::start()
    {
        proof.voice = Voice::Reader(reader);
    }
}

/// The natural voice for this note: chosen, downloaded, and in a language it can read.
fn natural_voice(s: &State) -> Option<voice::Natural> {
    if !s.proof.english {
        return None;
    }
    voice::natural(&s.prefs.reading_voice)
}

/// Get the first sentence ready as the page opens, so reading starts when Play is pressed.
fn warm_up(s: &mut State) {
    let Some(natural) = natural_voice(s) else { return };
    ensure_voice(&mut s.proof);
    let Some(sentence) = s.proof.doc.sentences.get(s.proof.current) else { return };
    let text = sentence.speech.trim();
    if let (Voice::Reader(reader), false) = (&s.proof.voice, text.is_empty()) {
        reader.prepare(natural, text.to_string());
    }
}

// ---------------------------------------------------------------------------
// State and interactions
// ---------------------------------------------------------------------------

pub struct ProofState {
    pub open: bool,
    note_id: Option<usize>,
    pub title: String,
    /// The Markdown body this document was read from.
    text: String,
    pub doc: ProofDoc,
    pub current: usize,
    pub playing: bool,
    /// Index into [`SPEEDS`].
    pub speed: usize,
    pub look: Look,
    /// The sentence the pointer rests on, for the quiet Fix hint.
    pub hover: Option<usize>,
    /// Source range of the sentence returned to, highlighted invisibly so the editor can center it.
    return_reveal: Option<Range<usize>>,
    center_pending: bool,
    speaking: Option<(u64, usize)>,
    generation: u64,
    voice: Voice,
    /// Whether the note reads as English, the one language the natural voice speaks.
    english: bool,
    pub voice_menu: bool,
    /// How far the natural voice is; None where it cannot be offered.
    pub download: Option<Download>,
}

impl Default for ProofState {
    fn default() -> Self {
        Self {
            open: false,
            note_id: None,
            title: String::new(),
            text: String::new(),
            doc: ProofDoc::default(),
            current: 0,
            playing: false,
            speed: 1,
            look: Look::Typed,
            hover: None,
            return_reveal: None,
            center_pending: false,
            speaking: None,
            generation: 0,
            voice: Voice::Silent,
            english: true,
            voice_menu: false,
            download: None,
        }
    }
}

fn sentence_key(index: usize) -> String {
    format!("proof-sent-{index}")
}

fn block_key(index: usize) -> String {
    format!("proof-block-{index}")
}

/// The sentence whose range is nearest a byte offset in a block's display text.
fn sentence_offset_index(doc: &ProofDoc, block_index: usize, offset: usize) -> Option<usize> {
    let block = doc.blocks.get(block_index)?;
    let mut last = None;
    for index in block.sentences.clone() {
        let sentence = doc.sentences.get(index)?;
        if offset < sentence.range.start {
            return Some(index);
        }
        if offset <= sentence.range.end {
            return Some(index);
        }
        last = Some(index);
    }
    last
}

fn clamp_boundary(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn start_sentence(doc: &ProofDoc, text_len: usize, caret: usize, scroll: [f32; 3]) -> usize {
    if doc.sentences.is_empty() {
        return 0;
    }
    if caret > 0 {
        return doc
            .sentences
            .iter()
            .rposition(|sentence| sentence.source.start <= caret)
            .unwrap_or(0);
    }
    let [offset, max, _] = scroll;
    if offset > 24.0 && max > 1.0 && text_len > 0 {
        let target = ((offset / max).clamp(0.0, 1.0) * text_len as f32) as usize;
        return doc
            .sentences
            .iter()
            .rposition(|sentence| sentence.source.start <= target)
            .unwrap_or(0);
    }
    0
}

/// Open the proofreading page over the editor. Starts at the caret's paragraph when there is one
/// (or when the page was scrolled), otherwise at the top.
pub fn open(s: &mut State, tx: &mut Tx) {
    if s.proof.open || s.screen != Screen::Editor || s.notes.is_empty() {
        return;
    }
    let Some(note) = s.notes.get(s.active) else { return };
    let note_id = note.id;
    let title = note_title_label(&note.title.text);
    let text = note.body.text.clone();
    let caret = clamp_boundary(&text, note.body.range().0);
    let scroll = crate::outline::page_scroll(s);
    let doc = parse_document(&text);
    let current = start_sentence(&doc, text.len(), caret, scroll);

    s.more_menu_open = false;
    s.assist_menu_open = false;
    s.session.menu_open = false;
    s.switcher_open = false;
    s.palette_open = false;
    s.sidebar_context_menu = None;
    s.close_margin();
    s.sidebar_focused = false;

    s.proof.open = true;
    s.proof.note_id = Some(note_id);
    s.proof.title = title;
    s.proof.english = voice::reads_as_english(&text);
    s.proof.voice_menu = false;
    s.proof.text = text;
    s.proof.doc = doc;
    s.proof.current = current;
    s.proof.playing = false;
    s.proof.hover = None;
    s.proof.return_reveal = None;
    s.proof.center_pending = true;
    s.proof.speaking = None;
    s.proof.generation += 1;
    s.proof.voice.stop();
    warm_up(s);

    tx.blur();
    tx.focus_when_shown(OVERLAY_KEY, false);
    tx.animated();
}

fn close_state(s: &mut State) {
    s.proof.open = false;
    s.proof.voice_menu = false;
    s.proof.playing = false;
    s.proof.hover = None;
    s.proof.center_pending = false;
    s.proof.speaking = None;
    s.proof.generation += 1;
    s.proof.voice.stop();
}

/// Leave the proofreading page, keeping the editor where it was.
pub fn close(s: &mut State, tx: &mut Tx) {
    if !s.proof.open {
        return;
    }
    close_state(s);
    if let Some(note) = s.notes.get(s.active) {
        tx.focus(format!("body-{}", note.id), false);
    }
    tx.animated();
}

/// Close the page and put the caret at `index` in the editor, scrolled into view.
pub fn fix_sentence(s: &mut State, tx: &mut Tx, index: usize) {
    let Some(sentence) = s.proof.doc.sentences.get(index) else {
        close(s, tx);
        return;
    };
    let source = sentence.source.clone();
    let note_id = s.proof.note_id;
    close_state(s);
    let mut body_key = None;
    if let Some(note) = s.notes.get_mut(s.active) {
        if Some(note.id) == note_id {
            let len = note.body.text.len();
            let start = clamp_boundary(&note.body.text, source.start.min(len));
            let end = clamp_boundary(&note.body.text, source.end.min(len)).max(start);
            note.body.set_selection(start, start);
            s.proof.return_reveal = Some(start..end.max(start));
            body_key = Some(format!("body-{}", note.id));
        }
    }
    if let Some(key) = body_key {
        tx.focus(key, false);
        tx.scroll_center("proof-return");
    }
    tx.animated();
}

pub fn fix_current(s: &mut State, tx: &mut Tx) {
    let index = s.proof.current;
    fix_sentence(s, tx, index);
}

fn reveal_current(s: &State, tx: &mut Tx) {
    if s.proof.doc.sentences.is_empty() {
        return;
    }
    tx.scroll_center_unless_visible_in(SCROLL_KEY, sentence_key(s.proof.current));
}

fn speak_current(s: &mut State) {
    if s.proof.doc.sentences.is_empty() {
        s.proof.playing = false;
        s.proof.speaking = None;
        return;
    }
    s.proof.generation += 1;
    let generation = s.proof.generation;
    let speed = SPEEDS[s.proof.speed.min(SPEEDS.len() - 1)];
    let natural = natural_voice(s);
    loop {
        let Some(sentence) = s.proof.doc.sentences.get(s.proof.current) else {
            s.proof.playing = false;
            s.proof.speaking = None;
            return;
        };
        let speech = sentence.speech.trim();
        if !speech.is_empty() {
            let next = s.proof.doc.sentences[s.proof.current + 1..]
                .iter()
                .map(|sentence| sentence.speech.trim())
                .filter(|speech| !speech.is_empty())
                .take(AHEAD)
                .map(str::to_string)
                .collect();
            let text = speech.to_string();
            s.proof.voice.speak(Utterance { generation, text, speed, natural, next });
            s.proof.speaking = Some((generation, s.proof.current));
            return;
        }
        // A sentence that is only a placeholder has nothing to say; move on.
        if s.proof.current + 1 >= s.proof.doc.sentences.len() {
            s.proof.voice.stop();
            s.proof.playing = false;
            s.proof.speaking = None;
            return;
        }
        s.proof.current += 1;
    }
}

fn advance_after_finish(s: &mut State, tx: &mut Tx) {
    if s.proof.current + 1 < s.proof.doc.sentences.len() {
        s.proof.current += 1;
        reveal_current(s, tx);
        speak_current(s);
    } else {
        s.proof.playing = false;
        s.proof.speaking = None;
    }
}

/// Space: start or pause reading aloud.
pub fn toggle_play(s: &mut State, tx: &mut Tx) {
    if s.proof.doc.sentences.is_empty() {
        return;
    }
    if s.proof.playing {
        s.proof.playing = false;
        s.proof.speaking = None;
        s.proof.generation += 1;
        s.proof.voice.stop();
        tx.animated();
        return;
    }
    ensure_voice(&mut s.proof);
    if !s.proof.voice.available() {
        return;
    }
    s.proof.playing = true;
    speak_current(s);
    reveal_current(s, tx);
    tx.animated();
}

/// Move to the previous or next sentence; keeps reading from there when already playing.
pub fn step(s: &mut State, tx: &mut Tx, delta: isize) {
    let len = s.proof.doc.sentences.len();
    if len == 0 {
        return;
    }
    let next = (s.proof.current as isize + delta).clamp(0, len as isize - 1) as usize;
    if next == s.proof.current {
        tx.live_only();
        return;
    }
    s.proof.current = next;
    s.proof.hover = None;
    reveal_current(s, tx);
    if s.proof.playing {
        speak_current(s);
    } else {
        s.proof.speaking = None;
        s.proof.generation += 1;
        s.proof.voice.stop();
    }
    tx.animated();
}

/// Choose a sentence (pressing it): it becomes the current one and reading starts there when
/// sound is available.
pub fn press_sentence(s: &mut State, index: usize, tx: &mut Tx) {
    if index >= s.proof.doc.sentences.len() {
        return;
    }
    s.proof.current = index;
    ensure_voice(&mut s.proof);
    if s.proof.voice.available() {
        s.proof.playing = true;
        speak_current(s);
    } else {
        s.proof.playing = false;
        s.proof.speaking = None;
        s.proof.generation += 1;
        s.proof.voice.stop();
    }
    tx.focus(OVERLAY_KEY, false);
    reveal_current(s, tx);
    tx.animated();
}

pub fn set_speed(s: &mut State, index: usize, tx: &mut Tx) {
    if index >= SPEEDS.len() || s.proof.speed == index {
        return;
    }
    s.proof.speed = index;
    if s.proof.playing {
        speak_current(s);
    }
    tx.animated();
}

/// Choose who reads; takes effect at once when reading, and is remembered.
pub fn choose_voice(s: &mut State, name: &str, tx: &mut Tx) {
    s.proof.voice_menu = false;
    if s.prefs.reading_voice != name {
        let mut prefs = s.prefs.clone();
        prefs.reading_voice = name.to_string();
        s.set_prefs(prefs);
        s.save_prefs();
        s.post_change(crate::windows::Change::Preferences(s.prefs.clone()));
        if s.proof.playing {
            speak_current(s);
        } else {
            warm_up(s);
        }
    }
    tx.animated();
}

pub fn set_look(s: &mut State, look: Look, tx: &mut Tx) {
    if s.proof.look == look {
        return;
    }
    s.proof.look = look;
    tx.animated();
}

/// Keys while the proofreading page is open. Unmodified keys never reach the writing behind it.
pub fn handle_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('p') && ev.mods.shift && !ev.mods.alt && !crate::platform::extra_control(ev.mods) {
        close(s, tx);
        return true;
    }
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }
    let plain = !ev.mods.shift;
    match &ev.key {
        Key::Escape => {
            if s.proof.voice_menu {
                s.proof.voice_menu = false;
                tx.animated();
            } else {
                close(s, tx);
            }
            true
        }
        Key::Enter => {
            fix_current(s, tx);
            true
        }
        Key::Text(t) if t == " " => {
            toggle_play(s, tx);
            true
        }
        Key::Left | Key::Up if plain => {
            step(s, tx, -1);
            true
        }
        Key::Right | Key::Down if plain => {
            step(s, tx, 1);
            true
        }
        _ => true,
    }
}

/// Stop speech when the window or app closes.
pub fn shutdown(s: &mut State) {
    close_state(s);
}

/// Re-read the note after an external edit, staying near the same sentence.
fn rebuild(s: &mut State, text: String) {
    let anchor = s
        .proof
        .doc
        .sentences
        .get(s.proof.current)
        .map(|sentence| sentence.source.start)
        .unwrap_or(0);
    let doc = parse_document(&text);
    let current = if doc.sentences.is_empty() {
        0
    } else {
        doc.sentences
            .iter()
            .rposition(|sentence| sentence.source.start <= anchor)
            .unwrap_or(0)
            .min(doc.sentences.len() - 1)
    };
    s.proof.english = voice::reads_as_english(&text);
    s.proof.text = text;
    s.proof.doc = doc;
    s.proof.current = current;
    s.proof.hover = None;
    if s.proof.playing {
        if s.proof.doc.sentences.is_empty() {
            s.proof.playing = false;
            s.proof.speaking = None;
        } else {
            speak_current(s);
        }
    }
}

/// Per-frame poll: notice the spoken sentence ending, follow external edits, leave when the note
/// switches, and center the starting sentence once the page has mounted.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if !s.proof.open {
        return false;
    }
    let Some(note_id) = s.notes.get(s.active).map(|note| note.id) else {
        close_state(s);
        return true;
    };
    if s.proof.note_id != Some(note_id) {
        close_state(s);
        return true;
    }
    let mut redraw = false;
    let (title, text_changed) = {
        let note = &s.notes[s.active];
        (
            note_title_label(&note.title.text),
            note.body.text.as_bytes() != s.proof.text.as_bytes(),
        )
    };
    if text_changed {
        let text = s.notes[s.active].body.text.clone();
        rebuild(s, text);
        redraw = true;
    }
    if title != s.proof.title {
        s.proof.title = title;
        redraw = true;
    }
    if s.proof.center_pending {
        s.proof.center_pending = false;
        tx.scroll_center_in_instant(SCROLL_KEY, sentence_key(s.proof.current));
        redraw = true;
    }
    if s.proof.playing {
        if let Some(done) = s.proof.voice.take_finished() {
            if s.proof.speaking.is_some_and(|(generation, _)| generation == done) {
                s.proof.speaking = None;
                advance_after_finish(s, tx);
                redraw = true;
            }
        }
        if s.proof.playing {
            tx.wake_at_key(PROOF_WAKE, now + 0.025);
        }
    }
    let download = if voice::supported() { Some(voice::download_state()) } else { s.proof.download };
    if s.proof.download != download {
        if download == Some(Download::Ready) && !s.proof.playing {
            warm_up(s);
        }
        s.proof.download = download;
        redraw = true;
    }
    if voice::supported() && matches!(download, Some(Download::Running(_))) {
        tx.wake_at_key(VOICE_WAKE, now + 0.2);
    }
    redraw
}

/// The invisible highlight that brings the editor to the sentence just returned to.
pub fn reveal_highlights(s: &State, note_id: usize) -> Option<TextHighlight> {
    let range = s.proof.return_reveal.clone()?;
    if s.proof.note_id != Some(note_id) {
        return None;
    }
    Some(TextHighlight::new(range, Color::TRANSPARENT).pad(0.0).key("proof-return"))
}

// Test hooks for the fake speaker.
#[allow(dead_code)]
pub fn use_fake_speaker(s: &mut State) {
    s.proof.voice = Voice::Fake(FakeVoice::new());
}

#[allow(dead_code)]
pub fn fake_spoken(s: &State) -> Vec<(String, u32)> {
    match &s.proof.voice {
        Voice::Fake(fake) => fake.spoken.clone(),
        _ => Vec::new(),
    }
}

#[allow(dead_code)]
pub fn fake_finish(s: &mut State) {
    if let Voice::Fake(fake) = &mut s.proof.voice {
        fake.finish();
    }
}

// ---------------------------------------------------------------------------
// The proof sheet
// ---------------------------------------------------------------------------

/// The proofreading paper: derived from the app's papers, tinted cooler and a touch deeper so it
/// reads as a different sheet at a glance, in light and dark.
pub struct ProofPaper {
    sheet: Color,
    ink: Color,
    muted: Color,
    accent: Color,
    hairline: Color,
    code_bg: Color,
    frost: Color,
    frost_top: Color,
    frost_bottom: Color,
    frost_highlight: Color,
    frost_depth: Color,
}

impl ProofPaper {
    pub fn of(p: Paper, dark: bool) -> Self {
        if dark {
            Self {
                sheet: p.bg.mix(Color::srgb_u8(16, 26, 30), 0.58),
                ink: p.ink.mix(Color::srgb_u8(206, 216, 214), 0.5),
                muted: p.muted.mix(Color::srgb_u8(146, 158, 160), 0.55),
                accent: p.accent,
                hairline: Color::srgba_u8(220, 230, 228, 26),
                code_bg: Color::srgba_u8(255, 255, 255, 12),
                frost: Color::srgba_u8(38, 46, 48, 224),
                frost_top: Color::srgba_u8(255, 252, 246, 34),
                frost_bottom: Color::srgba_u8(0, 0, 0, 80),
                frost_highlight: Color::srgba_u8(255, 250, 240, 26),
                frost_depth: Color::srgba_u8(0, 0, 0, 66),
            }
        } else {
            Self {
                sheet: p.bg.mix(Color::srgb_u8(222, 227, 233), 0.62),
                ink: p.ink.mix(Color::srgb_u8(42, 52, 50), 0.45),
                muted: p.muted.mix(Color::srgb_u8(110, 120, 116), 0.5),
                accent: p.accent,
                hairline: Color::srgba_u8(45, 55, 52, 28),
                code_bg: Color::srgba_u8(45, 55, 52, 16),
                frost: Color::srgba_u8(250, 252, 248, 224),
                frost_top: Color::srgba_u8(255, 255, 252, 170),
                frost_bottom: Color::srgba_u8(104, 110, 104, 42),
                frost_highlight: Color::srgba_u8(255, 255, 252, 140),
                frost_depth: Color::srgba_u8(52, 60, 56, 26),
            }
        }
    }
}

const COLUMN_TOP: f32 = 88.0;
const COLUMN_BOTTOM: f32 = 168.0;

/// Soften everything but the current sentence, and give every sentence a keyed invisible
/// highlight so tapping, hovering and scrolling can find it.
fn block_spans(doc: &ProofDoc, block_index: usize, current: usize, paper: &ProofPaper) -> Vec<Span> {
    let block = &doc.blocks[block_index];
    let len = block.text.len();
    let soft = paper.ink.alpha(SOFTENED);
    let mut spans: Vec<Span> = Vec::new();
    let count = block.sentences.len();
    if count > 0 {
        for (offset, index) in block.sentences.clone().enumerate() {
            let sentence = &doc.sentences[index];
            let start = if offset == 0 { 0 } else { sentence.range.start };
            let end = if offset + 1 < count {
                doc.sentences[index + 1].range.start
            } else {
                len
            };
            let color = if index == current { paper.ink } else { soft };
            if start < end {
                spans.push(Span::new(start, end).color(color));
            }
        }
    }
    for style in &block.styles {
        let start = style.range.start.min(len);
        let end = style.range.end.min(len);
        if start >= end {
            continue;
        }
        let mut span = Span::new(start, end);
        if style.placeholder {
            span = span.italic().color(paper.ink.alpha(0.52));
        } else {
            if style.italic {
                span = span.italic();
            }
            if style.bold {
                span = span.weight(650.0);
            }
            if style.code {
                span = span.mono();
            }
        }
        spans.push(span);
    }
    spans
}

fn sentence_block_el(
    s: &State,
    doc: &ProofDoc,
    block_index: usize,
    font: TextStyle,
    paper: &ProofPaper,
) -> El {
    let block = &doc.blocks[block_index];
    let spans = block_spans(doc, block_index, s.proof.current, paper);
    let first = block.sentences.start;
    let end = block.sentences.end;
    let highlights: Vec<TextHighlight> = block
        .sentences
        .clone()
        .map(|index| {
            TextHighlight::new(doc.sentences[index].range.clone(), Color::TRANSPARENT)
                .pad(0.0)
                .key(sentence_key(index))
        })
        .collect();
    let key = block_key(block_index);
    let move_key = key.clone();
    rich(block.text.clone(), spans)
        .key(key)
        .font(font)
        .w_full()
        .wrap()
        .color(paper.ink.alpha(SOFTENED))
        .text_highlights(highlights)
        .on_pointer_move_local(move |_s: &mut State, ev, tx| {
            let key = move_key.clone();
            tx.text_offset_at(key, ev.window_x, ev.window_y, move |s: &mut State, offset: Option<usize>, tx: &mut Tx| {
                let next = offset.and_then(|offset| sentence_offset_index(&s.proof.doc, block_index, offset));
                if s.proof.hover != next {
                    s.proof.hover = next;
                    tx.animated();
                }
            });
        })
        .on_background_press(move |s: &mut State, tx: &mut Tx| {
            if let Some(hover) = s.proof.hover.filter(|hover| first <= *hover && *hover < end) {
                press_sentence(s, hover, tx);
            }
        })
        .on_double_press(move |s: &mut State, tx: &mut Tx| {
            fix_current(s, tx);
        })
}

fn paragraph_block(s: &State, doc: &ProofDoc, index: usize, paper: &ProofPaper, look: Look) -> El {
    sentence_block_el(s, doc, index, look.body_font(), paper).pb(look.paragraph_gap())
}

fn heading_block(
    s: &State,
    doc: &ProofDoc,
    index: usize,
    level: usize,
    paper: &ProofPaper,
    look: Look,
) -> El {
    col()
        .w_full()
        .pt(look.heading_space(level))
        .pb(look.heading_gap())
        .child(sentence_block_el(s, doc, index, look.heading_font(level), paper))
}

fn quote_block(s: &State, doc: &ProofDoc, index: usize, paper: &ProofPaper, look: Look) -> El {
    row()
        .w_full()
        .items_stretch()
        .gap(16.0)
        .pl(2.0)
        .pt(4.0)
        .pb(look.paragraph_gap() + 4.0)
        .child(el().w(2.0).radius(1.0).fill(paper.accent.alpha(0.36)))
        .child(
            sentence_block_el(s, doc, index, look.quote_font(), paper)
                .grow(1.0)
                .min_w(0.0),
        )
}

fn checkbox(checked: bool, paper: &ProofPaper) -> El {
    let box_el = el()
        .size(15.0, 15.0)
        .radius(4.0)
        .border(1.4, paper.muted.alpha(if checked { 0.0 } else { 0.55 }))
        .fill(if checked { paper.ink.alpha(0.72) } else { Color::TRANSPARENT });
    if checked {
        box_el
            .center()
            .child(icon(&icons::CHECK_BOLD, 11.0).color(paper.sheet))
    } else {
        box_el
            .center()
    }
}

fn list_block(
    s: &State,
    doc: &ProofDoc,
    index: usize,
    marker: &ListMarker,
    depth: usize,
    paper: &ProofPaper,
    look: Look,
) -> El {
    let marker_width = match look {
        Look::Typed => 26.0,
        Look::Plain => 24.0,
    };
    let marker_el: El = match marker {
        ListMarker::Bullet => text("•")
            .font(look.marker_font())
            .color(paper.accent.alpha(0.78)),
        ListMarker::Number(number) => text(format!("{number}."))
            .font(look.marker_font())
            .color(paper.accent.alpha(0.82)),
        ListMarker::Check { checked } => checkbox(*checked, paper),
    };
    row()
        .w_full()
        .items_start()
        .pl(depth as f32 * 18.0)
        .pb(look.paragraph_gap() * 0.55)
        .child(
            el()
                .w(marker_width)
                .h(look.line_height())
                .items_start()
                .center_y()
                .pt(match look {
                    Look::Typed => 0.0,
                    Look::Plain => 1.0,
                })
                .child(marker_el),
        )
        .child(
            sentence_block_el(s, doc, index, look.body_font(), paper)
                .grow(1.0)
                .min_w(0.0),
        )
}

fn code_block(block: &Block, paper: &ProofPaper, look: Look) -> El {
    col()
        .w_full()
        .pt(6.0)
        .pb(look.paragraph_gap())
        .child(
            col()
                .w_full()
                .px(14.0)
                .py(12.0)
                .radius(8.0)
                .fill(paper.code_bg)
                .child(
                    text(block.text.clone())
                        .font(look.code_font())
                        .color(paper.ink.alpha(0.62))
                        .w_full()
                        .wrap(),
                ),
        )
}

fn divider_block(paper: &ProofPaper) -> El {
    col()
        .w_full()
        .pt(20.0)
        .pb(24.0)
        .items_center()
        .child(el().w(52.0).h(1.0).radius(0.5).fill(paper.ink.alpha(0.22)))
}

fn block_el(s: &State, doc: &ProofDoc, index: usize, paper: &ProofPaper, look: Look) -> El {
    let block = &doc.blocks[index];
    match &block.kind {
        BlockKind::Paragraph => paragraph_block(s, doc, index, paper, look),
        BlockKind::Heading(level) => heading_block(s, doc, index, *level, paper, look),
        BlockKind::ListItem { marker, depth } => {
            list_block(s, doc, index, marker, *depth, paper, look)
        }
        BlockKind::Quote => quote_block(s, doc, index, paper, look),
        BlockKind::Divider => divider_block(paper),
        BlockKind::Code => code_block(block, paper, look),
    }
}

// ---------------------------------------------------------------------------
// Floating controls
// ---------------------------------------------------------------------------

fn header(s: &State, paper: &ProofPaper) -> El {
    row()
        .key("proof-header")
        .w_full()
        .h(48.0)
        .absolute(0.0, 0.0)
        .pl(crate::platform::leading_room(86.0))
        .pr(14.0 + crate::platform::trailing_room())
        .center_y()
        .justify_between()
        .window_drag()
        .wheel_passes_below()
        .on_hover_change(|s: &mut State, inside, tx| {
            if inside && s.proof.hover.is_some() {
                s.proof.hover = None;
                tx.animated();
            }
        })
        .child(look_switch(s, paper))
        .child(
            el()
                .key("proof-close")
                .size(30.0, 30.0)
                .center()
                .radius(ui::RADIUS_PILL)
                .hover(paper.ink.alpha(0.06))
                .press_scale(0.94)
                .motion(BUTTON_MOTION)
                .cursor(Cursor::Pointer)
                .role("button")
                .label("Back to editor")
                .help("Back to editor · Esc")
                .on_press(|s: &mut State, tx: &mut Tx| close(s, tx))
                .child(icon(&icons::CLOSE, 16.0).color(paper.muted)),
        )
}

fn look_switch(s: &State, paper: &ProofPaper) -> El {
    let mut switch = row()
        .key("proof-look-switch")
        .gap(2.0)
        .center_y();
    for (look, label, key) in [
        (Look::Typed, "Typed", "proof-look-typed"),
        (Look::Plain, "Plain", "proof-look-plain"),
    ] {
        let active = s.proof.look == look;
        switch = switch.child(
            el()
                .key(key)
                .px(8.0)
                .py(4.0)
                .radius(ui::RADIUS_PILL)
                .fill(if active { paper.ink.alpha(0.07) } else { Color::TRANSPARENT })
                .hover(paper.ink.alpha(0.05))
                .press_scale(0.96)
                .motion(BUTTON_MOTION)
                .cursor(Cursor::Pointer)
                .role("button")
                .label(format!("{label} look"))
                .help(format!("{label} look"))
                .on_press(move |s: &mut State, tx: &mut Tx| set_look(s, look, tx))
                .child(
                    text(label)
                        .font(ui_font(11.5, if active { 600.0 } else { 450.0 }))
                        .color(if active { paper.ink } else { paper.muted }),
                ),
        );
    }
    switch
}

fn proof_icon_button(
    key: &'static str,
    glyph: &'static rune::Icon,
    label: &'static str,
    enabled: bool,
    paper: &ProofPaper,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el()
        .key(key)
        .size(30.0, 30.0)
        .center()
        .radius(ui::RADIUS_PILL)
        .hover(if enabled { paper.ink.alpha(0.06) } else { Color::TRANSPARENT })
        .press_scale(0.94)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(label)
        .help(label)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if enabled {
                on_press(s, tx);
            }
        })
        .child(
            icon(glyph, 16.0)
                .color(if enabled { paper.ink.alpha(0.78) } else { paper.muted.alpha(0.35) }),
        )
}

fn play_button(s: &State, paper: &ProofPaper) -> El {
    let playing = s.proof.playing;
    el()
        .key("proof-play")
        .size(32.0, 32.0)
        .center()
        .radius(ui::RADIUS_PILL)
        .fill(if playing { paper.accent.alpha(0.16) } else { paper.ink.alpha(0.06) })
        .hover(if playing { paper.accent.alpha(0.22) } else { paper.ink.alpha(0.11) })
        .press_scale(0.94)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(if playing { "Pause reading" } else { "Read aloud" })
        .help(if playing { "Pause reading · Space" } else { "Read aloud · Space" })
        .on_press(|s: &mut State, tx: &mut Tx| toggle_play(s, tx))
        .child(if playing {
            icon(&icons::PLAYER_PAUSE_FILLED, 16.0).color(paper.accent)
        } else {
            icon(&icons::PLAYER_PLAY_FILLED, 16.0).color(paper.ink.alpha(0.88))
        })
}

fn speed_button(index: usize, paper: &ProofPaper, speed: usize) -> El {
    let active = index == speed;
    el()
        .key(format!("proof-speed-{index}"))
        .h(26.0)
        .px(7.0)
        .radius(ui::RADIUS_PILL)
        .center()
        .fill(if active { paper.ink.alpha(0.08) } else { Color::TRANSPARENT })
        .hover(paper.ink.alpha(0.05))
        .press_scale(0.95)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(format!("Speaker speed {}", SPEED_LABELS[index]))
        .help(format!("Speaker speed {}", SPEED_LABELS[index]))
        .on_press(move |s: &mut State, tx: &mut Tx| set_speed(s, index, tx))
        .child(
            text(SPEED_LABELS[index])
                .font(ui_font(11.5, if active { 600.0 } else { 450.0 }))
                .color(if active { paper.ink } else { paper.muted }),
        )
}

/// Who is reading, or how far the download is; opens the list of voices.
fn voice_button(s: &State, paper: &ProofPaper) -> El {
    let label = match s.proof.download {
        Some(Download::Running(percent)) => format!("{percent}%"),
        Some(Download::Ready) if s.proof.english => {
            voice::label(&s.prefs.reading_voice).to_string()
        }
        _ => voice::label(voice::MAC_VOICE).to_string(),
    };
    el()
        .key(VOICE_KEY)
        .h(26.0)
        .px(9.0)
        .radius(ui::RADIUS_PILL)
        .center()
        .fill(if s.proof.voice_menu { paper.ink.alpha(0.08) } else { Color::TRANSPARENT })
        .hover(paper.ink.alpha(0.05))
        .press_scale(0.95)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .role("button")
        .label("Voice")
        .help("Voice")
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.proof.voice_menu = !s.proof.voice_menu;
            tx.animated();
        })
        .child(text(label).font(ui_font(11.5, 450.0)).color(paper.muted))
}

/// The voices, above the reading control. Before the natural one is there, a row fetches it.
fn voice_menu(s: &State, cx: &Cx<State>, p: Paper) -> Option<El> {
    if !s.proof.voice_menu {
        return None;
    }
    let anchor = cx.layout(VOICE_KEY)?;
    let page = cx.layout(OVERLAY_KEY)?;
    let download = s.proof.download?;
    let chosen = if download == Download::Ready && s.proof.english {
        s.prefs.reading_voice.as_str()
    } else {
        voice::MAC_VOICE
    };
    let choice = |id: &'static str, label: &str| {
        let mark = row().size(14.0, 14.0).center();
        let mark = if chosen == id { mark.child(icon(&icons::CHECK, 13.0).color(p.accent)) } else { mark };
        ui::menu_row_base(Some(mark), label, "", false, false, p)
            .key(format!("proof-voice-{id}"))
            .role("button")
            .label(label.to_string())
            .on_press(move |s: &mut State, tx: &mut Tx| choose_voice(s, id, tx))
    };
    let mut card = ui::popover_card(VOICE_MENU_WIDTH, p).key("proof-voice-menu");
    match download {
        Download::Ready if s.proof.english => {
            for (id, label) in voice::VOICES {
                card = card.child(choice(id, label));
            }
            card = card.child(ui::menu_divider(p));
        }
        Download::Ready => {
            card = card.child(voice_note("The natural voices only read English.", p));
        }
        Download::Absent | Download::Failed | Download::Running(_) => {
            let running = matches!(download, Download::Running(_));
            let (label, hint) = match download {
                Download::Running(percent) => ("Cancel download", format!("{percent}%")),
                Download::Failed => ("Try again", String::new()),
                _ => ("Get a natural voice", format!("{} MB", voice::download_bytes() / 1_000_000)),
            };
            card = card
                .child(
                    ui::menu_row_base(
                        Some(row().size(14.0, 14.0).center()),
                        label,
                        &hint,
                        false,
                        false,
                        p,
                    )
                    .key("proof-voice-get")
                    .role("button")
                    .label(label)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if running {
                            voice::cancel_download();
                        } else {
                            voice::start_download();
                            s.proof.download = Some(voice::download_state());
                        }
                        tx.animated();
                    }),
                )
                .child(voice_note(
                    if download == Download::Failed {
                        "The download didn’t finish."
                    } else {
                        "English only. It runs on your Mac."
                    },
                    p,
                ))
                .child(ui::menu_divider(p));
        }
    }
    card = card.child(choice(voice::MAC_VOICE, "Mac voice"));
    let left = (anchor[0] + anchor[2] - VOICE_MENU_WIDTH + 8.0).max(12.0);
    let bottom = page[3] - anchor[1] + 14.0;
    Some(
        ui::floating(el())
            .key("proof-voice-layer")
            .w_full()
            .h_full()
            .absolute(0.0, 0.0)
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.proof.voice_menu = false;
                tx.animated();
            })
            .child(
                col()
                    .w_full()
                    .h_full()
                    .justify_end()
                    .pl(left)
                    .pb(bottom)
                    .child(card),
            ),
    )
}

fn voice_note(copy: &str, p: Paper) -> El {
    row()
        .w_full()
        .pl(30.0)
        .pr(10.0)
        .pb(5.0)
        .child(text(copy.to_string()).font(ui::subtle_hint_font()).color(p.muted.alpha(0.8)))
}

fn controls_bar(s: &State, p: Paper, paper: &ProofPaper, cx: &Cx<State>) -> Option<El> {
    let len = s.proof.doc.sentences.len();
    if len == 0 {
        return None;
    }
    let speaking = s.proof.voice.can_speak();
    let at_start = s.proof.current == 0;
    let at_end = s.proof.current + 1 >= len;
    let mut pill = row()
        .key("proof-controls")
        .gap(2.0)
        .px(8.0)
        .py(6.0)
        .radius(ui::RADIUS_PILL)
        .center_y()
        .fill(paper.frost)
        .border_gradient(1.0, paper.frost_top, paper.frost_bottom)
        .box_shadow(shaders::inner_highlight(paper.frost_highlight))
        .box_shadow(shaders::inner_depth(paper.frost_depth))
        .wheel_passes_below()
        .on_hover_change(|s: &mut State, inside, tx| {
            if inside && s.proof.hover.is_some() {
                s.proof.hover = None;
                tx.animated();
            }
        })
        .child(proof_icon_button(
            "proof-prev",
            &icons::PLAYER_TRACK_PREV,
            "Previous sentence",
            !at_start,
            paper,
            |s, tx| step(s, tx, -1),
        ));
    if speaking {
        pill = pill.child(play_button(s, paper));
    }
    pill = pill.child(proof_icon_button(
        "proof-next",
        &icons::PLAYER_TRACK_NEXT,
        "Next sentence",
        !at_end,
        paper,
        |s, tx| step(s, tx, 1),
    ));
    if speaking {
        pill = pill
            .child(el().w(1.0).h(16.0).fill(paper.hairline).mx(4.0))
            .child(speed_button(0, paper, s.proof.speed))
            .child(speed_button(1, paper, s.proof.speed))
            .child(speed_button(2, paper, s.proof.speed))
            .child(speed_button(3, paper, s.proof.speed));
        if s.proof.download.is_some() {
            pill = pill
                .child(el().w(1.0).h(16.0).fill(paper.hairline).mx(4.0))
                .child(voice_button(s, paper));
        }
    }
    let height = cx.layout(OVERLAY_KEY).map_or(820.0, |rect| rect[3]);
    Some(
        row()
            .key("proof-controls-layer")
            .w_full()
            .h(72.0)
            .absolute(0.0, height - 72.0)
            .justify_center()
            .items_end()
            .pb(18.0)
            .wheel_passes_below()
            .child(ui::menu_shadow(pill, p)),
    )
}

fn fix_chip(s: &State, cx: &Cx<State>, paper: &ProofPaper) -> Option<El> {
    let hover = s.proof.hover?;
    let sentence = s.proof.doc.sentences.get(hover)?;
    let block = s.proof.doc.blocks.get(sentence.block)?;
    let rect = cx.layout(&block_key(sentence.block))?;
    let column = cx.layout(COLUMN_KEY)?;
    let view = cx.layout(SCROLL_KEY)?;
    let overlay = cx.layout(OVERLAY_KEY).unwrap_or([0.0, 0.0, 1240.0, 820.0]);
    let len = block.text.len().max(1) as f32;
    let mid = sentence.range.start + sentence.range.len() / 2;
    let share = (mid as f32 / len).clamp(0.0, 1.0);
    let center_y = rect[1] + rect[3] * share;
    if center_y < view[1] + 26.0 || center_y > view[1] + view[3] - 26.0 {
        return None;
    }
    let width = 64.0;
    let height = 26.0;
    let x = (column[0] + column[2] + 16.0).min(overlay[2] - width - 16.0);
    if x < column[0] + column[2] + 4.0 {
        return None;
    }
    let y = (center_y - height / 2.0).clamp(54.0, overlay[3] - height - 96.0);
    let target = hover;
    Some(
        row()
            .key("proof-fix")
            .absolute(x, y)
            .h(height)
            .px(9.0)
            .gap(6.0)
            .center_y()
            .radius(ui::RADIUS_PILL)
            .fill(paper.frost)
            .border_gradient(1.0, paper.frost_top, paper.frost_bottom)
            .box_shadow(shaders::inner_highlight(paper.frost_highlight))
            .box_shadow(shaders::inner_depth(paper.frost_depth))
            .hover(paper.ink.alpha(0.05))
            .press_scale(0.96)
            .motion(BUTTON_MOTION)
            .cursor(Cursor::Pointer)
            .role("button")
            .label("Fix this sentence")
            .help("Fix this sentence · Return")
            .on_press(move |s: &mut State, tx: &mut Tx| {
                fix_sentence(s, tx, target);
            })
            .child(icon(&icons::CORNER_DOWN_LEFT, 13.0).color(paper.muted))
            .child(text("Fix").font(ui_font(11.5, 500.0)).color(paper.ink)),
    )
}

// ---------------------------------------------------------------------------
// Overlay
// ---------------------------------------------------------------------------

/// The full-window proofreading page drawn over the editor while it is open.
pub fn overlay(s: &State, cx: &Cx<State>, p: Paper, dark: bool) -> El {
    let paper = ProofPaper::of(p, dark);
    let look = s.proof.look;
    let doc = &s.proof.doc;
    let measure = look.measure();

    let mut column = col()
        .key(COLUMN_KEY)
        .w_full()
        .max_w(measure)
        .shrink()
        .pt(COLUMN_TOP)
        .pb(COLUMN_BOTTOM);
    column = column.child(
        text(s.proof.title.clone())
            .font(look.title_font())
            .color(paper.ink)
            .w_full()
            .wrap()
            .pb(look.title_gap()),
    );
    if doc.blocks.is_empty() {
        column = column.child(
            text("Nothing to read yet.")
                .font(look.body_font())
                .color(paper.muted),
        );
    }
    for index in 0..doc.blocks.len() {
        column = column.child(block_el(s, doc, index, &paper, look));
    }

    let page = row().w_full().justify_center().px(28.0).child(column);
    let scroll = col()
        .key(SCROLL_KEY)
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .scroll_margin(110.0)
        .scroll_fade(ScrollFade::strength(30.0).blur(14.0))
        .on_scroll_offset_state(|s: &mut State, _at, tx| {
            if s.proof.hover.is_some() {
                s.proof.hover = None;
                tx.animated();
            } else {
                tx.live_only();
            }
        })
        .child(page);

    let mut root = col()
        .key(OVERLAY_KEY)
        .w_full()
        .h_full()
        .absolute(0.0, 0.0)
        .fill(paper.sheet)
        .focusable(true)
        .on_key_preview(|s: &mut State, ev: &KeyEvent, tx: &mut Tx| handle_key(s, ev, tx))
        .on_hover_change(|s: &mut State, inside, tx| {
            if !inside && s.proof.hover.is_some() {
                s.proof.hover = None;
                tx.animated();
            }
        })
        .instant_entrances()
        .transition(Transition::opacity())
        .transition_motion(
            Curve::tween(0.20, Easing::EASE_OUT),
            Curve::tween(0.14, Easing::EASE_IN),
        );
    root = root.child(shaders::paper_surface(
        "proof-paper",
        paper.sheet,
        p.preset,
        false,
    ));
    root = root.child(scroll);
    root = root.child(header(s, &paper));
    if let Some(controls) = controls_bar(s, p, &paper, cx) {
        root = root.child(controls);
    }
    if let Some(chip) = fix_chip(s, cx, &paper) {
        root = root.child(chip);
    }
    if let Some(menu) = voice_menu(s, cx, p) {
        root = root.child(menu);
    }
    root
}

/// Headless snapshot state for `--scene proof` and `--scene proof-dark`.
pub fn scene(dark: bool) -> State {
    let mut state = State::default();
    state.screen = Screen::Editor;
    state.active = 0;
    state.theme_override = Some(dark);
    state.notes[0].private_comments.clear();
    state.notes[0].reviews.clear();
    let body = state.notes[0].body.text.replace(
        "A few small rituals that keep the month bright:",
        "A few small rituals that keep the month bright, [TK a placeholder detail] before the cold settles in:",
    );
    state.notes[0].body = TextEdit::new(body).with_return_inserts_newline(true);
    let text = state.notes[0].body.text.clone();
    let title = note_title_label(&state.notes[0].title.text);
    let note_id = state.notes[0].id;
    state.proof.open = true;
    state.proof.note_id = Some(note_id);
    state.proof.title = title;
    state.proof.doc = parse_document(&text);
    state.proof.text = text;
    state.proof.current = 1.min(state.proof.doc.sentences.len().saturating_sub(1));
    state.proof.voice = Voice::Fake(FakeVoice::new());
    state
}

/// `--scene proof-voice…`: the list of voices open, at one stage of getting the natural one.
pub fn voice_scene(dark: bool, download: Download) -> State {
    let mut state = scene(dark);
    state.proof.download = Some(download);
    state.proof.voice_menu = true;
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(doc: &ProofDoc) -> Vec<String> {
        let mut out = Vec::new();
        for block in &doc.blocks {
            for index in block.sentences.clone() {
                let sentence = &doc.sentences[index];
                out.push(block.text[sentence.range.clone()].to_string());
            }
        }
        out
    }

    fn sentences(text: &str) -> Vec<String> {
        split_sentences(text)
            .into_iter()
            .map(|range| text[range].to_string())
            .collect()
    }

    #[test]
    fn abbreviations_and_decimals_do_not_end_sentences() {
        assert_eq!(
            sentences("Dr. Smith met Mr. Jones at 3.5 p.m. on Tuesday. They talked."),
            vec!["Dr. Smith met Mr. Jones at 3.5 p.m. on Tuesday.", "They talked."]
        );
        assert_eq!(
            sentences("J. K. Rowling wrote it. A. Smith agreed."),
            vec!["J. K. Rowling wrote it.", "A. Smith agreed."]
        );
        assert_eq!(
            sentences("It costs approx. 3.5 euros. That is fine."),
            vec!["It costs approx. 3.5 euros.", "That is fine."]
        );
        assert_eq!(
            sentences("Am 3. Oktober geht es los. Wir kommen."),
            vec!["Am 3. Oktober geht es los.", "Wir kommen."]
        );
    }

    #[test]
    fn questions_exclamations_and_repeated_marks_split() {
        assert_eq!(
            sentences("Are you sure?! Yes! Really? Yes."),
            vec!["Are you sure?!", "Yes!", "Really?", "Yes."]
        );
    }

    #[test]
    fn quotes_stay_with_their_sentence() {
        assert_eq!(
            sentences("\"Hello,\" she said. \"How are you?\" Fine."),
            vec!["\"Hello,\" she said.", "\"How are you?\"", "Fine."]
        );
        assert_eq!(
            sentences("„Hallo.“ Sie ging. Er blieb."),
            vec!["„Hallo.“", "Sie ging.", "Er blieb."]
        );
        assert_eq!(
            sentences("«Привет». Он ушёл."),
            vec!["«Привет».", "Он ушёл."]
        );
    }

    #[test]
    fn german_and_cyrillic_sentences_split() {
        assert_eq!(
            sentences("Guten Tag! Wie geht es Ihnen? Mir geht es gut."),
            vec!["Guten Tag!", "Wie geht es Ihnen?", "Mir geht es gut."]
        );
        assert_eq!(
            sentences("Ich bin z. B. müde. Wir gehen um 3. Uhr."),
            vec!["Ich bin z. B. müde.", "Wir gehen um 3. Uhr."]
        );
        assert_eq!(
            sentences("Привет, мир. Как дела? Хорошо!"),
            vec!["Привет, мир.", "Как дела?", "Хорошо!"]
        );
        assert_eq!(
            sentences("Grüße aus Köln. Schöne Grüße!"),
            vec!["Grüße aus Köln.", "Schöne Grüße!"]
        );
    }

    #[test]
    fn ellipses_split_only_when_a_new_sentence_starts() {
        assert_eq!(
            sentences("Ich weiß nicht... vielleicht. Ich weiß nicht… Vielleicht."),
            vec!["Ich weiß nicht... vielleicht.", "Ich weiß nicht…", "Vielleicht."]
        );
        assert_eq!(
            sentences("Wait... what happened? No idea."),
            vec!["Wait... what happened?", "No idea."]
        );
    }

    #[test]
    fn text_without_a_terminal_mark_is_still_one_sentence() {
        assert_eq!(sentences("A heading phrase"), vec!["A heading phrase"]);
        assert_eq!(sentences("  "), Vec::<String>::new());
        assert_eq!(sentences("One.  "), vec!["One."]);
    }

    #[test]
    fn ranges_are_trimmed_and_on_char_boundaries() {
        let text = "  Grüße.   Zweiter Satz!  ";
        let ranges = split_sentences(text);
        assert_eq!(ranges.len(), 2);
        for range in ranges {
            assert!(text.is_char_boundary(range.start) && text.is_char_boundary(range.end));
            let piece = &text[range];
            assert_eq!(piece, piece.trim());
        }
    }

    #[test]
    fn markdown_renders_as_clean_text_with_styles() {
        let doc = parse_document(
            "## Heading one\n\nFirst line\nsecond line with **bold**, *italic* and `code`, plus a [link](https://example.com).\n",
        );
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(doc.blocks[0].kind, BlockKind::Heading(2));
        assert_eq!(doc.blocks[0].text, "Heading one");
        assert_eq!(
            doc.blocks[1].text,
            "First line second line with bold, italic and code, plus a link."
        );
        let styles = &doc.blocks[1].styles;
        let has = |word: &str, check: &dyn Fn(&StyleRange) -> bool| {
            let at = doc.blocks[1].text.find(word).unwrap();
            styles.iter().any(|style| style.range.start <= at && at < style.range.end && check(style))
        };
        assert!(has("bold", &|style| style.bold));
        assert!(has("italic", &|style| style.italic));
        assert!(has("code", &|style| style.code));
        assert_eq!(texts(&doc)[0], "Heading one");
    }

    #[test]
    fn lists_quotes_checklists_and_code_become_blocks() {
        let md = "A paragraph first. And a second sentence.\n\n> Quoted words.\n> More quoted words.\n\n- Bullet one\n- Bullet two\n\n1. Numbered item\n\n- [x] Done item\n- [ ] Open item\n\n---\n\n```\nlet x = 1;\n```\n\n![alt](photo.png)\n";
        let doc = parse_document(md);
        let kinds: Vec<BlockKind> = doc.blocks.iter().map(|block| block.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                BlockKind::Paragraph,
                BlockKind::Quote,
                BlockKind::ListItem { marker: ListMarker::Bullet, depth: 0 },
                BlockKind::ListItem { marker: ListMarker::Bullet, depth: 0 },
                BlockKind::ListItem { marker: ListMarker::Number(1), depth: 0 },
                BlockKind::ListItem { marker: ListMarker::Check { checked: true }, depth: 0 },
                BlockKind::ListItem { marker: ListMarker::Check { checked: false }, depth: 0 },
                BlockKind::Divider,
                BlockKind::Code,
            ]
        );
        assert_eq!(doc.blocks[0].text, "A paragraph first. And a second sentence.");
        assert_eq!(doc.blocks[1].text, "Quoted words. More quoted words.");
        assert_eq!(doc.blocks[2].text, "Bullet one");
        assert_eq!(doc.blocks[4].text, "Numbered item");
        assert_eq!(doc.blocks[8].text, "let x = 1;");
        // Code, divider and the skipped image have nothing to say.
        assert_eq!(doc.blocks[7].sentences.len(), 0);
        assert_eq!(doc.blocks[8].sentences.len(), 0);
        // Headings and list items stand on their own.
        assert_eq!(texts(&doc)[0], "A paragraph first.");
        assert_eq!(texts(&doc)[1], "And a second sentence.");
        assert_eq!(texts(&doc)[2], "Quoted words.");
        assert_eq!(texts(&doc)[4], "Bullet one");
        assert_eq!(texts(&doc)[5], "Bullet two");
        assert_eq!(texts(&doc)[6], "Numbered item");
        assert_eq!(texts(&doc)[7], "Done item");
        assert_eq!(texts(&doc)[8], "Open item");
    }

    #[test]
    fn list_items_and_headings_are_their_own_sentences() {
        let doc = parse_document("## Heading one\n\nA sentence. Another sentence.\n\n- Item one\n- Item two");
        assert_eq!(
            texts(&doc),
            vec!["Heading one", "A sentence.", "Another sentence.", "Item one", "Item two"]
        );
    }

    #[test]
    fn placeholders_are_soft_italic_and_leave_a_gap_in_speech() {
        let doc = parse_document("We met at [TK some place] yesterday. It was [TK very nice] good.");
        let block = &doc.blocks[0];
        assert_eq!(block.text, "We met at some place yesterday. It was very nice good.");
        let at = block.text.find("some place").unwrap();
        let placeholder = block
            .styles
            .iter()
            .find(|style| style.placeholder && style.range.start <= at && at < style.range.end)
            .expect("the placeholder words are marked");
        assert!(placeholder.italic);
        assert_eq!(placeholder.range, at..at + "some place".len());
        assert_eq!(doc.sentences[0].speech, "We met at yesterday.");
        assert_eq!(doc.sentences[1].speech, "It was good.");
        // A placeholder alone has nothing to say.
        let doc = parse_document("[TK todo] Real words.");
        assert_eq!(doc.blocks[0].text, "todo Real words.");
        assert_eq!(doc.sentences[0].speech, "Real words.");
    }

    #[test]
    fn sentence_sources_point_back_into_the_markdown() {
        let md = "## The heading\n\nFirst sentence. Second one.\n\n- A list item\n\n> A quoted line.";
        let doc = parse_document(md);
        let sources: Vec<&str> = doc
            .sentences
            .iter()
            .map(|sentence| &md[sentence.source.clone()])
            .collect();
        assert_eq!(sources[0], "The heading");
        assert_eq!(sources[1], "First sentence.");
        assert_eq!(sources[2], "Second one.");
        assert_eq!(sources[3], "A list item");
        assert_eq!(sources[4], "A quoted line.");
    }

    #[test]
    fn everything_but_the_current_sentence_is_softened() {
        let doc = parse_document("First one. Second one.");
        let p = Paper::of(false);
        let paper = ProofPaper::of(p, false);
        let spans = block_spans(&doc, 0, 1, &paper);
        let text = doc.blocks[0].text.clone();
        let color_at = |at: usize| {
            spans
                .iter()
                .filter(|span| span.start as usize <= at && at < span.end as usize)
                .filter_map(|span| span.color)
                .last()
                .expect("every byte has a colour")
        };
        let first = color_at(text.find("First").unwrap());
        let second = color_at(text.find("Second").unwrap());
        assert!(first.a < second.a * 0.6, "first {} second {}", first.a, second.a);
        assert!((second.a - paper.ink.a).abs() < 0.001);
    }

    fn sample_state(text: &str) -> State {
        let mut state = State::default();
        state.screen = Screen::Editor;
        state.active = 0;
        state.notes[0].body = TextEdit::new(text.to_string()).with_return_inserts_newline(true);
        state.notes[0].body.set_selection(0, 0);
        state
    }

    #[test]
    fn opening_starts_at_the_caret_paragraph_or_the_top() {
        let text = "First sentence here. Second sentence follows.\n\nThird paragraph starts. And ends.";
        let mut state = sample_state(text);
        let mut tx = Tx::default();
        open(&mut state, &mut tx);
        assert!(state.proof.open);
        assert_eq!(state.proof.current, 0);
        assert_eq!(state.proof.doc.sentences.len(), 4);

        let mut state = sample_state(text);
        let caret = text.find("Third").unwrap();
        state.notes[0].body.set_selection(caret, caret);
        open(&mut state, &mut Tx::default());
        assert_eq!(state.proof.current, 2);
        assert_eq!(state.proof.doc.sentences[2].source.start, caret);
    }

    #[test]
    fn play_speaks_each_sentence_and_pause_stops() {
        let mut state = sample_state("One two three. Four five six.");
        use_fake_speaker(&mut state);
        let mut tx = Tx::default();
        open(&mut state, &mut tx);
        toggle_play(&mut state, &mut tx);
        assert!(state.proof.playing);
        assert_eq!(fake_spoken(&state), vec![("One two three.".to_string(), 175)]);
        toggle_play(&mut state, &mut tx);
        assert!(!state.proof.playing);
        assert_eq!(state.proof.current, 0);

        step(&mut state, &mut tx, 1);
        assert_eq!(state.proof.current, 1);
        toggle_play(&mut state, &mut tx);
        assert_eq!(fake_spoken(&state).last().unwrap().0, "Four five six.");
        fake_finish(&mut state);
        poll(&mut state, 1.0, &mut tx);
        assert!(!state.proof.playing, "playback ends after the last sentence");
        assert_eq!(state.proof.current, 1);
    }

    #[test]
    fn the_next_sentence_speaks_when_the_voice_finishes() {
        let mut state = sample_state("First one. Second one. Third one.");
        use_fake_speaker(&mut state);
        let mut tx = Tx::default();
        open(&mut state, &mut tx);
        toggle_play(&mut state, &mut tx);
        assert_eq!(state.proof.current, 0);
        fake_finish(&mut state);
        poll(&mut state, 1.0, &mut tx);
        assert_eq!(state.proof.current, 1);
        assert_eq!(fake_spoken(&state).last().unwrap().0, "Second one.");
        fake_finish(&mut state);
        poll(&mut state, 2.0, &mut tx);
        assert_eq!(state.proof.current, 2);
        fake_finish(&mut state);
        poll(&mut state, 3.0, &mut tx);
        assert_eq!(state.proof.current, 2);
        assert!(!state.proof.playing);
    }

    #[test]
    fn speed_changes_the_voice_rate() {
        let mut state = sample_state("First one. Second one.");
        use_fake_speaker(&mut state);
        let mut tx = Tx::default();
        open(&mut state, &mut tx);
        toggle_play(&mut state, &mut tx);
        set_speed(&mut state, 0, &mut tx);
        assert_eq!(fake_spoken(&state).last().unwrap().1, 140);
        set_speed(&mut state, 2, &mut tx);
        assert_eq!(fake_spoken(&state).last().unwrap().1, 210);
        set_speed(&mut state, 3, &mut tx);
        assert_eq!(fake_spoken(&state).last().unwrap().1, 263);
        assert_eq!(state.proof.speed, 3);
    }

    #[test]
    fn pressing_a_sentence_moves_the_reading_there() {
        let mut state = sample_state("First one. Second one. Third one.");
        use_fake_speaker(&mut state);
        let mut tx = Tx::default();
        open(&mut state, &mut tx);
        press_sentence(&mut state, 2, &mut tx);
        assert_eq!(state.proof.current, 2);
        assert!(state.proof.playing);
        assert_eq!(fake_spoken(&state).last().unwrap().0, "Third one.");
        // Stepping while playing restarts the voice at the new sentence.
        step(&mut state, &mut tx, -1);
        assert_eq!(state.proof.current, 1);
        assert_eq!(fake_spoken(&state).last().unwrap().0, "Second one.");
    }

    #[test]
    fn fixing_a_sentence_returns_the_caret_to_it() {
        let text = "First sentence. Second sentence here.\n\nThird one.";
        let mut state = sample_state(text);
        let mut tx = Tx::default();
        open(&mut state, &mut tx);
        let target = state.proof.doc.sentences[2].source.clone();
        fix_sentence(&mut state, &mut tx, 2);
        assert!(!state.proof.open);
        assert_eq!(state.notes[0].body.range(), (target.start, target.start));
        assert!(state.proof.return_reveal.is_some());
        assert!(reveal_highlights(&state, state.notes[0].id).is_some());
    }

    #[test]
    fn the_document_follows_an_external_edit_near_the_same_sentence() {
        let mut state = sample_state("First one. Second one. Third one.");
        let mut tx = Tx::default();
        open(&mut state, &mut tx);
        state.proof.current = 1;
        state.notes[0].body = TextEdit::new("First one. Second one. Third one. Fourth one.")
            .with_return_inserts_newline(true);
        poll(&mut state, 1.0, &mut tx);
        assert_eq!(state.proof.doc.sentences.len(), 4);
        assert!(state.proof.current >= 1);
        assert!(state.proof.doc.sentences[state.proof.current]
            .range
            .start
            <= state.proof.doc.blocks[0].text.len());
    }

    #[test]
    fn leaving_when_the_note_switches() {
        let mut state = sample_state("First one. Second one.");
        let mut tx = Tx::default();
        open(&mut state, &mut tx);
        state.active = 1;
        poll(&mut state, 1.0, &mut tx);
        assert!(!state.proof.open);
    }
}
