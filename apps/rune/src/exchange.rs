//! Export and import (DATA-04), matching packages/MatildeKit/Sources/MatildeKit/Exchange/:
//! a note's Markdown read into a small renderer-neutral document (headings, paragraphs,
//! lists, checklists, quotes, code, dividers, images and inline runs), written as PDF, Word
//! (.docx) or Markdown; and importing .md/.txt files or whole folders (an Obsidian vault,
//! say) as ordinary Matilde notes without ever replacing existing files.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};

use crate::workspace::{Result, Workspace, message};

// MARK: - ZIP (stored entries)

/// A minimal ZIP writer (stored entries, no compression) for Word documents and
/// multi-note exports. Dependency-free; file names are UTF-8.
pub struct ZipArchive {
    pub entries: Vec<ZipEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntry {
    pub path: String,
    pub data: Vec<u8>,
}

impl ZipArchive {
    pub fn new() -> Self {
        Self { entries: Vec::new() }
    }

    pub fn add(&mut self, path: &str, data: Vec<u8>) {
        self.entries.push(ZipEntry { path: path.to_string(), data });
    }

    pub fn add_text(&mut self, path: &str, text: &str) {
        self.add(path, text.as_bytes().to_vec());
    }

    /// The archive's bytes. `date` (UTC seconds) is written as every entry's modification time.
    pub fn data(&self, date_secs: i64) -> Vec<u8> {
        let (dos_time, dos_date) = dos_datetime(date_secs);
        let mut output: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for entry in &self.entries {
            let name = entry.path.as_bytes();
            let crc = crc32(&entry.data);
            let offset = output.len() as u32;
            let size = entry.data.len() as u32;
            output.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            output.extend_from_slice(&20u16.to_le_bytes());
            output.extend_from_slice(&0x0800u16.to_le_bytes());
            output.extend_from_slice(&0u16.to_le_bytes());
            output.extend_from_slice(&dos_time.to_le_bytes());
            output.extend_from_slice(&dos_date.to_le_bytes());
            output.extend_from_slice(&crc.to_le_bytes());
            output.extend_from_slice(&size.to_le_bytes());
            output.extend_from_slice(&size.to_le_bytes());
            output.extend_from_slice(&(name.len() as u16).to_le_bytes());
            output.extend_from_slice(&0u16.to_le_bytes());
            output.extend_from_slice(name);
            output.extend_from_slice(&entry.data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0x0800u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&dos_time.to_le_bytes());
            central.extend_from_slice(&dos_date.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name);
        }
        let central_offset = output.len() as u32;
        output.extend_from_slice(&central);
        output.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
        output.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        output.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        output.extend_from_slice(&(central.len() as u32).to_le_bytes());
        output.extend_from_slice(&central_offset.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
        output
    }

    /// Reads the entries of a stored (uncompressed) archive, as written by data().
    #[allow(dead_code)]
    pub fn stored_entries(data: &[u8]) -> Option<Vec<ZipEntry>> {
        let u16_at = |at: usize| -> Option<usize> {
            Some((*data.get(at)? as usize) | ((*data.get(at + 1)? as usize) << 8))
        };
        let u32_at = |at: usize| -> Option<usize> {
            Some(u16_at(at)? | (u16_at(at + 2)? << 16))
        };
        let mut entries = Vec::new();
        let mut index = 0usize;
        while index + 30 <= data.len() && u32_at(index)? == 0x0403_4b50 {
            if u16_at(index + 8)? != 0 {
                return None;
            }
            let size = u32_at(index + 18)?;
            let name_length = u16_at(index + 26)?;
            let extra = u16_at(index + 28)?;
            let name_start = index + 30;
            let data_start = name_start + name_length + extra;
            if data_start + size > data.len() {
                return None;
            }
            let name = String::from_utf8(data[name_start..name_start + name_length].to_vec()).ok()?;
            let content = data[data_start..data_start + size].to_vec();
            if crc32(&content) as usize != u32_at(index + 14)? {
                return None;
            }
            entries.push(ZipEntry { path: name, data: content });
            index = data_start + size;
        }
        Some(entries)
    }
}

fn dos_datetime(date_secs: i64) -> (u16, u16) {
    let date = chrono::DateTime::<Utc>::from_timestamp(date_secs, 0).unwrap_or_else(Utc::now);
    let year = date.format("%Y").to_string().parse::<i32>().unwrap_or(1980).clamp(1980, 2107);
    let month = date.format("%m").to_string().parse::<u32>().unwrap_or(1);
    let day = date.format("%d").to_string().parse::<u32>().unwrap_or(1);
    let hour = date.format("%H").to_string().parse::<u32>().unwrap_or(0);
    let minute = date.format("%M").to_string().parse::<u32>().unwrap_or(0);
    let second = date.format("%S").to_string().parse::<u32>().unwrap_or(0);
    let time = ((hour << 11) | (minute << 5) | (second / 2)) as u16;
    let date_bits = (((year - 1980) << 9) | ((month as i32) << 5) | (day as i32)) as u16;
    (time, date_bits)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 1 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    crc ^ 0xFFFF_FFFF
}

// MARK: - Front matter

/// A leading YAML front matter block, read as simple key: value pairs.
pub struct FrontMatter;

impl FrontMatter {
    pub fn split(text: &str) -> (BTreeMap<String, String>, String) {
        let mut text = text.strip_prefix('\u{FEFF}').unwrap_or(text).to_string();
        let lines: Vec<&str> = text.split('\n').collect();
        if lines.first().map(|line| line.trim()) != Some("---") {
            return (BTreeMap::new(), text);
        }
        let close = lines.iter().enumerate().skip(1).find_map(|(index, line)| {
            let trimmed = line.trim();
            if trimmed == "---" || trimmed == "..." {
                Some(index)
            } else {
                None
            }
        });
        let Some(close) = close else {
            return (BTreeMap::new(), text);
        };
        let mut fields = BTreeMap::new();
        for line in &lines[1..close] {
            let Some(first) = line.chars().next() else { continue };
            if first.is_whitespace() || first == '-' || first == '#' {
                continue;
            }
            let Some(colon) = line.find(':') else { continue };
            let key = line[..colon].trim().to_lowercase();
            let mut value = line[colon + 1..].trim().to_string();
            let baseline = value.chars().count() >= 2;
            if baseline {
                let mut chars = value.chars();
                let quote = chars.next().unwrap_or(' ');
                if (quote == '"' || quote == '\'') && value.ends_with(quote) {
                    let inner: String = value.chars().skip(1).take(value.chars().count() - 2).collect();
                    value = if quote == '"' {
                        inner.replace("\\\"", "\"")
                    } else {
                        inner.replace("''", "'")
                    };
                }
            }
            if !key.is_empty() && !fields.contains_key(&key) {
                fields.insert(key, value);
            }
        }
        let body = lines[(close + 1)..].join("\n");
        text = body.clone();
        (fields, text)
    }

    /// A front matter block with fields in order, values quoted where YAML needs it.
    pub fn block(fields: &[(String, String)]) -> String {
        if fields.is_empty() {
            return String::new();
        }
        let lines: Vec<String> = fields
            .iter()
            .map(|(key, value)| {
                let escaped = value
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', " ");
                format!("{key}: \"{escaped}\"")
            })
            .collect();
        format!("---\n{}\n---\n\n", lines.join("\n"))
    }
}

// MARK: - Export document model

/// A piece of text with one combination of inline styles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strikethrough: bool,
    /// A web or mail link (http, https, mailto); other destinations stay plain text.
    pub link: Option<String>,
}

impl ExportRun {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: false,
            italic: false,
            code: false,
            strikethrough: false,
            link: None,
        }
    }

    fn same_style(&self, other: &Self) -> bool {
        self.bold == other.bold && self.italic == other.italic && self.code == other.code
            && self.strikethrough == other.strikethrough && self.link == other.link
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportListKind {
    Bullet,
    Ordered(i64),
    Task { checked: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportBlock {
    Heading { level: i32, runs: Vec<ExportRun> },
    Paragraph(Vec<ExportRun>),
    /// One list item; level 0 is the outermost list; list numbers consecutive items of one list.
    ListItem { kind: ExportListKind, level: i32, list: i32, runs: Vec<ExportRun> },
    Quote(Vec<ExportRun>),
    Code { text: String, language: String },
    Divider,
    /// A standalone image line. Source is the reference as written (relative to the note).
    Image { alt: String, source: String },
}

impl ExportBlock {
    /// The block's visible text, for tests and plain previews.
    #[allow(dead_code)]
    pub fn plain_text(&self) -> String {
        match self {
            Self::Heading { runs, .. }
            | Self::Paragraph(runs)
            | Self::Quote(runs)
            | Self::ListItem { runs, .. } => runs.iter().map(|run| run.text.as_str()).collect(),
            Self::Code { text, .. } => text.clone(),
            Self::Divider => String::new(),
            Self::Image { alt, .. } => alt.clone(),
        }
    }
}

/// What an export includes besides the writing itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    pub include_title: bool,
    pub include_goal: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self { include_title: true, include_goal: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportDocument {
    /// Shown above the writing when the options include it.
    pub title: Option<String>,
    pub goal: Option<String>,
    pub blocks: Vec<ExportBlock>,
}

impl ExportDocument {
    /// A note as exported: its title and goal (when included and not empty) and its Markdown.
    pub fn from_note(title: &str, goal: &str, markdown: &str, options: ExportOptions) -> Self {
        let title = title.trim();
        let goal = goal.trim();
        Self {
            title: if options.include_title && !title.is_empty() { Some(title.to_string()) } else { None },
            goal: if options.include_goal && !goal.is_empty() { Some(goal.to_string()) } else { None },
            blocks: MarkdownBlocks::parse(markdown),
        }
    }
}

// MARK: - Block parsing

pub struct MarkdownBlocks;

impl MarkdownBlocks {
    /// The Markdown without a leading front matter block.
    pub fn stripping_front_matter(markdown: &str) -> String {
        FrontMatter::split(markdown).1
    }

    pub fn parse(markdown: &str) -> Vec<ExportBlock> {
        let normalized = markdown.replace("\r\n", "\n").replace('\r', "\n");
        let text = Self::stripping_front_matter(&normalized);
        let lines: Vec<&str> = text.split('\n').collect();
        let mut blocks = Vec::new();
        let mut list_number = 0i32;
        let mut top_numbered = false;
        let mut depth_stack: Vec<usize> = Vec::new();
        let mut in_list = false;
        let mut index = 0usize;

        while index < lines.len() {
            let line = lines[index];
            let trimmed = line.trim();

            // Fenced code keeps its lines verbatim until the matching fence (or the end).
            if let Some((marker, language)) = parse_fence(line) {
                let mut body: Vec<&str> = Vec::new();
                index += 1;
                while index < lines.len() {
                    let candidate = lines[index].trim();
                    if candidate.starts_with(&marker) && candidate.chars().all(|c| c == marker.chars().next().unwrap_or(' ')) {
                        break;
                    }
                    body.push(lines[index]);
                    index += 1;
                }
                index += 1;
                blocks.push(ExportBlock::Code { text: body.join("\n"), language });
                in_list = false;
                depth_stack.clear();
                continue;
            }
            index += 1;
            if trimmed.is_empty() {
                continue;
            }
            if let Some((level, content)) = parse_heading_line(line) {
                if !content.is_empty() {
                    blocks.push(ExportBlock::Heading { level, runs: MarkdownRuns::parse(content) });
                }
                in_list = false;
                depth_stack.clear();
                continue;
            }
            if is_divider_line(line) {
                blocks.push(ExportBlock::Divider);
                in_list = false;
                depth_stack.clear();
                continue;
            }
            if let Some((alt, source)) = parse_image_line(line) {
                blocks.push(ExportBlock::Image { alt, source });
                in_list = false;
                depth_stack.clear();
                continue;
            }
            if let Some(item) = parse_list_line(line) {
                let columns = indent_columns(item.indent);
                if in_list {
                    while let Some(top) = depth_stack.last() {
                        if *top >= columns {
                            depth_stack.pop();
                        } else {
                            break;
                        }
                    }
                }
                let level = if in_list { depth_stack.len().min(5) as i32 } else { 0 };
                let kind = match item.task {
                    Some(checked) => ExportListKind::Task { checked },
                    None => match item.ordered_number {
                        Some(number) => ExportListKind::Ordered(number),
                        None => ExportListKind::Bullet,
                    },
                };
                let numbered = matches!(kind, ExportListKind::Ordered(_));
                if !in_list || (level == 0 && numbered != top_numbered) {
                    list_number += 1;
                    in_list = true;
                }
                if level == 0 {
                    top_numbered = numbered;
                }
                depth_stack.push(columns);
                blocks.push(ExportBlock::ListItem {
                    kind,
                    level,
                    list: list_number,
                    runs: MarkdownRuns::parse(item.content),
                });
                continue;
            }
            if trimmed.starts_with('>') {
                let mut content = trimmed;
                while let Some(rest) = content.strip_prefix('>') {
                    content = rest.trim_start_matches([' ', '\t']);
                }
                let quoted = content.trim();
                if !quoted.is_empty() {
                    blocks.push(ExportBlock::Quote(MarkdownRuns::parse(quoted)));
                }
                in_list = false;
                depth_stack.clear();
                continue;
            }
            blocks.push(ExportBlock::Paragraph(MarkdownRuns::parse(trimmed)));
            in_list = false;
            depth_stack.clear();
        }
        blocks
    }
}

fn indent_columns(indent: &str) -> usize {
    indent.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

fn strip_leading_spaces(line: &str) -> (&str, usize) {
    let spaces = line.bytes().take_while(|b| *b == b' ').count();
    (&line[spaces..], spaces)
}

fn parse_fence(line: &str) -> Option<(String, String)> {
    let (rest, spaces) = strip_leading_spaces(line);
    if spaces > 3 {
        return None;
    }
    let marker_char = rest.chars().next()?;
    if marker_char != '`' && marker_char != '~' {
        return None;
    }
    let marker_len = rest.chars().take_while(|c| *c == marker_char).count();
    if marker_len < 3 {
        return None;
    }
    let marker: String = std::iter::repeat(marker_char).take(marker_len).collect();
    let after = rest[marker_len..].trim();
    let language: String = after.chars().take_while(|c| !c.is_whitespace() && *c != '`').collect();
    Some((marker, language))
}

fn parse_heading_line(line: &str) -> Option<(i32, &str)> {
    let (rest, spaces) = strip_leading_spaces(line);
    if spaces > 3 {
        return None;
    }
    let hashes = rest.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let after = &rest[hashes..];
    if !(after.starts_with(' ') || after.starts_with('\t')) {
        return None;
    }
    let mut content = after.trim();
    // Strip a closing run of hashes.
    let trimmed_end = content.trim_end_matches('#').trim_end();
    if trimmed_end.len() < content.len() && content.ends_with('#') {
        if let Some(before) = content[..trimmed_end.len()].chars().last() {
            if before == ' ' || before == '\t' {
                content = trimmed_end.trim();
            }
        }
    }
    Some((hashes as i32, content.trim()))
}

fn is_divider_line(line: &str) -> bool {
    let (rest, spaces) = strip_leading_spaces(line);
    if spaces > 3 {
        return false;
    }
    let trimmed = rest.trim();
    let mut marker: Option<char> = None;
    let mut count = 0;
    for character in trimmed.chars() {
        if character == ' ' || character == '\t' {
            continue;
        }
        match marker {
            None => {
                if matches!(character, '-' | '*' | '_') {
                    marker = Some(character);
                    count = 1;
                } else {
                    return false;
                }
            }
            Some(m) if character == m => count += 1,
            _ => return false,
        }
    }
    count >= 3
}

fn parse_image_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("![")?;
    let close = rest.find(']')?;
    let alt = rest[..close].to_string();
    let after = rest[close + 1..].strip_prefix('(')?;
    let inner = after.strip_suffix(')')?;
    let mut destination = inner.trim().to_string();
    if let Some(stripped) = destination.strip_prefix('<') {
        if let Some(end) = stripped.find('>') {
            destination = stripped[..end].to_string();
        }
    } else if let Some(space) = destination.find(|c: char| c == ' ' || c == '\t') {
        if destination[space..].contains('"') {
            destination = destination[..space].to_string();
        }
    }
    if destination.is_empty() {
        return None;
    }
    Some((alt, destination))
}

struct ListLine<'a> {
    indent: &'a str,
    task: Option<bool>,
    ordered_number: Option<i64>,
    content: &'a str,
}

fn parse_list_line(line: &str) -> Option<ListLine<'_>> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    let indent = &line[..i];
    if i >= bytes.len() {
        return None;
    }
    let (ordered_number, marker_end) = if matches!(bytes[i], b'-' | b'*' | b'+') {
        (None, i + 1)
    } else {
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_digit() && j - i < 9 {
            j += 1;
        }
        if j > i && j < bytes.len() && matches!(bytes[j], b'.' | b')') {
            let number = line[i..j].parse::<i64>().ok()?;
            (Some(number), j + 1)
        } else {
            return None;
        }
    };
    let mut after = marker_end;
    // An ordered marker needs whitespace or end of line after it; a bullet too.
    if after < bytes.len() && bytes[after] != b' ' && bytes[after] != b'\t' {
        // Empty list item like "-" or "1."
        if after == bytes.len() {
            return Some(ListLine { indent, task: None, ordered_number, content: "" });
        }
        return None;
    }
    while after < bytes.len() && (bytes[after] == b' ' || bytes[after] == b'\t') {
        after += 1;
    }
    // Optional task box.
    let mut task = None;
    if after + 3 <= bytes.len()
        && bytes[after] == b'['
        && matches!(bytes[after + 1], b' ' | b'x' | b'X')
        && bytes[after + 2] == b']'
    {
        task = Some(bytes[after + 1] != b' ');
        let mut next = after + 3;
        let mut seen_space = false;
        while next < bytes.len() && (bytes[next] == b' ' || bytes[next] == b'\t') {
            next += 1;
            seen_space = true;
        }
        if seen_space || next == bytes.len() {
            after = next;
        }
    }
    Some(ListLine { indent, task, ordered_number, content: &line[after..] })
}

// MARK: - Inline parsing

#[derive(Clone, Copy, PartialEq, Eq)]
struct RunStyle {
    bold: bool,
    italic: bool,
    strikethrough: bool,
}

pub struct MarkdownRuns;

impl MarkdownRuns {
    pub fn parse(text: &str) -> Vec<ExportRun> {
        let chars: Vec<char> = text.chars().collect();
        let mut runs: Vec<ExportRun> = Vec::new();
        parse_runs(&chars, RunStyle { bold: false, italic: false, strikethrough: false }, None, &mut runs);
        merge_runs(runs)
    }

    /// Visible text only, for titles and plain previews.
    pub fn plain(text: &str) -> String {
        Self::parse(text).into_iter().map(|run| run.text).collect()
    }
}

fn push_run(runs: &mut Vec<ExportRun>, text: String, style: RunStyle, link: Option<&str>) {
    if text.is_empty() {
        return;
    }
    runs.push(ExportRun {
        text,
        bold: style.bold,
        italic: style.italic,
        code: false,
        strikethrough: style.strikethrough,
        link: link.map(str::to_string),
    });
}

fn merge_runs(runs: Vec<ExportRun>) -> Vec<ExportRun> {
    let mut out: Vec<ExportRun> = Vec::new();
    for run in runs {
        if run.text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.same_style(&run) => last.text.push_str(&run.text),
            _ => out.push(run),
        }
    }
    out
}

fn parse_runs(chars: &[char], style: RunStyle, link: Option<&str>, runs: &mut Vec<ExportRun>) {
    let mut buffer = String::new();
    let flush = |buffer: &mut String, runs: &mut Vec<ExportRun>| {
        if !buffer.is_empty() {
            push_run(runs, std::mem::take(buffer), style, link);
        }
    };
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        // Escapes.
        if c == '\\' && i + 1 < chars.len() && is_escapable(chars[i + 1]) {
            buffer.push(chars[i + 1]);
            i += 2;
            continue;
        }
        // Code spans: a run of backticks up to the same run.
        if c == '`' {
            let ticks = run_length(chars, i);
            let needle: Vec<char> = std::iter::repeat('`').take(ticks).collect();
            if let Some(close) = find_sequence(chars, &needle, i + ticks, true) {
                flush(&mut buffer, runs);
                let mut code: String = chars[i + ticks..close].iter().collect();
                if code.chars().count() > 2 && code.starts_with(' ') && code.ends_with(' ') {
                    code = code.chars().skip(1).take(code.chars().count() - 2).collect();
                }
                runs.push(ExportRun {
                    text: code,
                    bold: style.bold,
                    italic: style.italic,
                    code: true,
                    strikethrough: style.strikethrough,
                    link: link.map(str::to_string),
                });
                i = close + ticks;
                continue;
            }
            for _ in 0..ticks {
                buffer.push('`');
            }
            i += ticks;
            continue;
        }
        // Inline images inside text: keep their description.
        if c == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
            if let Some(syntax) = link_syntax(chars, i + 1) {
                let inner: String = chars[i + 2..syntax.label_end].iter().collect();
                buffer.push_str(&inner);
                i = syntax.end;
                continue;
            }
        }
        // Links: [label](destination).
        if c == '[' {
            if let Some(syntax) = link_syntax(chars, i) {
                flush(&mut buffer, runs);
                let inner_link = if link.is_none() { web_destination(&syntax.destination) } else { None };
                let label: Vec<char> = chars[i + 1..syntax.label_end].to_vec();
                parse_runs(&label, style, inner_link.as_deref().or(link), runs);
                i = syntax.end;
                continue;
            }
        }
        // Autolinks: <https://…>.
        if c == '<' {
            if let Some(close) = chars[i + 1..].iter().position(|ch| *ch == '>').map(|offset| i + 1 + offset) {
                let candidate: String = chars[i + 1..close].iter().collect();
                if !candidate.contains(' ') {
                    let destination_candidate = if candidate.contains('@') && !candidate.contains(':') {
                        format!("mailto:{candidate}")
                    } else {
                        candidate.clone()
                    };
                    if let Some(destination) = web_destination(&destination_candidate) {
                        flush(&mut buffer, runs);
                        let inner_link = if link.is_none() { Some(destination) } else { None };
                        runs.push(ExportRun {
                            text: candidate,
                            bold: style.bold,
                            italic: style.italic,
                            code: false,
                            strikethrough: style.strikethrough,
                            link: inner_link.or_else(|| link.map(str::to_string)),
                        });
                        i = close + 1;
                        continue;
                    }
                }
            }
        }
        // Emphasis, strikethrough and highlight.
        if c == '*' || c == '_' || c == '~' || c == '=' {
            let count = run_length(chars, i);
            if let Some((length, close)) = emphasis_span(chars, i, c, count) {
                flush(&mut buffer, runs);
                let mut inner = style;
                match (c, length) {
                    ('~', _) => inner.strikethrough = true,
                    ('=', _) => {}
                    (_, 3) => {
                        inner.bold = true;
                        inner.italic = true;
                    }
                    (_, 2) => inner.bold = true,
                    _ => inner.italic = true,
                }
                let inside: Vec<char> = chars[i + length..close].to_vec();
                parse_runs(&inside, inner, link, runs);
                i = close + length;
                continue;
            }
            for _ in 0..count {
                buffer.push(c);
            }
            i += count;
            continue;
        }
        buffer.push(c);
        i += 1;
    }
    flush(&mut buffer, runs);
}

fn is_escapable(c: char) -> bool {
    "\\`*_{}[]()#+-.!|~=<>\"'".contains(c)
}

fn run_length(chars: &[char], index: usize) -> usize {
    let marker = chars[index];
    let mut end = index;
    while end < chars.len() && chars[end] == marker {
        end += 1;
    }
    end - index
}

fn find_sequence(chars: &[char], needle: &[char], start: usize, exact: bool) -> Option<usize> {
    if needle.is_empty() || start + needle.len() > chars.len() {
        return None;
    }
    let mut i = start;
    while i + needle.len() <= chars.len() {
        if chars[i..i + needle.len()] == *needle {
            if exact {
                let before = i > 0 && chars[i - 1] == needle[0] && i > start;
                let after = i + needle.len() < chars.len() && chars[i + needle.len()] == needle[0];
                if !before && !after {
                    return Some(i);
                }
                i += run_length(chars, i);
                continue;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

/// An emphasis span opening at index: the delimiter length used and where it closes.
fn emphasis_span(chars: &[char], index: usize, marker: char, count: usize) -> Option<(usize, usize)> {
    let lengths: Vec<usize> = match marker {
        '~' | '=' => {
            if count == 2 {
                vec![2]
            } else {
                Vec::new()
            }
        }
        _ => (1..=count.min(3)).rev().collect(),
    };
    // Underscores only open and close at word boundaries (snake_case stays as it is).
    if marker == '_' && index > 0 && (chars[index - 1].is_alphanumeric()) {
        return None;
    }
    for length in lengths {
        let open = index + length;
        if open >= chars.len() || chars[open].is_whitespace() {
            continue;
        }
        let mut i = open;
        while i < chars.len() {
            if chars[i] == '\\' {
                i += 2;
                continue;
            }
            if chars[i] == '`' {
                let ticks = run_length(chars, i);
                let needle: Vec<char> = std::iter::repeat('`').take(ticks).collect();
                if let Some(close) = find_sequence(chars, &needle, i + ticks, true) {
                    i = close + ticks;
                    continue;
                }
                i += ticks;
                continue;
            }
            if chars[i] != marker {
                i += 1;
                continue;
            }
            let found = run_length(chars, i);
            if found >= length && i > open && !chars[i - 1].is_whitespace() {
                let after = i + found;
                let word_follows = after < chars.len() && chars[after].is_alphanumeric();
                if !(marker == '_' && word_follows) {
                    if found == length {
                        return Some((length, i));
                    }
                    if !(length == 1 && found == 2) {
                        return Some((length, i + found - length));
                    }
                }
            }
            i += found;
        }
    }
    None
}

struct LinkSyntax {
    label_end: usize,
    destination: String,
    end: usize,
}

fn link_syntax(chars: &[char], index: usize) -> Option<LinkSyntax> {
    if chars.get(index) != Some(&'[') {
        return None;
    }
    let mut depth = 0i32;
    let mut i = index;
    let mut label_end = None;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == '[' {
            depth += 1;
        }
        if chars[i] == ']' {
            depth -= 1;
            if depth == 0 {
                label_end = Some(i);
                break;
            }
        }
        i += 1;
    }
    let label_end = label_end?;
    if label_end + 1 >= chars.len() || chars[label_end + 1] != '(' {
        return None;
    }
    let mut j = label_end + 2;
    let mut parens = 0i32;
    while j < chars.len() {
        if chars[j] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == '(' {
            parens += 1;
        }
        if chars[j] == ')' {
            if parens == 0 {
                break;
            }
            parens -= 1;
        }
        j += 1;
    }
    if j >= chars.len() {
        return None;
    }
    let mut destination: String = chars[label_end + 2..j].iter().collect::<String>().trim().to_string();
    if let Some(space) = destination.find(' ') {
        if destination[space..].contains('"') {
            destination = destination[..space].to_string();
        }
    }
    if destination.starts_with('<') && destination.ends_with('>') {
        destination = destination.chars().skip(1).take(destination.chars().count() - 2).collect();
    }
    Some(LinkSyntax { label_end, destination, end: j + 1 })
}

fn web_destination(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    if let Some(rest) = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://")) {
        if rest.is_empty() {
            return None;
        }
        return Some(text.to_string());
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        if rest.is_empty() {
            return None;
        }
        return Some(text.to_string());
    }
    None
}

// MARK: - Word (.docx) writer

/// Page size in twentieths of a point, chosen from the region (US Letter or A4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageSize {
    pub width: i32,
    pub height: i32,
}

impl PageSize {
    pub const LETTER: PageSize = PageSize { width: 12240, height: 15840 };
    pub const A4: PageSize = PageSize { width: 11906, height: 16838 };

    /// A4 outside the regions that use US Letter.
    pub fn default_page() -> Self {
        Self::A4
    }
}

/// Side margins: 1.25 inch; top and bottom 1 inch.
const DOCX_SIDE_MARGIN: i32 = 1800;
const DOCX_VERTICAL_MARGIN: i32 = 1440;
const DOCX_INK: &str = "3D4038";
const DOCX_MUTED: &str = "7A7A6E";
const DOCX_ACCENT: &str = "7A523B";
const DOCX_SERIF: &str = "Georgia";
const DOCX_MONO: &str = "Menlo";

const NS_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS_PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

/// A small, dependency-free Word writer. Notes map onto Word's built-in styles (Title,
/// Subtitle, Heading 1-6, Quote, List Paragraph with real bullets and numbering, Hyperlink).
pub fn docx_data(
    document: &ExportDocument,
    page: PageSize,
    image: &dyn Fn(&str) -> Option<Vec<u8>>,
    date_secs: i64,
) -> Vec<u8> {
    let mut body = DocxBody {
        page,
        image,
        links: Vec::new(),
        media: Vec::new(),
        ordered_lists: BTreeMap::new(),
        next_num_id: 2,
        drawing_id: 1,
    };
    let document_xml = body.document(document);
    let mut archive = ZipArchive::new();
    archive.add_text("[Content_Types].xml", &docx_content_types(&body.media));
    archive.add_text("_rels/.rels", DOCX_ROOT_RELATIONSHIPS);
    archive.add_text("docProps/core.xml", &docx_core(&document.title.clone().unwrap_or_default(), date_secs));
    archive.add_text("docProps/app.xml", DOCX_APP);
    archive.add_text("word/document.xml", &document_xml);
    archive.add_text("word/styles.xml", docx_styles_const());
    archive.add_text("word/numbering.xml", &body.numbering());
    archive.add_text("word/footer1.xml", DOCX_FOOTER);
    archive.add_text("word/_rels/document.xml.rels", &body.relationships());
    for (name, data, _) in &body.media {
        archive.add(&format!("word/media/{name}"), data.clone());
    }
    archive.data(date_secs)
}

struct DocxBody<'a> {
    page: PageSize,
    image: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    links: Vec<String>,
    media: Vec<(String, Vec<u8>, String)>,
    /// Ordered lists, each with its own restartable numbering instance: (numId, start).
    ordered_lists: BTreeMap<i32, (i32, i64)>,
    next_num_id: i32,
    drawing_id: i32,
}

impl DocxBody<'_> {
    fn text_width_twips(&self) -> i32 {
        self.page.width - 2 * DOCX_SIDE_MARGIN
    }

    fn document(&mut self, document: &ExportDocument) -> String {
        let mut xml = String::new();
        if let Some(title) = &document.title {
            xml += &self.paragraph("Title", &[ExportRun::new(title.clone())], None, "", false);
        }
        if let Some(goal) = &document.goal {
            xml += &self.paragraph("Subtitle", &[ExportRun::new(goal.clone())], None, "", false);
        }
        for block in &document.blocks {
            xml += &self.block(block);
        }
        if xml.is_empty() {
            xml = "<w:p/>".to_string();
        }
        let sect = format!(
            "<w:sectPr><w:footerReference w:type=\"default\" r:id=\"rIdFooter\"/><w:pgSz w:w=\"{}\" w:h=\"{}\"/><w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr>",
            self.page.width, self.page.height, DOCX_VERTICAL_MARGIN, DOCX_SIDE_MARGIN, DOCX_VERTICAL_MARGIN, DOCX_SIDE_MARGIN
        );
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:document xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\" xmlns:wp=\"{NS_WP}\" xmlns:a=\"{NS_A}\" xmlns:pic=\"{NS_PIC}\"><w:body>{xml}{sect}</w:body></w:document>"
        )
    }

    fn block(&mut self, block: &ExportBlock) -> String {
        match block {
            ExportBlock::Heading { level, runs } => {
                let level = (*level).clamp(1, 6);
                self.paragraph(&format!("Heading{level}"), runs, None, "", false)
            }
            ExportBlock::Paragraph(runs) => self.paragraph("", runs, None, "", false),
            ExportBlock::Quote(runs) => self.paragraph("Quote", runs, None, "", false),
            ExportBlock::ListItem { kind, level, list, runs } => match kind {
                ExportListKind::Bullet => self.paragraph("ListParagraph", runs, Some((1, *level)), "", false),
                ExportListKind::Ordered(number) => {
                    let entry = self.ordered_lists.get(list).copied().unwrap_or_else(|| {
                        let id = self.next_num_id;
                        self.next_num_id += 1;
                        (id, *number)
                    });
                    self.ordered_lists.insert(*list, entry);
                    self.paragraph("ListParagraph", runs, Some((entry.0, *level)), "", false)
                }
                ExportListKind::Task { checked } => {
                    let indent = 720 * (level + 1);
                    let properties = format!("<w:ind w:left=\"{indent}\" w:hanging=\"360\"/>");
                    let mut task_runs = vec![ExportRun::new(if *checked { "☑\t" } else { "☐\t" })];
                    task_runs.extend(runs.iter().cloned());
                    self.paragraph("ListParagraph", &task_runs, None, &properties, *checked)
                }
            },
            ExportBlock::Code { text, .. } => {
                let lines: Vec<&str> = text.split('\n').collect();
                let mut runs = String::new();
                for (index, line) in lines.iter().enumerate() {
                    if index > 0 {
                        runs += "<w:r><w:br/></w:r>";
                    }
                    runs += &format!("<w:r>{}</w:r>", docx_text_xml(line));
                }
                format!("<w:p><w:pPr><w:pStyle w:val=\"CodeBlock\"/></w:pPr>{runs}</w:p>")
            }
            ExportBlock::Divider => "<w:p><w:pPr><w:pStyle w:val=\"Divider\"/></w:pPr></w:p>".to_string(),
            ExportBlock::Image { alt, source } => {
                let Some(data) = (self.image)(source) else {
                    return if alt.is_empty() {
                        String::new()
                    } else {
                        let italic = ExportRun { text: alt.clone(), bold: false, italic: true, code: false, strikethrough: false, link: None };
                        self.paragraph("", &[italic], None, "", false)
                    };
                };
                let Some(size) = ImageSize::read(&data) else {
                    return if alt.is_empty() {
                        String::new()
                    } else {
                        let italic = ExportRun { text: alt.clone(), bold: false, italic: true, code: false, strikethrough: false, link: None };
                        self.paragraph("", &[italic], None, "", false)
                    };
                };
                self.drawing(&data, &size, alt)
            }
        }
    }

    fn paragraph(
        &mut self,
        style: &str,
        runs: &[ExportRun],
        numbering: Option<(i32, i32)>,
        extra_properties: &str,
        muted: bool,
    ) -> String {
        let mut properties = String::new();
        if !style.is_empty() {
            properties += &format!("<w:pStyle w:val=\"{style}\"/>");
        }
        if let Some((num_id, level)) = numbering {
            properties += &format!("<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>");
        }
        properties += extra_properties;
        let content: String = runs
            .iter()
            .map(|run| self.run(run, if muted { Some(DOCX_MUTED) } else { None }))
            .collect();
        let ppr = if properties.is_empty() {
            String::new()
        } else {
            format!("<w:pPr>{properties}</w:pPr>")
        };
        format!("<w:p>{ppr}{content}</w:p>")
    }

    fn run(&mut self, run: &ExportRun, color: Option<&str>) -> String {
        let mut properties = String::new();
        if run.link.is_some() {
            properties += "<w:rStyle w:val=\"Hyperlink\"/>";
        } else if run.code {
            properties += "<w:rStyle w:val=\"InlineCode\"/>";
        }
        if run.bold {
            properties += "<w:b/>";
        }
        if run.italic {
            properties += "<w:i/>";
        }
        if run.strikethrough {
            properties += "<w:strike/>";
        }
        if let Some(color) = color {
            if run.link.is_none() {
                properties += &format!("<w:color w:val=\"{color}\"/>");
            }
        }
        let rpr = if properties.is_empty() {
            String::new()
        } else {
            format!("<w:rPr>{properties}</w:rPr>")
        };
        let xml = format!("<w:r>{rpr}{}</w:r>", docx_text_xml(&run.text));
        match &run.link {
            None => xml,
            Some(link) => {
                let id = self.link_id(link);
                format!("<w:hyperlink r:id=\"{id}\" w:history=\"1\">{xml}</w:hyperlink>")
            }
        }
    }

    fn link_id(&mut self, link: &str) -> String {
        if let Some(index) = self.links.iter().position(|existing| existing == link) {
            return format!("rIdLink{}", index + 1);
        }
        self.links.push(link.to_string());
        format!("rIdLink{}", self.links.len())
    }

    fn drawing(&mut self, data: &[u8], size: &ImageSize, alt: &str) -> String {
        let id = format!("rIdImage{}", self.media.len() + 1);
        let name = format!("image{}.{}", self.media.len() + 1, size.format);
        self.media.push((name.clone(), data.to_vec(), id.clone()));
        let max_width = self.text_width_twips() as f64 * 635.0;
        let max_height = 8.0 * 914400.0;
        let mut width = size.width as f64 * 9525.0;
        let mut height = size.height as f64 * 9525.0;
        let scale = (1.0f64).min(max_width / width).min(max_height / height);
        width *= scale;
        height *= scale;
        let cx = width as i64;
        let cy = height as i64;
        let number = self.drawing_id;
        self.drawing_id += 1;
        format!(
            "<w:p><w:pPr><w:pStyle w:val=\"Picture\"/></w:pPr><w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{number}\" name=\"Picture {number}\" descr=\"{}\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{number}\" name=\"{name}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>",
            xml_escape(alt)
        )
    }

    fn relationships(&self) -> String {
        let mut xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rIdStyles\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/><Relationship Id=\"rIdNumbering\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/><Relationship Id=\"rIdFooter\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer\" Target=\"footer1.xml\"/>"
        );
        for (index, link) in self.links.iter().enumerate() {
            xml += &format!(
                "<Relationship Id=\"rIdLink{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>",
                index + 1,
                xml_escape(link)
            );
        }
        for (name, _, id) in &self.media {
            xml += &format!(
                "<Relationship Id=\"{id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"media/{name}\"/>"
            );
        }
        xml + "</Relationships>"
    }

    fn numbering(&self) -> String {
        let bullets = ["•", "◦", "▪", "•", "◦", "▪"];
        let formats = ["decimal", "lowerLetter", "lowerRoman", "decimal", "lowerLetter", "lowerRoman"];
        let level = |index: usize, format: &str, text: &str| -> String {
            format!(
                "<w:lvl w:ilvl=\"{index}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
                720 * (index + 1)
            )
        };
        let mut xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:numbering xmlns:w=\"{NS_W}\"><w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"hybridMultilevel\"/>"
        );
        for index in 0..6 {
            xml += &level(index, "bullet", bullets[index]);
        }
        xml += "</w:abstractNum><w:abstractNum w:abstractNumId=\"1\"><w:multiLevelType w:val=\"hybridMultilevel\"/>";
        for index in 0..6 {
            xml += &level(index, formats[index], &format!("%{}.", index + 1));
        }
        xml += "</w:abstractNum><w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>";
        let mut lists: Vec<&(i32, i64)> = self.ordered_lists.values().collect();
        lists.sort_by_key(|entry| entry.0);
        for (num_id, start) in lists {
            xml += &format!("<w:num w:numId=\"{num_id}\"><w:abstractNumId w:val=\"1\"/>");
            for index in 0..6 {
                let value = if index == 0 { *start } else { 1 };
                xml += &format!("<w:lvlOverride w:ilvl=\"{index}\"><w:startOverride w:val=\"{value}\"/></w:lvlOverride>");
            }
            xml += "</w:num>";
        }
        xml + "</w:numbering>"
    }
}

/// <w:t> runs for text, with tabs as <w:tab/>; characters XML can't hold are dropped.
fn docx_text_xml(text: &str) -> String {
    text.split('\t')
        .map(|part| format!("<w:t xml:space=\"preserve\">{}</w:t>", xml_escape(part)))
        .collect::<Vec<_>>()
        .join("<w:tab/>")
}

fn xml_escape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            '\u{9}' | '\u{a}' | '\u{d}' => result.push(character),
            c if (c as u32) >= 0x20 && c != '\u{fffe}' && c != '\u{ffff}' => result.push(c),
            _ => {}
        }
    }
    result
}

const DOCX_ROOT_RELATIONSHIPS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/><Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties\" Target=\"docProps/app.xml\"/></Relationships>";

const DOCX_APP: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>Matilde</Application></Properties>";

const DOCX_FOOTER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:ftr xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:p><w:pPr><w:pStyle w:val=\"Footer\"/><w:jc w:val=\"center\"/></w:pPr><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p></w:ftr>";

fn docx_content_types(media: &[(String, Vec<u8>, String)]) -> String {
    let mut extensions: Vec<String> = media
        .iter()
        .filter_map(|(name, _, _)| name.rsplit_once('.').map(|(_, ext)| ext.to_string()))
        .collect();
    extensions.sort();
    extensions.dedup();
    let mut defaults = String::new();
    for ext in extensions {
        let mime = if ext == "jpg" { "jpeg".to_string() } else { ext.clone() };
        defaults += &format!("<Default Extension=\"{ext}\" ContentType=\"image/{mime}\"/>");
    }
    let main = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>{defaults}<Override PartName=\"/word/document.xml\" ContentType=\"{main}.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"{main}.styles+xml\"/><Override PartName=\"/word/numbering.xml\" ContentType=\"{main}.numbering+xml\"/><Override PartName=\"/word/footer1.xml\" ContentType=\"{main}.footer+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/><Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/></Types>"
    )
}

fn docx_core(title: &str, date_secs: i64) -> String {
    let stamp = chrono::DateTime::<Utc>::from_timestamp(date_secs, 0)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Secs, true);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><dc:title>{}</dc:title><dcterms:created xsi:type=\"dcterms:W3CDTF\">{stamp}</dcterms:created><dcterms:modified xsi:type=\"dcterms:W3CDTF\">{stamp}</dcterms:modified></cp:coreProperties>",
        xml_escape(title)
    )
}

fn docx_styles() -> String {
    fn heading(level: i32, size: i32, before: i32, after: i32) -> String {
        format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"Heading{level}\"><w:name w:val=\"heading {level}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:uiPriority w:val=\"9\"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before=\"{before}\" w:after=\"{after}\" w:line=\"276\" w:lineRule=\"auto\"/><w:outlineLvl w:val=\"{}\"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/></w:rPr></w:style>",
            level - 1
        )
    }
    let headings = format!(
        "{}{}{}{}{}{}",
        heading(1, 33, 480, 140), heading(2, 29, 400, 120), heading(3, 26, 320, 100),
        heading(4, 23, 280, 80), heading(5, 23, 280, 80), heading(6, 23, 280, 80)
    );
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:styles xmlns:w=\"{NS_W}\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"{DOCX_SERIF}\" w:hAnsi=\"{DOCX_SERIF}\" w:eastAsia=\"{DOCX_SERIF}\" w:cs=\"{DOCX_SERIF}\"/><w:color w:val=\"{DOCX_INK}\"/><w:sz w:val=\"23\"/><w:szCs w:val=\"23\"/><w:lang w:val=\"en-US\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"180\" w:line=\"348\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style><w:style w:type=\"paragraph\" w:styleId=\"Title\"><w:name w:val=\"Title\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Subtitle\"/><w:uiPriority w:val=\"10\"/><w:qFormat/><w:pPr><w:spacing w:after=\"120\" w:line=\"264\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val=\"44\"/><w:szCs w:val=\"44\"/></w:rPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"Subtitle\"><w:name w:val=\"Subtitle\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:uiPriority w:val=\"11\"/><w:qFormat/><w:pPr><w:spacing w:after=\"480\"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val=\"{DOCX_MUTED}\"/><w:sz w:val=\"24\"/><w:szCs w:val=\"24\"/></w:rPr></w:style>{headings}<w:style w:type=\"paragraph\" w:styleId=\"Quote\"><w:name w:val=\"Quote\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:uiPriority w:val=\"29\"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val=\"single\" w:sz=\"12\" w:space=\"12\" w:color=\"{DOCX_ACCENT}\"/></w:pBdr><w:spacing w:after=\"60\"/><w:ind w:left=\"360\" w:right=\"360\"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val=\"{DOCX_MUTED}\"/></w:rPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"ListParagraph\"><w:name w:val=\"List Paragraph\"/><w:basedOn w:val=\"Normal\"/><w:uiPriority w:val=\"34\"/><w:qFormat/><w:pPr><w:spacing w:after=\"60\"/><w:ind w:left=\"720\"/><w:contextualSpacing/></w:pPr></w:style><w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"CodeBlock\"><w:name w:val=\"Code Block\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F3F1EC\"/><w:spacing w:after=\"180\" w:line=\"264\" w:lineRule=\"auto\"/><w:ind w:left=\"120\" w:right=\"120\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"{DOCX_MONO}\" w:hAnsi=\"{DOCX_MONO}\" w:cs=\"{DOCX_MONO}\"/><w:sz w:val=\"19\"/><w:szCs w:val=\"19\"/></w:rPr></w:style><w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"Divider\"><w:name w:val=\"Divider\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"1\" w:color=\"D6D2C8\"/></w:pBdr><w:spacing w:before=\"240\" w:after=\"360\"/><w:ind w:left=\"3000\" w:right=\"3000\"/></w:pPr></w:style><w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"Picture\"><w:name w:val=\"Picture\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:before=\"120\" w:after=\"240\"/><w:jc w:val=\"center\"/></w:pPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"Footer\"><w:name w:val=\"footer\"/><w:basedOn w:val=\"Normal\"/><w:rPr><w:color w:val=\"{DOCX_MUTED}\"/><w:sz w:val=\"18\"/><w:szCs w:val=\"18\"/></w:rPr></w:style><w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:uiPriority w:val=\"99\"/><w:rPr><w:color w:val=\"{DOCX_ACCENT}\"/><w:u w:val=\"single\"/></w:rPr></w:style><w:style w:type=\"character\" w:customStyle=\"1\" w:styleId=\"InlineCode\"><w:name w:val=\"Inline Code\"/><w:rPr><w:rFonts w:ascii=\"{DOCX_MONO}\" w:hAnsi=\"{DOCX_MONO}\" w:cs=\"{DOCX_MONO}\"/><w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F3F1EC\"/></w:rPr></w:style></w:styles>",
    )
}

pub fn docx_styles_const() -> &'static str {
    // Kept as a lazily built string because the heading helper formats levels.
    use std::sync::OnceLock;
    static STYLES: OnceLock<String> = OnceLock::new();
    STYLES.get_or_init(docx_styles)
}



// MARK: - Image size

/// Pixel size and format of a PNG, JPEG or GIF, read from its header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageSize {
    pub width: u32,
    pub height: u32,
    /// File extension: png, jpeg or gif.
    pub format: String,
}

impl ImageSize {
    pub fn read(data: &[u8]) -> Option<Self> {
        let bytes = &data[..data.len().min(512 * 1024)];
        let u16be = |at: usize| -> Option<u32> {
            Some(((*bytes.get(at)? as u32) << 8) | (*bytes.get(at + 1)? as u32))
        };
        if bytes.len() >= 24 && bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
            let width = (u16be(16)? << 16) | u16be(18)?;
            let height = (u16be(20)? << 16) | u16be(22)?;
            return (width > 0 && height > 0).then(|| ImageSize { width, height, format: "png".into() });
        }
        if bytes.len() >= 10 && bytes.starts_with(b"GIF") {
            let width = bytes[6] as u32 | (bytes[7] as u32) << 8;
            let height = bytes[8] as u32 | (bytes[9] as u32) << 8;
            return (width > 0 && height > 0).then(|| ImageSize { width, height, format: "gif".into() });
        }
        if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
            let mut index = 2usize;
            while index + 9 < bytes.len() {
                if bytes[index] != 0xFF {
                    index += 1;
                    continue;
                }
                let marker = bytes[index + 1];
                if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) || marker == 0xFF {
                    index += if marker == 0xFF { 1 } else { 2 };
                    continue;
                }
                let length = u16be(index + 2)? as usize;
                if (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
                    let height = u16be(index + 5)?;
                    let width = u16be(index + 7)?;
                    return (width > 0 && height > 0).then(|| ImageSize { width, height, format: "jpeg".into() });
                }
                index += 2 + length;
            }
        }
        None
    }
}

// MARK: - PDF writer

/// A minimal, dependency-free PDF 1.4 writer. Text uses the standard Helvetica/Courier
/// fonts with WinAnsi encoding; layout mirrors the Markdown export model.

const PDF_MARGIN: f32 = 72.0;
const PDF_INK: (f32, f32, f32) = (0.239, 0.251, 0.220);
const PDF_MUTED: (f32, f32, f32) = (0.478, 0.478, 0.431);
const PDF_ACCENT: (f32, f32, f32) = (0.478, 0.322, 0.231);
const PDF_CODE_BG: (f32, f32, f32) = (0.953, 0.945, 0.925);

struct PdfWriter {
    page_w: f32,
    page_h: f32,
    pages: Vec<String>,
    current: String,
    y: f32,
}

impl PdfWriter {
    fn new(width_pt: f32, height_pt: f32) -> Self {
        let mut writer = Self { page_w: width_pt, page_h: height_pt, pages: Vec::new(), current: String::new(), y: height_pt - PDF_MARGIN };
        writer.y = writer.page_h - PDF_MARGIN;
        writer
    }

    fn text_width(&self) -> f32 {
        self.page_w - 2.0 * PDF_MARGIN
    }

    fn new_page(&mut self) {
        if !self.current.is_empty() || self.pages.is_empty() {
            self.pages.push(std::mem::take(&mut self.current));
        }
        self.y = self.page_h - PDF_MARGIN;
    }

    fn ensure(&mut self, height: f32) {
        if self.y - height < PDF_MARGIN && !self.current.is_empty() {
            self.pages.push(std::mem::take(&mut self.current));
            self.y = self.page_h - PDF_MARGIN;
        }
    }

    fn raw(&mut self, line: &str) {
        self.current.push_str(line);
        self.current.push('\n');
    }

    fn set_color(&mut self, color: (f32, f32, f32)) {
        self.raw(&format!("{:.3} {:.3} {:.3} rg", color.0, color.1, color.2));
    }

    fn draw_text(&mut self, x: f32, y: f32, size: f32, font: &str, color: (f32, f32, f32), text: &str) {
        if text.is_empty() {
            return;
        }
        self.set_color(color);
        let encoded = pdf_winansi(text);
        let mut line = format!("BT /{font} {size:.2} Tf 1 0 0 1 {x:.2} {y:.2} Tm (");
        for byte in encoded {
            match byte {
                b'(' => line.push_str("\\("),
                b')' => line.push_str("\\)"),
                b'\\' => line.push_str("\\\\"),
                0x20..=0x7E => line.push(byte as char),
                other => line.push_str(&format!("\\{:03o}", other)),
            }
        }
        line.push_str(") Tj ET");
        self.raw(&line);
    }

    fn draw_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: (f32, f32, f32)) {
        self.set_color(color);
        self.raw(&format!("{x:.2} {y:.2} {w:.2} {h:.2} re f"));
    }

    fn draw_line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: (f32, f32, f32)) {
        self.set_color(color);
        self.raw(&format!("{width:.2} w {x0:.2} {y0:.2} m {x1:.2} {y1:.2} l S"));
    }
}

/// Encodes text as WinAnsi (cp1252) bytes for the standard PDF fonts.
fn pdf_winansi(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for character in text.chars() {
        let code = character as u32;
        match character {
            '\u{2018}' => out.push(0x91),
            '\u{2019}' => out.push(0x92),
            '\u{201C}' => out.push(0x93),
            '\u{201D}' => out.push(0x94),
            '\u{2022}' => out.push(0x95),
            '\u{2013}' => out.push(0x96),
            '\u{2014}' => out.push(0x97),
            '\u{2026}' => out.push(0x85),
            '\u{20AC}' => out.push(0x80),
            '\u{2122}' => out.push(0x99),
            '\u{00A0}' => out.push(0x20),
            c if (0x20..=0x7E).contains(&(c as u32)) => out.push(c as u8),
            c if (0xA0..=0xFF).contains(&(c as u32)) => out.push(c as u8),
            _ if code > 0xFFFF => out.push(b'?'),
            _ => out.push(b'?'),
        }
    }
    out
}

fn pdf_glyph_width(c: char) -> f32 {
    match c {
        ' ' => 0.28,
        'i' | 'l' | 'I' | 'j' | 'f' | 't' | 'r' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' => 0.30,
        'm' | 'w' | 'M' | 'W' => 0.82,
        c if c.is_uppercase() => 0.68,
        c if !c.is_ascii() => 0.60,
        _ => 0.52,
    }
}

fn pdf_measure(text: &str, size: f32, run: &ExportRun) -> f32 {
    let base: f32 = text.chars().map(pdf_glyph_width).sum();
    let mut width = base * size;
    if run.code {
        width = text.chars().count() as f32 * 0.6 * size;
    }
    if run.bold {
        width *= 1.04;
    }
    width
}

fn pdf_font(run: &ExportRun) -> &'static str {
    if run.code {
        return "F4";
    }
    match (run.bold, run.italic) {
        (true, true) => "F5",
        (true, false) => "F2",
        (false, true) => "F3",
        (false, false) => "F1",
    }
}

fn pdf_run_color(run: &ExportRun, base: (f32, f32, f32)) -> (f32, f32, f32) {
    if run.link.is_some() {
        PDF_ACCENT
    } else {
        base
    }
}

/// The note as a PDF. `_image` is accepted for parity with the Word writer; local images
/// are laid out as their description (alt text).
pub fn pdf_data(document: &ExportDocument, page: PageSize, _image: &dyn Fn(&str) -> Option<Vec<u8>>) -> Vec<u8> {
    let width_pt = if page.width == PageSize::LETTER.width { 612.0 } else { 595.0 };
    let height_pt = if page.width == PageSize::LETTER.width { 792.0 } else { 842.0 };
    let mut pdf = PdfWriter::new(width_pt, height_pt);

    if let Some(title) = &document.title {
        pdf.ensure(40.0);
        let line = vec![ExportRun { text: title.clone(), bold: true, italic: false, code: false, strikethrough: false, link: None }];
        pdf_layout_runs(&mut pdf, &line, 26.0, 32.0, 0.0, 0.0, PDF_INK, 0.0);
    }
    if let Some(goal) = &document.goal {
        let line = vec![ExportRun { text: goal.clone(), bold: false, italic: true, code: false, strikethrough: false, link: None }];
        pdf_layout_runs(&mut pdf, &line, 12.5, 18.0, 0.0, 0.0, PDF_MUTED, 6.0);
    }

    for block in &document.blocks {
        match block {
            ExportBlock::Heading { level, runs } => {
                let size = match level {
                    1 => 21.0,
                    2 => 17.0,
                    3 => 15.0,
                    4 => 13.5,
                    5 => 12.5,
                    _ => 12.0,
                };
                let bold_runs: Vec<ExportRun> = runs
                    .iter()
                    .map(|run| ExportRun { bold: true, ..run.clone() })
                    .collect();
                let before = if *level <= 1 { 16.0 } else { 12.0 };
                pdf_layout_runs(&mut pdf, &bold_runs, size, size * 1.35, 0.0, 0.0, PDF_INK, before);
            }
            ExportBlock::Paragraph(runs) => {
                pdf_layout_runs(&mut pdf, runs, 11.5, 16.5, 0.0, 0.0, PDF_INK, 0.0);
                pdf.y -= 8.0;
            }
            ExportBlock::Quote(runs) => {
                let top = pdf.y;
                let mut muted: Vec<ExportRun> = runs
                    .iter()
                    .map(|run| ExportRun { italic: true, ..run.clone() })
                    .collect();
                if muted.is_empty() {
                    muted = Vec::new();
                }
                let used = pdf_layout_runs(&mut pdf, &muted, 11.5, 16.5, 24.0, 24.0, PDF_MUTED, 4.0);
                if used > 0.0 {
                    pdf.draw_line(PDF_MARGIN + 8.0, top + 2.0, PDF_MARGIN + 8.0, top - used + 4.0, 2.0, PDF_ACCENT);
                }
                pdf.y -= 6.0;
            }
            ExportBlock::ListItem { kind, level, runs, list: _ } => {
                let indent = 14.0 + *level as f32 * 16.0;
                let (marker, ordered_index) = match kind {
                    ExportListKind::Bullet => ("•".to_string(), None),
                    ExportListKind::Ordered(number) => (format!("{number}."), Some(*number)),
                    ExportListKind::Task { checked } => (if *checked { "[x]".to_string() } else { "[ ]".to_string() }, None),
                };
                let _ = ordered_index;
                let marker_width = pdf_measure(&marker, 11.5, &ExportRun::new(""));
                pdf.ensure(16.5);
                pdf.draw_text(PDF_MARGIN + indent, pdf.y, 11.5, "F1", PDF_MUTED, &marker);
                pdf_layout_runs(&mut pdf, runs, 11.5, 16.5, indent + marker_width + 4.0, indent + marker_width + 4.0, PDF_INK, 2.0);
            }
            ExportBlock::Code { text, .. } => {
                let lines: Vec<&str> = text.split('\n').collect();
                let line_height = 13.0;
                let per_line_width = pdf.text_width() - 24.0;
                let max_chars = ((per_line_width / (9.5 * 0.6)).floor() as usize).max(10);
                let mut wrapped: Vec<String> = Vec::new();
                for line in &lines {
                    for chunk in wrap_code_line(line, max_chars) {
                        wrapped.push(chunk);
                    }
                }
                let height = wrapped.len() as f32 * line_height + 12.0;
                pdf.ensure(height.min(pdf.page_h - 2.0 * PDF_MARGIN));
                let top = pdf.y + 8.0;
                pdf.draw_rect(PDF_MARGIN, top - height + 4.0, pdf.text_width(), height, PDF_CODE_BG);
                let mut y = top - 2.0;
                for line in &wrapped {
                    pdf.draw_text(PDF_MARGIN + 10.0, y, 9.5, "F4", PDF_INK, line);
                    y -= line_height;
                }
                pdf.y = top - height - 2.0;
            }
            ExportBlock::Divider => {
                pdf.ensure(16.0);
                pdf.y -= 6.0;
                pdf.draw_line(PDF_MARGIN + 60.0, pdf.y, width_pt - PDF_MARGIN - 60.0, pdf.y, 0.8, PDF_MUTED);
                pdf.y -= 10.0;
            }
            ExportBlock::Image { alt, .. } => {
                let caption = if alt.is_empty() { "(image)".to_string() } else { format!("({alt})") };
                let run = ExportRun { text: caption, bold: false, italic: true, code: false, strikethrough: false, link: None };
                pdf_layout_runs(&mut pdf, &[run], 10.5, 15.0, 0.0, 0.0, PDF_MUTED, 0.0);
                pdf.y -= 6.0;
            }
        }
    }
    pdf.new_page();
    pdf_serialize(&pdf, page.width == PageSize::LETTER.width)
}

fn wrap_code_line(line: &str, max_chars: usize) -> Vec<String> {
    if line.is_empty() {
        return vec![String::new()];
    }
    let chars: Vec<char> = line.chars().collect();
    chars.chunks(max_chars).map(|chunk| chunk.iter().collect()).collect()
}

/// Lays out runs into wrapped lines starting at the current y. Returns the height used.
#[allow(clippy::too_many_arguments)]
fn pdf_layout_runs(
    pdf: &mut PdfWriter,
    runs: &[ExportRun],
    size: f32,
    line_height: f32,
    first_indent: f32,
    rest_indent: f32,
    color: (f32, f32, f32),
    space_before: f32,
) -> f32 {
    let lines = pdf_wrap_runs(runs, size, pdf.text_width() - first_indent, pdf.text_width() - rest_indent);
    if lines.is_empty() {
        return 0.0;
    }
    if space_before > 0.0 {
        pdf.y -= space_before;
    }
    let mut used = 0.0;
    for (line_index, line) in lines.iter().enumerate() {
        pdf.ensure(line_height);
        let indent = if line_index == 0 { first_indent } else { rest_indent };
        let mut x = PDF_MARGIN + indent;
        for fragment in line {
            let font = pdf_font(&fragment.run);
            pdf.draw_text(x, pdf.y, size, font, pdf_run_color(&fragment.run, color), &fragment.text);
            x += fragment.width;
        }
        pdf.y -= line_height;
        used += line_height;
    }
    used
}

struct PdfFragment {
    text: String,
    width: f32,
    run: ExportRun,
}

/// Word-wraps runs into lines. Spaces between words carry no width at line ends.
fn pdf_wrap_runs(runs: &[ExportRun], size: f32, first_width: f32, rest_width: f32) -> Vec<Vec<PdfFragment>> {
    let mut lines: Vec<Vec<PdfFragment>> = Vec::new();
    let mut line: Vec<PdfFragment> = Vec::new();
    let mut line_width = 0.0f32;
    let mut max_width = first_width.max(20.0);

    let push_word = |word: &str, run: &ExportRun, trailing_space: bool, line: &mut Vec<PdfFragment>, line_width: &mut f32, lines: &mut Vec<Vec<PdfFragment>>, max_width: &mut f32| {
        if word.is_empty() {
            if trailing_space {
                let text = " ".to_string();
                let width = pdf_measure(&text, size, run);
                line.push(PdfFragment { text, width, run: run.clone() });
                *line_width += width;
            }
            return;
        }
        let text = if trailing_space { format!("{word} ") } else { word.to_string() };
        let width = pdf_measure(&text, size, run);
        if *line_width + width > *max_width && !line.is_empty() {
            lines.push(std::mem::take(line));
            *line_width = 0.0;
            *max_width = rest_width.max(20.0);
            // Drop the trailing space width for the new line's start.
            let text = word.to_string();
            let width = pdf_measure(&text, size, run);
            line.push(PdfFragment { text, width, run: run.clone() });
            *line_width += width;
        } else {
            line.push(PdfFragment { text, width, run: run.clone() });
            *line_width += width;
        }
    };

    for run in runs {
        let pieces: Vec<&str> = run.text.split_inclusive(' ').collect();
        if pieces.is_empty() {
            continue;
        }
        for piece in pieces {
            let trailing_space = piece.ends_with(' ');
            let word = piece.trim_end_matches(' ');
            push_word(word, run, trailing_space, &mut line, &mut line_width, &mut lines, &mut max_width);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn pdf_serialize(pdf: &PdfWriter, letter: bool) -> Vec<u8> {
    let width = if letter { 612 } else { 595 };
    let height = if letter { 792 } else { 842 };
    let page_count = pdf.pages.len().max(1);
    let mut objects: Vec<Vec<u8>> = Vec::new();
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let kids: Vec<String> = (0..page_count).map(|index| format!("{} 0 R", 8 + 2 * index)).collect();
    objects.push(format!("<< /Type /Pages /Kids [{}] /Count {page_count} >>", kids.join(" ")).into_bytes());
    let fonts = [
        "/Helvetica",
        "/Helvetica-Bold",
        "/Helvetica-Oblique",
        "/Courier",
        "/Helvetica-BoldOblique",
    ];
    for base in fonts {
        objects.push(format!("<< /Type /Font /Subtype /Type1 /BaseFont {base} /Encoding /WinAnsiEncoding >>").into_bytes());
    }
    let pages: Vec<String> = if pdf.pages.is_empty() { vec![String::new()] } else { pdf.pages.clone() };
    for (index, content) in pages.iter().enumerate() {
        let page_id = 8 + 2 * index;
        let content_id = page_id + 1;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R /F4 6 0 R /F5 7 0 R >> >> /Contents {content_id} 0 R >>"
        ).into_bytes());
        let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        stream.extend_from_slice(content.as_bytes());
        stream.extend_from_slice(b"\nendstream");
        objects.push(stream);
    }

    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        out.extend_from_slice(object);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_offset = out.len();
    let count = objects.len() + 1;
    out.extend_from_slice(format!("xref\n0 {count}\n").as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n").as_bytes());
    out
}

// MARK: - NoteExport

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Pdf,
    Word,
    Markdown,
}

impl ExportFormat {
    pub fn file_extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Word => "docx",
            Self::Markdown => "md",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Word => "Word Document",
            Self::Markdown => "Markdown",
        }
    }
}

pub struct NoteExport;

impl NoteExport {
    /// The bytes of an image reference written in a note in folder of the workspace at root:
    /// inside the workspace and the editor's 32 MB image limit, else None (remote images included).
    pub fn image_data(reference: &str, root: &Path, folder: &str) -> Option<Vec<u8>> {
        if reference.starts_with('/') || reference.contains(':') {
            return None;
        }
        let decoded = percent_decode(reference)?;
        let base = crate::platform::canonicalize(root).ok()?;
        let directory = if folder.is_empty() { base.clone() } else { crate::platform::disk_path(&base, folder) };
        let target = crate::platform::canonicalize(crate::platform::disk_path(&directory, &decoded)).ok()?;
        if !target.starts_with(&base) {
            return None;
        }
        let meta = fs::metadata(&target).ok()?;
        if meta.len() as usize > IMPORT_IMAGE_LIMIT {
            return None;
        }
        fs::read(&target).ok()
    }

    /// A file name for title with the format's extension ("Untitled" when empty).
    pub fn file_name(title: &str, format: ExportFormat) -> String {
        crate::platform::suggested_name(&format!("{}.{}", safe_name(title), format.file_extension()))
    }

    /// The note as plain Markdown. The title is the file name; with include_goal, the goal
    /// goes into front matter (which Matilde reads back on import).
    pub fn markdown(text: &str, goal: &str, options: ExportOptions) -> String {
        let goal = goal.trim();
        if !options.include_goal || goal.is_empty() {
            return text.to_string();
        }
        FrontMatter::block(&[("goal".to_string(), goal.to_string())]) + text
    }

    /// Rewrites Matilde's hidden .assets/ image references to a visible assets/ folder for
    /// exports, returning the referenced asset paths (as written) too.
    pub fn visible_assets(text: &str) -> (String, Vec<String>) {
        let assets = Workspace::asset_references(text);
        if assets.is_empty() {
            return (text.to_string(), Vec::new());
        }
        let mut result = text.to_string();
        for asset in &assets {
            let visible = format!("assets/{}", asset.trim_start_matches(".assets/"));
            result = result.replace(&format!("]({asset})"), &format!("]({visible})"));
            let encoded = percent_encode_path(asset);
            if encoded != *asset {
                result = result.replace(&format!("]({encoded})"), &format!("]({visible})"));
            }
        }
        (result, assets)
    }
}

pub fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let high = (bytes[i + 1] as char).to_digit(16)?;
            let low = (bytes[i + 2] as char).to_digit(16)?;
            out.push((high * 16 + low) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn percent_encode_path(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

// MARK: - Import

pub const IMPORT_NOTE_LIMIT: usize = 10 * 1024 * 1024;
pub const IMPORT_IMAGE_LIMIT: usize = 32 * 1024 * 1024;

const NOTE_EXTENSIONS: [&str; 5] = ["md", "markdown", "mdown", "txt", "text"];
const IMAGE_EXTENSIONS: [&str; 9] = ["png", "jpg", "jpeg", "gif", "webp", "heic", "tif", "tiff", "bmp"];

/// One file read for import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedNote {
    pub title: String,
    pub goal: String,
    pub body: String,
    /// Embedded notes and images that couldn't come along.
    pub left_out: usize,
}

/// A title usable as a file name: no slashes, colons, leading dots or line breaks.
pub fn safe_name(title: &str) -> String {
    let mut name = title.replace('/', "-").replace(':', "-").replace('\\', "-").replace('\0', "");
    name = name.replace(['\r', '\n'], " ");
    let mut name = name.trim().to_string();
    while name.starts_with('.') {
        name.remove(0);
    }
    if name.to_lowercase().ends_with(".md") {
        name.truncate(name.len() - 3);
    }
    let name = name.trim();
    let mut result: String = name.chars().take(120).collect();
    result = result.trim().to_string();
    if result.is_empty() {
        "Untitled".to_string()
    } else {
        result
    }
}

pub struct NoteImportParser;

impl NoteImportParser {
    /// Reads a file's text. resolve_image gets an image reference as written (a path
    /// relative to the file, or an Obsidian file name) and returns the Markdown path of the
    /// copy, or None.
    #[cfg(test)]
    pub fn note(text: &str, file_name: &str, resolve_image: &mut dyn FnMut(&str) -> Option<String>) -> ImportedNote {
        let mut note = Self::linked_note(text, file_name, resolve_image);
        note.body = replace_note_marks(&note.body, |_, _, label| label.to_string());
        note
    }

    /// The same, with links to other notes left as marks: they lead somewhere only once every
    /// file has its place.
    fn linked_note(text: &str, file_name: &str, resolve_image: &mut dyn FnMut(&str) -> Option<String>) -> ImportedNote {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let stem = Path::new(file_name).file_stem().and_then(|stem| stem.to_str()).unwrap_or("Untitled").to_string();
        let extension = Path::new(file_name).extension().and_then(|ext| ext.to_str()).unwrap_or("").to_lowercase();
        let is_markdown = extension.starts_with('m');
        if !is_markdown {
            let mut body = normalized;
            if let Some(stripped) = body.strip_prefix('\u{FEFF}') {
                body = stripped.to_string();
            }
            return ImportedNote { title: safe_name(&stem), goal: String::new(), body: trim_text(&body), left_out: 0 };
        }
        let (fields, rest) = FrontMatter::split(&normalized);
        let mut left_out = 0usize;
        let mut lines = convert_lines(&rest, &mut left_out, resolve_image);
        while lines.first().map(|line| line.trim().is_empty()) == Some(true) {
            lines.remove(0);
        }
        let mut title = fields
            .get("title")
            .map(|value| MarkdownRuns::plain(value).trim().to_string())
            .unwrap_or_default();
        if let Some(first) = lines.first() {
            if let Some(heading) = top_heading(first) {
                if title.is_empty() {
                    title = heading.clone();
                }
                if heading.eq_ignore_ascii_case(&title) {
                    lines.remove(0);
                    while lines.first().map(|line| line.trim().is_empty()) == Some(true) {
                        lines.remove(0);
                    }
                }
            }
        }
        if title.is_empty() {
            title = stem;
        }
        let goal = fields
            .get("goal")
            .or_else(|| fields.get("description"))
            .or_else(|| fields.get("summary"))
            .map(|value| value.trim().to_string())
            .unwrap_or_default();
        let body = trim_text(&lines.join("\n"));
        ImportedNote { title: safe_name(&title), goal, body, left_out }
    }
}

fn trim_text(text: &str) -> String {
    let mut result = text.trim_end().to_string();
    while result.starts_with('\n') {
        result.remove(0);
    }
    result
}

fn top_heading(line: &str) -> Option<String> {
    let rest = line.strip_prefix("# ")?;
    let text = MarkdownRuns::plain(rest).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn has_extension(name: &str, extensions: &[&str]) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| extensions.contains(&ext.to_lowercase().as_str()))
        .unwrap_or(false)
}

/// The body's lines with Obsidian syntax made plain: comments removed, wikilinks as their
/// text, images copied (on their own lines), embedded notes replaced by a short line saying
/// they were left out. Code is left exactly as written.
fn convert_lines(text: &str, left_out: &mut usize, resolve_image: &mut dyn FnMut(&str) -> Option<String>) -> Vec<String> {
    let mut output = Vec::new();
    let mut fence: Option<String> = None;
    let mut in_comment = false;
    for raw in text.split('\n') {
        if let Some(marker) = &fence {
            output.push(raw.to_string());
            let trimmed = raw.trim();
            if trimmed.starts_with(marker.as_str()) && trimmed.chars().all(|c| Some(c) == marker.chars().next()) {
                fence = None;
            }
            continue;
        }
        if !in_comment {
            if let Some(found) = fence_open(raw) {
                fence = Some(found);
                output.push(raw.to_string());
                continue;
            }
        }
        // %% Obsidian comments %%, possibly over several lines.
        let mut line = String::new();
        let mut rest = raw;
        let mut removed_comment = false;
        loop {
            if in_comment {
                match rest.find("%%") {
                    Some(end) => {
                        rest = &rest[end + 2..];
                        in_comment = false;
                        removed_comment = true;
                    }
                    None => {
                        removed_comment = true;
                        break;
                    }
                }
            } else {
                match rest.find("%%") {
                    Some(start) => {
                        line.push_str(&rest[..start]);
                        rest = &rest[start + 2..];
                        in_comment = true;
                    }
                    None => {
                        line.push_str(rest);
                        break;
                    }
                }
            }
        }
        if removed_comment && line.trim().is_empty() {
            continue;
        }
        output.extend(convert_line(&line, left_out, resolve_image));
    }
    output
}

fn fence_open(line: &str) -> Option<String> {
    let (rest, spaces) = strip_leading_spaces(line);
    if spaces > 3 {
        return None;
    }
    let marker_char = rest.chars().next()?;
    if marker_char != '`' && marker_char != '~' {
        return None;
    }
    let count = rest.chars().take_while(|c| *c == marker_char).count();
    if count < 3 {
        return None;
    }
    Some(std::iter::repeat(marker_char).take(count).collect())
}

fn convert_line(line: &str, left_out: &mut usize, resolve_image: &mut dyn FnMut(&str) -> Option<String>) -> Vec<String> {
    // Inline code stays untouched: convert only the parts between code spans.
    let mut pieces: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == '`' {
            if let Some(offset) = chars[index + 1..].iter().position(|c| *c == '`') {
                let close = index + 1 + offset;
                pieces.push((std::mem::take(&mut current), false));
                pieces.push((chars[index..=close].iter().collect(), true));
                index = close + 1;
                continue;
            }
        }
        current.push(chars[index]);
        index += 1;
    }
    pieces.push((current, false));

    let mut result = String::new();
    for (text, code) in pieces {
        if code {
            result.push_str(&text);
        } else {
            result.push_str(&convert_text(&text, left_out, resolve_image));
        }
    }
    result = strip_block_id(&result);
    result = convert_callout(&result);
    separating_images(&result)
}

/// Obsidian's block id at the end of a line (" ^abc") is not writing.
fn strip_block_id(line: &str) -> String {
    let trimmed = line.trim_end();
    if let Some(space) = trimmed.rfind(' ') {
        let tail = &trimmed[space + 1..];
        if let Some(id) = tail.strip_prefix('^') {
            if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return trimmed[..space].trim_end().to_string();
            }
        }
    }
    line.to_string()
}

/// "> [!note] Title" becomes "> **Title**".
fn convert_callout(line: &str) -> String {
    let mut prefix = String::new();
    let mut rest = line;
    while let Some(after) = rest.strip_prefix('>') {
        let trimmed_start = after.trim_start_matches([' ', '\t']);
        prefix.push_str(&rest[..rest.len() - trimmed_start.len()]);
        prefix.push_str(">");
        rest = trimmed_start;
    }
    let Some(after_open) = rest.strip_prefix("[!") else {
        return line.to_string();
    };
    let Some(close) = after_open.find(']') else {
        return line.to_string();
    };
    let kind = &after_open[..close];
    if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return line.to_string();
    }
    let mut remainder = &after_open[close + 1..];
    if remainder.starts_with('+') || remainder.starts_with('-') {
        remainder = &remainder[1..];
    }
    let title = remainder.trim();
    let title = if title.is_empty() {
        let mut chars = kind.chars();
        match chars.next() {
            Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase()),
            None => return line.to_string(),
        }
    } else {
        title.to_string()
    };
    let separator = if prefix.ends_with('>') { " " } else { "" };
    format!("{prefix}{separator}**{title}**")
}

fn convert_text(
    text: &str,
    left_out: &mut usize,
    resolve_image: &mut dyn FnMut(&str) -> Option<String>,
) -> String {
    let mut count = 0usize;
    let mut result = replace_embeds(text, &mut count, resolve_image);
    result = replace_images(&result, &mut count, resolve_image);
    result = replace_note_links(&result);
    result = replace_wikilinks(&result);
    result = replace_highlights(&result);
    *left_out += count;
    result
}

fn image_extension(name: &str) -> Option<String> {
    let extension = Path::new(name).extension()?.to_str()?.to_lowercase();
    IMAGE_EXTENSIONS.contains(&extension.as_str()).then_some(extension)
}

/// Note#Heading reads "Note › Heading"; block references and "#" alone are dropped.
fn display_target(target: &str) -> String {
    let target = target.trim();
    let mut parts = target.split('#');
    let first = parts.next().unwrap_or("");
    let note = first.rsplit('/').next().unwrap_or(first);
    let note_name = note.strip_suffix(".md").or_else(|| note.strip_suffix(".MD")).unwrap_or(note);
    let section: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    let section = section.join(" › ");
    let section = section.trim();
    if section.starts_with('^') || section.is_empty() {
        return note_name.to_string();
    }
    if note_name.is_empty() {
        section.to_string()
    } else {
        format!("{note_name} › {section}")
    }
}

fn escape_alt(text: &str) -> String {
    text.replace('[', "(").replace(']', ")")
}

/// ![[target|alias]] — images are copied, anything else is an embedded note left out.
fn replace_embeds(
    text: &str,
    count: &mut usize,
    resolve_image: &mut dyn FnMut(&str) -> Option<String>,
) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("![[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        let Some(end) = after.find("]]") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let target = inner.split('|').next().unwrap_or(inner).trim();
        let file = target.split('#').next().unwrap_or(target);
        if image_extension(file).is_some() {
            match resolve_image(file) {
                Some(copy) => {
                    let alt_source = file.rsplit('/').next().unwrap_or(file);
                    let alt = Path::new(alt_source)
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or(alt_source);
                    out.push_str(&format!("![{}]({copy})", escape_alt(alt)));
                }
                None => {
                    *count += 1;
                    out.push_str(&format!("(Image not found: {file})"));
                }
            }
        } else {
            *count += 1;
            out.push_str(&format!("_Embedded note “{}” was left out._", display_target(target)));
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// ![alt](<dest>) / ![alt](dest "title"): copies local images, leaves .assets and URLs.
fn replace_images(
    text: &str,
    count: &mut usize,
    resolve_image: &mut dyn FnMut(&str) -> Option<String>,
) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '!' && chars.get(i + 1) == Some(&'[') {
            if let Some(syntax) = link_syntax(&chars, i + 1) {
                let alt: String = chars[i + 2..syntax.label_end].iter().collect();
                let destination = syntax.destination.clone();
                if destination.contains(':') || destination.starts_with(".assets/") {
                    out.extend(&chars[i..syntax.end]);
                    i = syntax.end;
                    continue;
                }
                let decoded = percent_decode(&destination).unwrap_or_else(|| destination.clone());
                match resolve_image(&decoded) {
                    Some(copy) => out.push_str(&format!("![{alt}]({copy})")),
                    None => {
                        *count += 1;
                        if alt.is_empty() {
                            out.push_str(&format!("(Image not found: {decoded})"));
                        } else {
                            out.push_str(&format!("(Image not found: {alt})"));
                        }
                    }
                }
                i = syntax.end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

const NOTE_MARK: &str = "](matilde-note:";

/// A link to another note, until its place is known. Wiki links go by name, the others by path.
fn note_mark(label: &str, wiki: bool, target: &str) -> String {
    let target = target.split('#').next().unwrap_or("").trim();
    if label.trim().is_empty() || label.contains(['[', ']', '\\']) || target.is_empty() {
        return label.to_string();
    }
    format!("[{label}{NOTE_MARK}{}/{})", if wiki { "w" } else { "m" }, percent_encode_path(target))
}

/// Replace every mark with what its (wiki, target, label) becomes.
fn replace_note_marks(text: &str, mut link: impl FnMut(bool, &str, &str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(NOTE_MARK) {
        let after = &rest[at + NOTE_MARK.len()..];
        let (Some(open), Some(end)) = (rest[..at].rfind('['), after.find(')')) else { break };
        let (kind, target) = after[..end].split_once('/').unwrap_or(("m", ""));
        out.push_str(&rest[..open]);
        out.push_str(&link(kind == "w", &percent_decode(target).unwrap_or_default(), &rest[open + 1..at]));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// A note that came in, for the links between it and the others.
struct Arrived {
    source: PathBuf,
    draft: crate::workspace::Draft,
    marked: String,
}

/// Where a link written in one imported file leads among the others.
fn arrived_target<'a>(arrived: &'a [Arrived], from: &Arrived, wiki: bool, target: &str) -> Option<&'a Arrived> {
    let here = from.source.parent()?;
    if !wiki {
        let wanted = crate::platform::canonicalize(here.join(target)).ok()?;
        return arrived.iter().find(|note| note.source == wanted);
    }
    // By name, or by the end of a path; the nearest one when several share it.
    let plain = |path: &str| {
        let path = path.trim_start_matches('/').to_lowercase();
        path.strip_suffix(".md").map(str::to_string).unwrap_or(path)
    };
    let wanted = plain(target);
    arrived
        .iter()
        .filter(|note| {
            let path = plain(&note.source.with_extension("").to_string_lossy().replace('\\', "/"));
            path == wanted || path.ends_with(&format!("/{wanted}"))
        })
        .min_by_key(|note| (note.source.parent() != Some(here), note.source.as_os_str().len()))
}

/// Links between imported notes lead to their new places; the others stay plain words.
fn link_arrived(workspace: &Workspace, arrived: &[Arrived]) {
    for note in arrived.iter().filter(|note| note.marked.contains(NOTE_MARK)) {
        let mut linked = false;
        let folder = note.draft.folder();
        let text = replace_note_marks(&note.marked, |wiki, target, label| {
            match arrived_target(arrived, note, wiki, target) {
                Some(to) => {
                    linked = true;
                    crate::links::markdown(label, &crate::note_links::address(&folder, &to.draft.path))
                }
                None => label.to_string(),
            }
        });
        if linked && workspace.save(&note.draft, &text).is_ok() {
            preserve_dates(workspace, &note.source, &note.draft);
        }
    }
}

/// [label](target.md#anchor) becomes a mark; external links are left alone.
fn replace_note_links(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '[' && (i == 0 || chars[i - 1] != '!') {
            if let Some(syntax) = link_syntax(&chars, i) {
                let lower = syntax.destination.to_lowercase();
                if !syntax.destination.contains("://") && (lower.contains(".md") || lower.contains(".markdown")) {
                    let label: String = chars[i + 1..syntax.label_end].iter().collect();
                    let target = percent_decode(&syntax.destination).unwrap_or_else(|| syntax.destination.clone());
                    out.push_str(&note_mark(&label, false, &target));
                    i = syntax.end;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// [[target|alias]] becomes a mark reading its alias or its display text.
fn replace_wikilinks(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let mut parts = inner.splitn(2, '|');
        let target = parts.next().unwrap_or("");
        match parts.next() {
            Some(alias) => out.push_str(&note_mark(alias.trim(), true, target)),
            None => out.push_str(&note_mark(&display_target(target), true, target)),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// ==highlight== becomes plain text.
fn replace_highlights(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let Some(start) = rest.find("==") else {
            out.push_str(rest);
            return out;
        };
        let after = &rest[start + 2..];
        let Some(end) = after.find("==") else {
            out.push_str(rest);
            return out;
        };
        let inner = &after[..end];
        if inner.contains('\n') || inner.contains('=') {
            out.push_str(&rest[..start + 2]);
            rest = after;
            continue;
        }
        out.push_str(&rest[..start]);
        out.push_str(inner);
        rest = &after[end + 2..];
    }
}

/// The editor shows images that stand on a line of their own; split mixed lines.
fn separating_images(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut images: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '!' && chars.get(i + 1) == Some(&'[') {
            if let Some(syntax) = link_syntax(&chars, i + 1) {
                let destination = &syntax.destination;
                if destination.starts_with(".assets/") {
                    images.push((i, syntax.end));
                    i = syntax.end;
                    continue;
                }
            }
        }
        i += 1;
    }
    if images.is_empty() {
        return vec![line.to_string()];
    }
    let span: String = chars[images[0].0..images[0].1].iter().collect();
    if images.len() == 1 && line.trim() == span {
        return vec![line.to_string()];
    }
    let mut lines = Vec::new();
    let mut location = 0usize;
    for (start, end) in images {
        let before: String = chars[location..start].iter().collect();
        if !before.trim().is_empty() {
            lines.push(before.trim().to_string());
        }
        lines.push(chars[start..end].iter().collect());
        location = end;
    }
    let after: String = chars[location..].iter().collect();
    if !after.trim().is_empty() {
        lines.push(after.trim().to_string());
    }
    lines
}

/// What an import did, for the short message shown afterwards.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub notes: usize,
    pub folders: usize,
    pub skipped: usize,
    pub left_out: usize,
    pub images: usize,
    /// The first imported note, to open afterwards.
    pub first_draft_id: Option<String>,
}

impl ImportSummary {
    /// "Imported 42 notes into 5 folders, 2 skipped"
    pub fn message(&self) -> String {
        if self.notes == 0 {
            return if self.skipped > 0 {
                format!("Nothing imported, {} skipped", self.skipped)
            } else {
                "No notes found to import".to_string()
            };
        }
        let mut text = format!("Imported {}", count_noun(self.notes, "note"));
        if self.folders > 0 {
            text += &format!(" into {}", count_noun(self.folders, "folder"));
        }
        if self.skipped > 0 {
            text += &format!(", {} skipped", self.skipped);
        }
        text
    }

    /// A second line for embeds and images that stayed behind, or None.
    pub fn detail(&self) -> Option<String> {
        if self.left_out == 0 {
            return None;
        }
        if self.left_out == 1 {
            Some("One embedded note or image was left out; its place is marked in the note.".to_string())
        } else {
            Some(format!(
                "{} embedded notes or images were left out; their places are marked in the notes.",
                self.left_out
            ))
        }
    }
}

fn count_noun(value: usize, noun: &str) -> String {
    format!("{value} {noun}{}", if value == 1 { "" } else { "s" })
}

struct ImageCopier<'a> {
    workspace: &'a Workspace,
    source_root: PathBuf,
    /// Image files of the imported folder by lowercased file name (for Obsidian ![[name.png]]).
    index: HashMap<String, Vec<PathBuf>>,
    copies: HashMap<String, String>,
    copied: usize,
}

impl ImageCopier<'_> {
    fn copy(&mut self, reference: &str, relative_to: &Path, into: &str) -> Option<String> {
        let source = self.locate(reference, relative_to)?;
        let key = format!("{into}\n{}", source.display());
        if let Some(existing) = self.copies.get(&key) {
            return Some(existing.clone());
        }
        let size = fs::metadata(&source).ok()?.len() as usize;
        if size > IMPORT_IMAGE_LIMIT {
            return None;
        }
        let extension = source.extension().and_then(|ext| ext.to_str()).unwrap_or("png").to_lowercase();
        let relative = format!(".assets/{}.{extension}", uuid::Uuid::new_v4().hyphenated());
        let target_path = if into.is_empty() { relative.clone() } else { format!("{into}/{relative}") };
        let target = self.workspace.url(&target_path).ok()?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).ok()?;
        }
        fs::copy(&source, &target).ok()?;
        self.copies.insert(key, relative.clone());
        self.copied += 1;
        Some(relative)
    }

    fn locate(&self, reference: &str, relative_to: &Path) -> Option<PathBuf> {
        let mut reference = reference.trim();
        if reference.is_empty() || reference.contains(':') {
            return None;
        }
        image_extension(reference)?;
        while let Some(stripped) = reference.strip_prefix("./") {
            reference = stripped;
        }
        let root = crate::platform::canonicalize(&self.source_root).ok()?;
        let inside = |candidate: &Path| -> Option<PathBuf> {
            let resolved = crate::platform::canonicalize(candidate).ok()?;
            if resolved.starts_with(&root) && resolved.is_file() {
                Some(resolved)
            } else {
                None
            }
        };
        if !reference.starts_with('/') {
            if let Some(found) = inside(&relative_to.join(reference)) {
                return Some(found);
            }
            if let Some(found) = inside(&self.source_root.join(reference)) {
                return Some(found);
            }
        }
        let name = Path::new(reference).file_name().and_then(|n| n.to_str())?.to_lowercase();
        self.index.get(&name).and_then(|paths| paths.first().cloned())
    }
}

/// Imports files and folders into folder ("" is the top level). Markdown and text files
/// become notes there; each folder becomes a new folder with its subfolders. Other files are
/// skipped. Hidden files and folders (.obsidian, .git) are ignored.
pub fn import_items(workspace: &Workspace, items: &[PathBuf], folder: &str) -> Result<ImportSummary> {
    workspace.valid_folder(folder)?;
    let root = crate::platform::canonicalize(workspace.root())?;
    let mut summary = ImportSummary::default();
    let mut arrived = Vec::new();
    for source in items {
        let resolved = crate::platform::canonicalize(source).unwrap_or_else(|_| source.clone());
        if resolved == root || resolved.starts_with(&root) {
            return Err(message("Choose files from outside your Matilde folder."));
        }
        let Ok(meta) = fs::metadata(&resolved) else {
            summary.skipped += 1;
            continue;
        };
        if meta.is_dir() {
            import_folder(workspace, &resolved, folder, &mut arrived, &mut summary)?;
        } else if has_extension(&resolved.to_string_lossy(), &NOTE_EXTENSIONS) {
            let parent = resolved.parent().unwrap_or(Path::new("")).to_path_buf();
            let mut images = ImageCopier { workspace, source_root: parent.clone(), index: HashMap::new(), copies: HashMap::new(), copied: 0 };
            import_file(workspace, &resolved, folder, &mut images, &mut arrived, &mut summary);
            summary.images += images.copied;
        } else {
            summary.skipped += 1;
        }
    }
    link_arrived(workspace, &arrived);
    Ok(summary)
}

fn collect_folder(
    directory: &Path,
    root: &Path,
    notes: &mut Vec<PathBuf>,
    images: &mut HashMap<String, Vec<PathBuf>>,
) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_folder(&path, root, notes, images);
            continue;
        }
        let Ok(resolved) = crate::platform::canonicalize(&path) else { continue };
        if resolved == root || resolved.starts_with(root) {
            continue;
        }
        if has_extension(&name, &NOTE_EXTENSIONS) {
            notes.push(resolved);
        } else if has_extension(&name, &IMAGE_EXTENSIONS) {
            images.entry(name.to_lowercase()).or_default().push(resolved);
        }
    }
}

fn import_folder(
    workspace: &Workspace,
    source: &Path,
    parent: &str,
    arrived: &mut Vec<Arrived>,
    summary: &mut ImportSummary,
) -> Result<()> {
    let root = crate::platform::canonicalize(workspace.root())?;
    let mut notes = Vec::new();
    let mut index: HashMap<String, Vec<PathBuf>> = HashMap::new();
    collect_folder(source, &root, &mut notes, &mut index);
    if notes.is_empty() {
        // A folder of images only adds nothing; count nothing, like the Mac app.
    }
    notes.sort();
    if notes.is_empty() && index.is_empty() {
        return Ok(());
    }
    let base = safe_name(source.file_name().and_then(|n| n.to_str()).unwrap_or("Imported"));
    let top = available_folder(workspace, &base, parent)?;
    let top_name = top.rsplit('/').next().unwrap_or(&top).to_string();
    workspace.create_folder(&top_name, parent)?;
    summary.folders += 1;
    let mut created: HashSet<String> = HashSet::new();
    created.insert(top.clone());
    let mut images = ImageCopier { workspace, source_root: source.to_path_buf(), index, copies: HashMap::new(), copied: 0 };
    for note in &notes {
        let note_dir = note.parent().unwrap_or(source);
        let relative = note_dir.strip_prefix(source).unwrap_or(Path::new(""));
        let mut destination = top.clone();
        for component in relative.components() {
            let name = safe_name(&component.as_os_str().to_string_lossy());
            if name.is_empty() {
                continue;
            }
            let next = format!("{destination}/{name}");
            if !created.contains(&next) {
                workspace.create_folder(&name, &destination)?;
                created.insert(next.clone());
                summary.folders += 1;
            }
            destination = next;
        }
        import_file(workspace, note, &destination, &mut images, arrived, summary);
    }
    summary.images += images.copied;
    Ok(())
}

fn available_folder(workspace: &Workspace, name: &str, parent: &str) -> Result<String> {
    let mut candidate = name.to_string();
    let mut number = 2;
    loop {
        let path = if parent.is_empty() { candidate.clone() } else { format!("{parent}/{candidate}") };
        let exists = workspace.url(&path).map(|url| fs::symlink_metadata(url).is_ok()).unwrap_or(false);
        if !exists {
            return Ok(path);
        }
        candidate = format!("{name} {number}");
        number += 1;
    }
}

fn read_note_text(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() as usize > IMPORT_NOTE_LIMIT {
        return None;
    }
    let data = fs::read(path).ok()?;
    if let Ok(text) = String::from_utf8(data.clone()) {
        return Some(text);
    }
    // UTF-16 with a BOM (Windows note files).
    if data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]) {
        let big_endian = data.starts_with(&[0xFE, 0xFF]);
        let mut units = Vec::new();
        for pair in data[2..].chunks_exact(2) {
            let unit = if big_endian { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) };
            units.push(unit);
        }
        return String::from_utf16(&units).ok();
    }
    None
}

fn import_file(
    workspace: &Workspace,
    file: &Path,
    folder: &str,
    images: &mut ImageCopier,
    arrived: &mut Vec<Arrived>,
    summary: &mut ImportSummary,
) {
    let Some(text) = read_note_text(file) else {
        summary.skipped += 1;
        return;
    };
    let file_name = file.file_name().and_then(|n| n.to_str()).unwrap_or("Untitled.md").to_string();
    let note_dir = file.parent().unwrap_or(Path::new("")).to_path_buf();
    let mut resolve = |reference: &str| images.copy(reference, &note_dir, folder);
    let note = NoteImportParser::linked_note(&text, &file_name, &mut resolve);
    let words = replace_note_marks(&note.body, |_, _, label| label.to_string());
    let path = match workspace.available_path(&note.title, folder, &HashSet::new()) {
        Ok(path) => path,
        Err(_) => {
            summary.skipped += 1;
            return;
        }
    };
    let name = Path::new(&path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(&note.title)
        .to_string();
    let draft = match workspace.create(&name, folder, &note.goal, &words) {
        Ok(draft) => draft,
        Err(_) => {
            summary.skipped += 1;
            return;
        }
    };
    preserve_dates(workspace, file, &draft);
    summary.notes += 1;
    summary.left_out += note.left_out;
    if summary.first_draft_id.is_none() {
        summary.first_draft_id = Some(draft.id.clone());
    }
    arrived.push(Arrived { source: file.to_path_buf(), draft, marked: note.body });
}

/// The imported file keeps its creation and edit dates, so the sidebar order stays meaningful.
fn preserve_dates(workspace: &Workspace, source: &Path, draft: &crate::workspace::Draft) {
    let Ok(meta) = fs::metadata(source) else { return };
    let Ok(modified) = meta.modified() else { return };
    let created = meta.created().unwrap_or(modified);
    if let Ok(target) = workspace.url(&draft.path) {
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&target) {
            let _ = file.set_modified(modified);
        }
    }
    let created_secs = crate::workspace::unix_seconds(created.min(modified));
    let edited_secs = crate::workspace::unix_seconds(modified);
    let _ = workspace.db.execute(
        "INSERT INTO draft_dates (id, created, edited) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET created = excluded.created, edited = excluded.edited",
        rusqlite::params![draft.id, created_secs, edited_secs],
    );
}

// MARK: - Tests

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn front_matter_splits_and_blocks_round_trip() {
        let (fields, body) = FrontMatter::split("---\ntitle: \"My \\\"Note\\\"\"\ngoal: Say thanks\nunknown: 1\n---\n\n# Body\ntext");
        assert_eq!(fields.get("title").unwrap(), "My \"Note\"");
        assert_eq!(fields.get("goal").unwrap(), "Say thanks");
        assert_eq!(body, "\n# Body\ntext");
        let (fields, body) = FrontMatter::split("---\nsummary: 'It''s here'\n...\nBody");
        assert_eq!(fields.get("summary").unwrap(), "It's here");
        assert_eq!(body, "Body");
        // No front matter: the text is unchanged.
        let (fields, body) = FrontMatter::split("# Just a note");
        assert!(fields.is_empty());
        assert_eq!(body, "# Just a note");
        // An unclosed block is not front matter.
        let (fields, body) = FrontMatter::split("---\ntitle: x\n");
        assert!(fields.is_empty());
        assert_eq!(body, "---\ntitle: x\n");
        let block = FrontMatter::block(&[("goal".into(), "Write \"better\"".into())]);
        assert_eq!(block, "---\ngoal: \"Write \\\"better\\\"\"\n---\n\n");
        let (parsed, body) = FrontMatter::split(&(block.clone() + "Body"));
        assert_eq!(parsed.get("goal").unwrap(), "Write \"better\"");
        assert_eq!(body, "\nBody");
    }

    #[test]
    fn import_parser_reads_title_goal_and_obsidian_syntax() {
        let mut resolve = |reference: &str| -> Option<String> {
            if reference == "photo.png" {
                Some(".assets/copied.png".to_string())
            } else {
                None
            }
        };
        let text = r#"---
title: Kept Title
goal: A quiet essay
---

# Kept Title

A ==highlighted== line with a [[Wiki Link|alias]] and [[Plain Note#Section]].

- [ ] open task ^abc123
%% an inline comment %%
%% a block comment %%

> [!note] Remember
> quoted body

![[photo.png]]
![[missing.png]]
![[Other Note]]

Inline ![alt](photo.png) and ![gone](missing.png).

```rust
let x = [[not a link]]; // %% not a comment %%
```
"#;
        let note = NoteImportParser::note(text, "kept-title.md", &mut resolve);
        assert_eq!(note.title, "Kept Title");
        assert_eq!(note.goal, "A quiet essay");
        // The H1 repeats the title and is removed; the wiki syntax is normalized.
        assert!(!note.body.contains("# Kept Title"));
        assert!(note.body.contains("A highlighted line with a alias and Plain Note › Section."));
        assert!(note.body.contains("- [ ] open task"));
        assert!(!note.body.contains("an inline comment"));
        assert!(!note.body.contains("a block comment"));
        assert!(note.body.contains("> **Remember**\n> quoted body"));
        assert!(note.body.contains("![photo](.assets/copied.png)"));
        assert!(note.body.contains("(Image not found: missing.png)"));
        assert!(note.body.contains("_Embedded note “Other Note” was left out._"));
        assert!(note.body.contains("![alt](.assets/copied.png)"));
        assert!(note.body.contains("and (Image not found: gone)."));
        // Code fences are untouched.
        assert!(note.body.contains("let x = [[not a link]]; // %% not a comment %%"));
        assert_eq!(note.left_out, 3);

        // Without front matter the first heading becomes the title and is dropped.
        let mut no_images = |_: &str| None;
        let plain = NoteImportParser::note("# My Heading\n\nParagraph", "ignored.md", &mut no_images);
        assert_eq!(plain.title, "My Heading");
        assert_eq!(plain.body, "Paragraph");
        let fallback = NoteImportParser::note("Text only", "File Name.md", &mut no_images);
        assert_eq!(fallback.title, "File Name");
        assert_eq!(fallback.body, "Text only");
        assert_eq!(safe_name("  ../A: B/C?.md  "), "-A- B-C?");
        assert_eq!(safe_name("..."), "Untitled");
    }

    #[test]
    fn export_document_parses_blocks_and_inline_runs() {
        let document = ExportDocument::from_note(
            "Letter",
            "Say thanks",
            "---\nlegacy: 1\n---\n# Heading **bold**\n\nA paragraph with *italic*, \u{60}code\u{60}, ~~old~~ and [link](https://matilde.page).\n\n- one\n  - nested [sic](http://x.test)\n1. first\n2. second\n- [x] done\n\n> quoted **words**\n\n```rust\nfn main() {}\n```\n\n---\n\n![alt](pic.png)\n",
            ExportOptions { include_title: true, include_goal: true },
        );
        assert_eq!(document.title.as_deref(), Some("Letter"));
        assert_eq!(document.goal.as_deref(), Some("Say thanks"));
        assert_eq!(document.blocks.len(), 11);
        assert!(matches!(&document.blocks[0], ExportBlock::Heading { level: 1, .. }));
        assert_eq!(document.blocks[0].plain_text(), "Heading bold");
        match &document.blocks[0] {
            ExportBlock::Heading { runs, .. } => {
                assert_eq!(runs[0].text, "Heading ");
                assert!(runs[1].bold);
                assert_eq!(runs[1].text, "bold");
            }
            _ => panic!("expected heading"),
        }
        match &document.blocks[1] {
            ExportBlock::Paragraph(runs) => {
                let italic = runs.iter().find(|run| run.italic).unwrap();
                assert_eq!(italic.text, "italic");
                assert!(runs.iter().any(|run| run.code && run.text == "code"));
                assert!(runs.iter().any(|run| run.strikethrough && run.text == "old"));
                let link = runs.iter().find(|run| run.link.is_some()).unwrap();
                assert_eq!(link.link.as_deref(), Some("https://matilde.page"));
            }
            _ => panic!("expected paragraph"),
        }
        match &document.blocks[2] {
            ExportBlock::ListItem { kind, level, list, runs } => {
                assert_eq!(*kind, ExportListKind::Bullet);
                assert_eq!(*level, 0);
                assert_eq!(*list, 1);
                assert_eq!(runs[0].text, "one");
            }
            _ => panic!("expected list item"),
        }
        match &document.blocks[3] {
            ExportBlock::ListItem { level, list, .. } => {
                assert_eq!(*level, 1);
                assert_eq!(*list, 1);
            }
            _ => panic!("expected nested list item"),
        }
        match &document.blocks[4] {
            ExportBlock::ListItem { kind, level, list, .. } => {
                assert_eq!(*kind, ExportListKind::Ordered(1));
                assert_eq!(*level, 0);
                assert_eq!(*list, 2);
            }
            _ => panic!("expected ordered item"),
        }
        assert!(matches!(&document.blocks[6], ExportBlock::ListItem { kind: ExportListKind::Task { checked: true }, .. }));
        assert!(matches!(&document.blocks[7], ExportBlock::Quote(_)));
        assert!(matches!(&document.blocks[8], ExportBlock::Code { language, .. } if language == "rust"));
        assert_eq!(document.blocks[9], ExportBlock::Divider);
        assert_eq!(document.blocks[10], ExportBlock::Image { alt: "alt".into(), source: "pic.png".into() });
        assert_eq!(MarkdownRuns::plain("**bold** and snake_case_name ok"), "bold and snake_case_name ok");
        assert_eq!(MarkdownRuns::plain("a <https://x.test> b"), "a https://x.test b");
    }

    #[test]
    fn markdown_export_and_visible_assets() {
        let options = ExportOptions { include_title: true, include_goal: true };
        assert_eq!(NoteExport::markdown("Body", "Goal", options), "---\ngoal: \"Goal\"\n---\n\nBody");
        assert_eq!(NoteExport::markdown("Body", "", options), "Body");
        assert_eq!(
            NoteExport::markdown("Body", "Goal", ExportOptions { include_title: true, include_goal: false }),
            "Body"
        );
        assert_eq!(NoteExport::file_name("Letter: One", ExportFormat::Pdf), "Letter- One.pdf");
        assert_eq!(NoteExport::file_name("", ExportFormat::Word), "Untitled.docx");
        let (visible, assets) = NoteExport::visible_assets("![x](.assets/abc.png) and ![y](.assets/def.png)");
        assert_eq!(visible, "![x](assets/abc.png) and ![y](assets/def.png)");
        assert_eq!(assets, vec![".assets/abc.png".to_string(), ".assets/def.png".to_string()]);
    }

    #[test]
    fn docx_archive_contains_the_document_and_styles() {
        let document = ExportDocument::from_note(
            "Letter",
            "Goal",
            "Hello **world**\n\n- item one\n1. first\n\n[site](https://matilde.page)\n",
            ExportOptions { include_title: true, include_goal: true },
        );
        let bytes = docx_data(&document, PageSize::A4, &|_| None, 1_763_500_000);
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let entries = ZipArchive::stored_entries(&bytes).unwrap();
        let names: Vec<&str> = entries.iter().map(|entry| entry.path.as_str()).collect();
        for expected in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/document.xml",
            "word/styles.xml",
            "word/numbering.xml",
            "word/_rels/document.xml.rels",
            "docProps/core.xml",
        ] {
            assert!(names.contains(&expected), "missing {expected}");
        }
        let document_xml = entries.iter().find(|entry| entry.path == "word/document.xml").unwrap();
        let xml = String::from_utf8(document_xml.data.clone()).unwrap();
        assert!(xml.contains("Letter"));
        assert!(xml.contains("Goal"));
        assert!(xml.contains("<w:b/>"));
        assert!(xml.contains("world"));
        assert!(xml.contains("Heading0") == false);
        assert!(xml.contains("rIdLink1"));
        assert!(xml.contains("<w:numPr>"));
        let rels = entries.iter().find(|entry| entry.path == "word/_rels/document.xml.rels").unwrap();
        let rels = String::from_utf8(rels.data.clone()).unwrap();
        assert!(rels.contains("Target=\"https://matilde.page\""));
        // The zip reader validates every CRC; a flipped byte is rejected.
        let mut broken = bytes.clone();
        let last = broken.len() / 2;
        broken[last] ^= 0xFF;
        assert!(ZipArchive::stored_entries(&broken).is_none());
    }

    #[test]
    fn pdf_export_has_valid_structure_and_text() {
        let document = ExportDocument::from_note(
            "Letter",
            "Goal",
            "# Heading\n\nHello (world) \u{2014} **bold** text\n\n- one\n\n```\ncode line\n```\n",
            ExportOptions { include_title: true, include_goal: true },
        );
        let bytes = pdf_data(&document, PageSize::A4, &|_| None);
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Type /Catalog"));
        assert!(text.contains("/Type /Pages"));
        assert!(text.contains("/BaseFont /Helvetica"));
        assert!(text.contains("(Hello ) Tj ET"));
        assert!(text.contains("(\\(world\\) ) Tj ET"));
        assert!(text.contains("(\\227 ) Tj ET"));
        assert!(text.contains("bold"));
        assert!(text.contains("text"));
        assert!(text.contains("code line"));
        assert!(text.contains("startxref"));
        // xref offset points at the "xref" keyword.
        let startxref = text.rfind("startxref").unwrap();
        let offset: usize = text[startxref + 9..].split_whitespace().next().unwrap().parse().unwrap();
        assert_eq!(&bytes[offset..offset + 4], b"xref");
        // The trailer's /Size counts one more than the objects.
        assert!(text.contains("/Size 10"));
        // A long document paginates.
        let long = "word ".repeat(5000);
        let pages = pdf_data(
            &ExportDocument::from_note("Long", "", &long, ExportOptions::default()),
            PageSize::LETTER,
            &|_| None,
        );
        let pages_text = String::from_utf8_lossy(&pages);
        assert!(pages_text.matches("/Type /Page ").count() > 1);
    }

    #[test]
    fn import_into_workspace_creates_notes_and_never_overwrites() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        workspace.create("Existing", "", "", "keep me").unwrap();

        let inbox = tempdir().unwrap();
        let vault = inbox.path().join("Vault");
        fs::create_dir_all(vault.join("Sub")).unwrap();
        fs::write(
            vault.join("First.md"),
            "---\ntitle: Existing\ngoal: Imported goal\n---\n\n# Existing\n\nHello from the import.",
        )
        .unwrap();
        fs::write(vault.join("Sub/Second.md"), "# Second\n\nWith an image ![pic](pic.png) and [[Wiki]].\n").unwrap();
        fs::write(vault.join("Sub/pic.png"), [0x89, b'P', b'N', b'G', 1, 2, 3]).unwrap();
        fs::write(vault.join(".hidden.md"), "ignored").unwrap();
        fs::write(vault.join("notes.txt"), "Plain text note").unwrap();

        let summary = import_items(&workspace, &[vault.clone()], "").unwrap();
        assert_eq!(summary.notes, 3);
        assert!(summary.folders >= 2);
        assert_eq!(summary.images, 1);
        assert_eq!(summary.message(), format!("Imported 3 notes into {} folders", summary.folders));
        assert_eq!(summary.detail(), None);
        assert!(summary.first_draft_id.is_some());

        // The existing note is untouched; the imported one got a free name.
        assert_eq!(fs::read_to_string(root.path().join("Existing.md")).unwrap(), "keep me");
        let top = root.path().join("Vault");
        assert!(top.join("Existing.md").exists());
        let imported = fs::read_to_string(top.join("Existing.md")).unwrap();
        assert!(imported.contains("Hello from the import."));
        assert!(!imported.contains("title:"));
        let second = fs::read_to_string(top.join("Sub/Second.md")).unwrap();
        assert!(second.contains("With an image"), "second was: {second:?}");
        assert!(second.contains("![pic](.assets/"), "second was: {second:?}");
        assert!(second.contains("and Wiki."), "second was: {second:?}");
        assert!(second.contains("Wiki"));
        // The copied image lives in a .assets folder beside the note.
        let assets: Vec<_> = fs::read_dir(top.join("Sub/.assets")).unwrap().collect();
        assert_eq!(assets.len(), 1);
        // Notes got metadata rows; the goal came from front matter.
        let scan = workspace.scan().unwrap();
        let draft = scan
            .drafts
            .iter()
            .find(|draft| draft.path == "Vault/Existing.md")
            .expect("imported draft row");
        assert_eq!(draft.goal, "Imported goal");
        // Re-importing the same folder never overwrites: another "Vault 2".
        let again = import_items(&workspace, &[vault.clone()], "").unwrap();
        assert_eq!(again.notes, 3);
        assert!(root.path().join("Vault 2").is_dir());
        assert_eq!(fs::read_to_string(root.path().join("Existing.md")).unwrap(), "keep me");

        // Importing from inside the workspace is refused.
        let inside = root.path().join("Existing.md");
        assert!(import_items(&workspace, &[inside], "").is_err());

        // A single file into a folder.
        let single = inbox.path().join("Standalone.md");
        fs::write(&single, "# Standalone\n\nBody").unwrap();
        workspace.create_folder("Essays", "").unwrap();
        let one = import_items(&workspace, &[single], "Essays").unwrap();
        assert_eq!(one.notes, 1);
        assert_eq!(one.folders, 0);
        assert!(root.path().join("Essays/Standalone.md").exists());
        // Non-note files are skipped.
        let other = inbox.path().join("data.bin");
        fs::write(&other, [0u8, 1, 2]).unwrap();
        let skipped = import_items(&workspace, &[other], "").unwrap();
        assert_eq!(skipped.skipped, 1);
        assert_eq!(skipped.message(), "Nothing imported, 1 skipped");
    }

    #[test]
    fn links_between_imported_notes_lead_to_their_new_places() {
        let (root, store, inbox) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let vault = inbox.path().join("Vault");
        fs::create_dir_all(vault.join("Sub")).unwrap();
        fs::write(
            vault.join("Home.md"),
            "## On [[Mira]]\n\nSee [[sub/mira|her letter]], [[Nobody]], [[Mira#Summer]], [all](Sub/Mira.md#x) and ==[[Mira]]==.",
        )
        .unwrap();
        fs::write(vault.join("Sub/Mira.md"), "# To Mira\n\nBack [home](../Home.md) or [away](Away.md).").unwrap();
        let source_date = fs::metadata(vault.join("Home.md")).unwrap().modified().unwrap();
        import_items(&workspace, &[vault], "").unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("Vault/Home.md")).unwrap(),
            "## On [Mira](Sub/To%20Mira.md)\n\nSee [her letter](Sub/To%20Mira.md), Nobody, [Mira › Summer](Sub/To%20Mira.md), [all](Sub/To%20Mira.md) and [Mira](Sub/To%20Mira.md)."
        );
        assert_eq!(
            fs::read_to_string(root.path().join("Vault/Sub/To Mira.md")).unwrap(),
            "Back [home](../Home.md) or away."
        );
        assert_eq!(fs::metadata(root.path().join("Vault/Home.md")).unwrap().modified().unwrap(), source_date);
    }

    #[test]
    fn zip_reader_and_writer_round_trip() {
        let mut archive = ZipArchive::new();
        archive.add_text("a.txt", "hello");
        archive.add("dir/b.bin", vec![0, 1, 2, 3, 255]);
        let bytes = archive.data(1_763_500_000);
        let entries = ZipArchive::stored_entries(&bytes).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], ZipEntry { path: "a.txt".into(), data: b"hello".to_vec() });
        assert_eq!(entries[1].path, "dir/b.bin");
        assert_eq!(entries[1].data, vec![0, 1, 2, 3, 255]);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
