//! Local Markdown images in the writing: standalone `![alt](reference)` lines render inline via
//! an atomic [`Mark::Pill`](rune::Mark::Pill) whose label is replaced by the decoded picture.
//! Missing or unreadable files show a quiet placeholder chip. Images decode off the UI thread and
//! are cached by reference.
//!
//! A picture is one object: clicking it, or moving the caret onto its line, selects it whole, and
//! its Markdown never shows. Only while someone types a reference by hand is that line plain text.
//!
//! Pasting or dropping an image re-encodes it to an immutable PNG in `.assets` beside the note
//! (32 MB and 40 megapixels at most) under a fresh uppercase UUID name, and inserts a relative
//! Markdown reference as one undo step — the same naming and limits as the Mac app's
//! `EditorMedia.swift`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use rune::{
    ClipboardContent, Color, Cx, El, ImageLimits, InlineImage, Key, KeyEvent, Mark, MarkRange,
    PillStyle, Pixels, TextEdit, TextHighlight, Tx, WakeKey, el,
};

use crate::exchange::{IMPORT_IMAGE_LIMIT, NoteExport};
use crate::icons;
use crate::markdown::parse_image_line;
use crate::model::State;
use crate::pane::{Pane, text_fingerprint};
use crate::theme::Paper;

/// The largest image file the app accepts, matching the Mac app's 32 MB.
pub const MAX_IMAGE_BYTES: usize = IMPORT_IMAGE_LIMIT;
/// The most pixels an accepted image may have (40 megapixels), matching the Mac app.
pub const MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// Shown when an image cannot be taken.
pub const IMAGE_ERROR: &str = "Choose an image smaller than 32 MB and 40 megapixels.";

/// Longest side decoded for display: the editor shows images at most 630 × 500 points, so this
/// covers 2× displays while bounding memory per image.
const DISPLAY_MAX_SIDE: u32 = 1536;
/// Most images kept decoded at once.
const MAX_CACHED_IMAGES: usize = 24;
/// The image column's inner width and tallest display height, as in the Mac app.
const MAX_IMAGE_WIDTH: f32 = 630.0;
const MAX_IMAGE_HEIGHT: f32 = 500.0;

const IMAGES_WAKE: WakeKey = WakeKey::new(71);

#[derive(Clone)]
struct LoadedImage {
    pixels: Pixels,
    width: u32,
    height: u32,
}

/// One standalone image in a body's text, in absolute byte offsets of that text.
#[derive(Clone, Debug)]
struct BodyImage {
    line: Range<usize>,
    alt: Range<usize>,
    reference: Range<usize>,
    full: Range<usize>,
    key: String,
    alt_text: String,
}

/// The images found in one body at a text revision.
struct Scan {
    rev: u64,
    len: usize,
    fingerprint: u64,
    folder: String,
    images: Vec<BodyImage>,
}

struct DecodeResult {
    key: String,
    image: Option<LoadedImage>,
}

struct ImportResult {
    job: u64,
    outcome: Result<String, ()>,
}

struct ImportWait {
    job: u64,
    pane: Pane,
    note_id: usize,
    draft_id: String,
    range: Range<usize>,
    /// The writing when the import started. If it changed since, nothing is replaced.
    text: String,
    /// Dropped images always get the blank lines before them; pasted ones only mid-line.
    leading_newlines: bool,
}

enum Source {
    Bytes(Vec<u8>),
    File(PathBuf),
}

pub struct ImageState {
    cache: HashMap<String, LoadedImage>,
    failed: HashSet<String>,
    pending: HashSet<String>,
    decode_tx: Sender<DecodeResult>,
    decode_rx: Receiver<DecodeResult>,
    import_tx: Sender<ImportResult>,
    import_rx: Receiver<ImportResult>,
    waits: Vec<ImportWait>,
    next_job: u64,
    main_scan: Option<Scan>,
    comparison_scan: Option<Scan>,
    /// The reference being typed by hand, which stays plain text until the caret leaves its line.
    typing: Option<(Pane, String)>,
}

impl Default for ImageState {
    fn default() -> Self {
        let (decode_tx, decode_rx) = mpsc::channel();
        let (import_tx, import_rx) = mpsc::channel();
        Self {
            cache: HashMap::new(),
            failed: HashSet::new(),
            pending: HashSet::new(),
            decode_tx,
            decode_rx,
            import_tx,
            import_rx,
            waits: Vec::new(),
            next_job: 0,
            main_scan: None,
            comparison_scan: None,
            typing: None,
        }
    }
}

/// Whether `path` names a file type the decoder can read, by extension.
pub fn is_image_file(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "avif" | "jxl" | "icns"
    )
}

/// Decode `bytes` (any supported raster format, ≤ 32 MB and ≤ 40 megapixels) upright at full
/// size and encode it as PNG, as the Mac app's `importImage` does.
pub fn to_png(bytes: &[u8]) -> Result<Vec<u8>, ()> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Err(());
    }
    let limits = ImageLimits::new().with_max_pixels(MAX_IMAGE_PIXELS);
    let info = rune::probe_raster(bytes, limits).map_err(|_| ())?;
    let [width, height] = info.upright_size.unwrap_or(info.encoded_size);
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err(());
    }
    let (width, height, rgba) = rune::raster_rgba_contain(bytes, width, height, limits).map_err(|_| ())?;
    rune::encode_png_rgba8(width, height, &rgba).map_err(|_| ())
}

/// Write `png` as `.assets/<UUID>.png` beside the note in `folder`, never overwriting an existing
/// file, and return the workspace-relative reference as written in the note.
pub fn store_png(root: &Path, folder: &str, png: &[u8]) -> std::io::Result<String> {
    let name = format!("{}.png", uuid::Uuid::new_v4().to_string().to_uppercase());
    let relative = format!(".assets/{name}");
    let directory = if folder.is_empty() {
        root.join(".assets")
    } else {
        crate::platform::disk_path(root, folder).join(".assets")
    };
    fs::create_dir_all(&directory)?;
    let path = directory.join(&name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options.open(&path)?;
    use std::io::Write;
    file.write_all(png)?;
    Ok(relative)
}

/// Import `bytes` as an immutable PNG beside the note at `root` / `folder`. Returns the relative
/// Markdown reference (`.assets/UUID.png`).
pub fn import_bytes(root: &Path, folder: &str, bytes: &[u8]) -> Result<String, ()> {
    let png = to_png(bytes)?;
    store_png(root, folder, &png).map_err(|_| ())
}

/// Decode an image file for display, bounded to 40 megapixels and `DISPLAY_MAX_SIDE`.
fn decode_for_display(root: &Path, folder: &str, reference: &str) -> Option<LoadedImage> {
    let bytes = NoteExport::image_data(reference, root, folder)?;
    let limits = ImageLimits::new().with_max_pixels(MAX_IMAGE_PIXELS);
    rune::probe_raster(&bytes, limits).ok()?;
    let (width, height, rgba) =
        rune::raster_rgba_contain(&bytes, DISPLAY_MAX_SIDE, DISPLAY_MAX_SIDE, limits).ok()?;
    Some(LoadedImage { pixels: Pixels::from_rgba(width, height, rgba), width, height })
}

/// Scan a body's text for standalone image lines outside fenced code.
fn scan_images(text: &str, folder: &str) -> Vec<BodyImage> {
    let mut images = Vec::new();
    let mut in_fence = false;
    let mut offset = 0usize;
    for raw_line in text.split('\n') {
        let line_start = offset;
        let line_end = line_start + raw_line.len();
        offset = line_end + 1;
        if raw_line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(image) = parse_image_line(raw_line) {
            let alt = line_start + image.alt.start..line_start + image.alt.end;
            let reference = line_start + image.reference.start..line_start + image.reference.end;
            let full = line_start + image.full.start..line_start + image.full.end;
            let reference_text = &text[reference.clone()];
            images.push(BodyImage {
                line: line_start..line_end,
                alt_text: text[alt.clone()].to_string(),
                key: format!("{folder}\u{1}{reference_text}"),
                alt,
                reference,
                full,
            });
        }
    }
    images
}

fn folder_for(s: &State, pane: Pane) -> String {
    match pane {
        Pane::Main => s.notes.get(s.active).map(|note| note.folder.clone()).unwrap_or_default(),
        Pane::Comparison => s.comparison.as_ref().map(|c| c.folder.clone()).unwrap_or_default(),
    }
}

/// The selection in order, start before end.
fn ordered_selection(edit: &TextEdit) -> Range<usize> {
    let (a, b) = edit.range();
    a.min(b)..a.max(b)
}

/// The caret, when nothing is selected.
fn caret(edit: &TextEdit) -> Option<usize> {
    let range = ordered_selection(edit);
    range.is_empty().then_some(range.start)
}

/// Whether the image's line shows as plain text because its reference is being typed.
fn typing(s: &State, pane: Pane, image: &BodyImage) -> bool {
    s.images.typing.as_ref().is_some_and(|(at, key)| *at == pane && *key == image.key)
}

/// The body's scan, only while it describes the text as it is now.
fn current_scan(s: &State, pane: Pane) -> Option<(&Scan, &TextEdit)> {
    let edit = pane.edit(s)?;
    let scan = scan_for(s, pane)?;
    (scan.rev == edit.content_revision() && scan.len == edit.text.len()).then_some((scan, edit))
}

/// The image that is selected on its own, if any.
fn selected_image(s: &State, pane: Pane) -> Option<&BodyImage> {
    let (scan, edit) = current_scan(s, pane)?;
    let selection = ordered_selection(edit);
    scan.images.iter().find(|image| image.full == selection && !typing(s, pane, image))
}

/// Whether exactly one picture is selected in `pane`, and no words.
pub fn image_selected(s: &State, pane: Pane) -> bool {
    selected_image(s, pane).is_some()
}

/// A caret on an image's line selects the image, so the next key acts on the picture and never on
/// its hidden Markdown.
fn select_under_caret(s: &mut State, pane: Pane) {
    let Some((scan, edit)) = current_scan(s, pane) else { return };
    if edit.is_composing() {
        return;
    }
    let Some(at) = caret(edit) else { return };
    let on_line = |image: &&BodyImage| image.line.start <= at && at <= image.line.end;
    let hit = scan.images.iter().find(on_line);
    let keep_typing = hit.is_some_and(|image| typing(s, pane, image));
    let select = hit.filter(|_| edit.focused && !keep_typing).map(|image| image.full.clone());
    if !keep_typing && s.images.typing.as_ref().is_some_and(|(at, _)| *at == pane) {
        s.images.typing = None;
    }
    if let (Some(range), Some(edit)) = (select, pane.edit_mut(s)) {
        edit.set_selection(range.start, range.end);
    }
}

/// A click on a picture or its placeholder selects it.
pub fn press(s: &mut State, pane: Pane, id: &str, tx: &mut Tx) -> bool {
    let Some(index) = id.split_once(':').and_then(|(_, index)| index.parse::<usize>().ok()) else {
        return false;
    };
    let Some((scan, edit)) = current_scan(s, pane) else { return false };
    if edit.is_composing() {
        return false;
    }
    let Some(range) = scan.images.get(index).map(|image| image.full.clone()) else { return false };
    let Some(key) = pane.body_key(s) else { return false };
    if let Some(edit) = pane.edit_mut(s) {
        edit.set_selection(range.start, range.end);
    }
    tx.focus(key, false);
    true
}

/// Keys around pictures: arrows step on and off them, Return writes below, and Backspace or
/// Delete next to one selects it first instead of running text into its line.
pub fn handle_key(s: &mut State, pane: Pane, ev: &KeyEvent) -> bool {
    let Some((scan, edit)) = current_scan(s, pane) else { return false };
    if scan.images.is_empty() || edit.is_composing() {
        return false;
    }
    let len = edit.text.len();
    if let Some(line) = selected_image(s, pane).map(|image| image.line.clone()) {
        let command = ev.mods.cmd || ev.mods.ctrl;
        if ev.is_command('b') || ev.is_command('i') || (ev.key == Key::Tab && !command) {
            return true;
        }
        if command || ev.mods.alt || (ev.mods.shift && ev.key != Key::Enter) {
            return false;
        }
        let Some(edit) = pane.edit_mut(s) else { return false };
        match ev.key {
            Key::Left | Key::Up if line.start > 0 => edit.set_selection(line.start - 1, line.start - 1),
            Key::Left | Key::Up => {
                // Nothing is above a picture at the very top; open a line to write on.
                edit.set_selection(0, 0);
                edit.insert("\n");
                edit.set_selection(0, 0);
            }
            Key::Right | Key::Down if line.end < len => edit.set_selection(line.end + 1, line.end + 1),
            Key::Right | Key::Down => {}
            Key::Enter => {
                edit.set_selection(line.end, line.end);
                edit.insert("\n");
                edit.set_selection(line.end + 1, line.end + 1);
            }
            _ => return false,
        }
        return true;
    }
    let Some(at) = caret(edit) else { return false };
    let bytes = edit.text.as_bytes();
    // On an empty line the usual keys remove just that line, which is what is wanted.
    let empty_line = (at == 0 || bytes[at - 1] == b'\n') && (at == len || bytes[at] == b'\n');
    let beside = |image: &&BodyImage| match ev.key {
        Key::Backspace => at > 0 && image.line.end == at - 1,
        Key::Delete => image.line.start == at + 1,
        _ => false,
    };
    if empty_line {
        return false;
    }
    let Some(range) = scan.images.iter().find(beside).map(|image| image.full.clone()) else {
        return false;
    };
    let Some(edit) = pane.edit_mut(s) else { return false };
    edit.set_selection(range.start, range.end);
    true
}

fn marker_key(pane: Pane, index: usize) -> String {
    format!("image-selected-{pane:?}-{index}")
}

/// The pictures inside the selection, by their place in the scan. Placeholders mark themselves.
fn selected_pictures(s: &State, pane: Pane) -> Vec<(usize, Range<usize>)> {
    let Some((scan, edit)) = current_scan(s, pane) else { return Vec::new() };
    let selection = ordered_selection(edit);
    if !edit.focused || selection.is_empty() {
        return Vec::new();
    }
    scan.images
        .iter()
        .enumerate()
        .filter(|(_, image)| selection.start <= image.full.start && image.full.end <= selection.end)
        .filter(|(_, image)| s.images.cache.contains_key(&image.key) && !typing(s, pane, image))
        .map(|(index, image)| (index, image.full.clone()))
        .collect()
}

/// Invisible, keyed ranges over the selected pictures, for locating their frames.
pub fn selection_markers(s: &State, pane: Pane) -> Vec<TextHighlight> {
    selected_pictures(s, pane)
        .into_iter()
        .map(|(index, range)| {
            TextHighlight::new(range, Color::TRANSPARENT).pad(0.0).key(marker_key(pane, index))
        })
        .collect()
}

/// `stack` (the element keyed `{field}-stack`) with a frame drawn over each selected picture.
pub fn with_selection_frames(
    mut stack: El,
    s: &State,
    pane: Pane,
    field: &str,
    available_width: f32,
    cx: &Cx<State>,
    p: Paper,
) -> El {
    let Some(origin) = cx.layout(&format!("{field}-stack")) else { return stack };
    let Some(scan) = scan_for(s, pane) else { return stack };
    for (index, _) in selected_pictures(s, pane) {
        let Some(rect) = cx.layout(&marker_key(pane, index)) else { continue };
        let Some(loaded) = s.images.cache.get(&scan.images[index].key) else { continue };
        let (width, height) = display_size(loaded, available_width);
        let y = rect[1] - origin[1];
        stack = stack.child(
            el().key(format!("{field}-image-frame-{index}"))
                .size(width + 2.0 * FRAME_GAP, height + 2.0 * FRAME_GAP)
                .radius(6.0)
                .fill(p.accent.alpha(0.10))
                .border(2.0, p.accent.alpha(0.75))
                .instant_entrances()
                .absolute(rect[0] - origin[0] - FRAME_GAP, y - FRAME_GAP),
        );
    }
    stack
}

/// The body's text selection color. A selected picture has its frame instead, so the line behind it
/// stays clear.
pub fn selection_color(s: &State, pane: Pane, p: Paper) -> Color {
    if image_selected(s, pane) { Color::TRANSPARENT } else { p.accent.alpha(0.20) }
}

/// How far the selection frame stands off the picture.
const FRAME_GAP: f32 = 3.0;

/// The size a picture is drawn at in a column `available_width` wide.
fn display_size(loaded: &LoadedImage, available_width: f32) -> (f32, f32) {
    let available = if available_width.is_finite() { available_width.max(80.0) } else { MAX_IMAGE_WIDTH };
    let factor = (available / loaded.width as f32)
        .min(MAX_IMAGE_HEIGHT / loaded.height as f32)
        .min(1.0);
    ((loaded.width as f32 * factor).max(1.0), (loaded.height as f32 * factor).max(1.0))
}

fn scan_for<'a>(s: &'a State, pane: Pane) -> Option<&'a Scan> {
    match pane {
        Pane::Main => s.images.main_scan.as_ref(),
        Pane::Comparison => s.images.comparison_scan.as_ref(),
    }
}

/// Ensure both bodies' scans are current, start missing decodes, and forget images that are no
/// longer referenced. Returns true when new work was started.
fn sync_scans(s: &mut State) -> bool {
    let mut started = false;
    let root = s.workspace.as_ref().map(|workspace| workspace.root().to_path_buf());
    for pane in [Pane::Main, Pane::Comparison] {
        if !pane.present(s) {
            match pane {
                Pane::Main => s.images.main_scan = None,
                Pane::Comparison => s.images.comparison_scan = None,
            }
            continue;
        }
        let folder = folder_for(s, pane);
        let fresh_and_edit = pane.edit(s).map(|edit| {
            let rev = edit.content_revision();
            let len = edit.text.len();
            let fingerprint = text_fingerprint(&edit.text);
            let fresh = match pane {
                Pane::Main => s.images.main_scan.as_ref(),
                Pane::Comparison => s.images.comparison_scan.as_ref(),
            }
            .is_some_and(|scan| {
                scan.rev == rev && scan.len == len && scan.fingerprint == fingerprint && scan.folder == folder
            });
            (rev, len, fingerprint, fresh)
        });
        let Some((rev, len, fingerprint, fresh)) = fresh_and_edit else {
            match pane {
                Pane::Main => s.images.main_scan = None,
                Pane::Comparison => s.images.comparison_scan = None,
            }
            continue;
        };
        if !fresh {
            let Some(images) = pane.edit(s).map(|edit| scan_images(&edit.text, &folder)) else { continue };
            let scan = Some(Scan { rev, len, fingerprint, folder: folder.clone(), images });
            match pane {
                Pane::Main => s.images.main_scan = scan,
                Pane::Comparison => s.images.comparison_scan = scan,
            }
            started = true;
        }
    }
    // Forget images no longer referenced by either body.
    let mut active: HashSet<String> = HashSet::new();
    for scan in [s.images.main_scan.as_ref(), s.images.comparison_scan.as_ref()].into_iter().flatten() {
        for image in &scan.images {
            active.insert(image.key.clone());
        }
    }
    s.images.cache.retain(|key, _| active.contains(key));
    s.images.failed.retain(|key| active.contains(key));
    s.images.pending.retain(|key| active.contains(key));
    // Start decodes for referenced images not yet known.
    if let Some(root) = root {
        for pane in [Pane::Main, Pane::Comparison] {
            let folder = folder_for(s, pane);
            let Some(scan) = scan_for(s, pane) else { continue };
            let images: Vec<(String, String)> = scan
                .images
                .iter()
                .map(|image| {
                    let reference = image.key.split_once('\u{1}').map(|(_, r)| r.to_string()).unwrap_or_default();
                    (image.key.clone(), reference)
                })
                .collect();
            for (key, reference) in images {
                if s.images.cache.contains_key(&key)
                    || s.images.failed.contains(&key)
                    || s.images.pending.contains(&key)
                {
                    continue;
                }
                if s.images.cache.len() + s.images.pending.len() >= MAX_CACHED_IMAGES {
                    continue;
                }
                s.images.pending.insert(key.clone());
                let tx = s.images.decode_tx.clone();
                let root = root.clone();
                let folder = folder.clone();
                let job_key = key.clone();
                let spawned = rune::task::spawn_background("matilde-image", move || {
                    let image = decode_for_display(&root, &folder, &reference);
                    let _ = tx.send(DecodeResult { key: job_key, image });
                });
                if spawned.is_err() {
                    s.images.pending.remove(&key);
                    s.images.failed.insert(key);
                }
                started = true;
            }
        }
    }
    started
}

/// Marks for one body: image pills for decoded images, quiet placeholder pills for missing ones.
fn build_marks(s: &State, pane: Pane) -> Vec<MarkRange> {
    let Some(scan) = scan_for(s, pane) else { return Vec::new() };
    let mut marks = Vec::new();
    for (index, image) in scan.images.iter().enumerate() {
        if typing(s, pane, image) {
            continue;
        }
        if s.images.cache.contains_key(&image.key) {
            marks.push(MarkRange::new(image.full.clone(), Mark::Pill(format!("image:{index}"))));
        } else if image.alt.start < image.alt.end {
            marks.push(MarkRange::new(image.alt.clone(), Mark::Pill(format!("placeholder:{index}"))));
        } else if image.reference.start < image.reference.end {
            marks.push(MarkRange::new(image.reference.clone(), Mark::Pill(format!("placeholder:{index}"))));
        }
    }
    marks
}

/// Refresh the pill marks on both bodies. Called after edits and caret moves, and once per poll.
pub fn apply_marks(s: &mut State) {
    for pane in [Pane::Main, Pane::Comparison] {
        if !pane.present(s) {
            continue;
        }
        select_under_caret(s, pane);
        let marks = {
            let Some(edit) = pane.edit(s) else { continue };
            if edit.is_composing() {
                continue;
            }
            build_marks(s, pane)
        };
        let Some(edit) = pane.edit_mut(s) else { continue };
        if edit.marks() != marks.as_slice() {
            edit.set_marks(marks);
        }
    }
}

/// Ranges to conceal so a missing image's placeholder chip shows only its label (the alt text, or
/// the reference when the alt is empty). Empty for decoded images and for a line being typed.
pub fn conceal_ranges(s: &State, pane: Pane) -> Vec<Range<usize>> {
    let Some(scan) = scan_for(s, pane) else { return Vec::new() };
    let mut ranges = Vec::new();
    for image in &scan.images {
        if typing(s, pane, image) || s.images.cache.contains_key(&image.key) {
            continue;
        }
        if image.alt.start < image.alt.end {
            ranges.push(image.line.start..image.alt.start);
            ranges.push(image.alt.end..image.full.end);
        } else if image.reference.start < image.reference.end {
            ranges.push(image.line.start..image.reference.start);
            ranges.push(image.reference.end..image.full.end);
        }
    }
    ranges
}

/// The inline images to draw in `pane`: id → [`InlineImage`] sized to the column.
pub fn inline_images(s: &State, pane: Pane, available_width: f32) -> Rc<HashMap<String, InlineImage>> {
    let mut map = HashMap::new();
    let Some(scan) = scan_for(s, pane) else { return Rc::new(map) };
    for (index, image) in scan.images.iter().enumerate() {
        if typing(s, pane, image) {
            continue;
        }
        let Some(loaded) = s.images.cache.get(&image.key) else { continue };
        let (width, height) = display_size(loaded, available_width);
        let inline = InlineImage::new(loaded.pixels.clone(), width, height, 0.0).label(image.alt_text.clone());
        map.insert(format!("image:{index}"), inline);
    }
    Rc::new(map)
}

/// The quiet placeholder style for missing images, and the default for anything else.
pub fn pill_style(s: &State, pane: Pane, p: Paper) -> impl Fn(&str) -> PillStyle + 'static {
    let selected = pane
        .edit(s)
        .filter(|edit| edit.focused)
        .and_then(|_| selected_image(s, pane))
        .and_then(|image| scan_for(s, pane)?.images.iter().position(|other| other.line == image.line))
        .map(|index| format!("placeholder:{index}"));
    move |id| {
        if selected.as_deref() == Some(id) {
            PillStyle::new()
                .bg(p.accent.alpha(0.10))
                .fg(p.ink)
                .ring(p.accent.alpha(0.75), 1.5)
                .icon(&icons::PHOTO)
                .radius(6.0)
        } else if id.starts_with("placeholder:") {
            PillStyle::new().bg(p.ink.alpha(0.05)).fg(p.muted).icon(&icons::PHOTO).radius(6.0)
        } else {
            PillStyle::new()
        }
    }
}

/// What each placeholder chip copies as plain text, by pill id: the whole image Markdown it
/// stands for, so copying a passage never drops the image syntax. Decoded images already carry
/// the same Markdown as their pill label.
pub fn copy_texts(s: &State, pane: Pane) -> Rc<HashMap<String, String>> {
    let mut map = HashMap::new();
    if let (Some(edit), Some(scan)) = (pane.edit(s), scan_for(s, pane)) {
        for (index, image) in scan.images.iter().enumerate() {
            if image.full.end <= edit.text.len() {
                map.insert(
                    format!("placeholder:{index}"),
                    edit.text[image.full.clone()].to_string(),
                );
            }
        }
    }
    Rc::new(map)
}

/// Whether any decode or import is still running, so the poll can keep a timer armed.
pub fn busy(s: &State) -> bool {
    !s.images.pending.is_empty() || !s.images.waits.is_empty()
}

#[cfg(test)]
pub fn loaded_count(s: &State) -> usize {
    s.images.cache.len()
}

/// Drain finished decodes and imports, scan for new references, and refresh the marks. Returns
/// true when visible state changed.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = drain(s);
    let mut finished = Vec::new();
    loop {
        match s.images.import_rx.try_recv() {
            Ok(result) => finished.push(result),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
        }
    }
    for result in finished {
        let Some(wait) = s.images.waits.iter().position(|wait| wait.job == result.job) else { continue };
        match result.outcome {
            Ok(reference) => {
                let wait = s.images.waits.remove(wait);
                match insert_reference(s, &wait, &reference) {
                    Insertion::Done => changed = true,
                    // Try again once the input method is done.
                    Insertion::Waiting => {
                        s.images.waits.push(wait);
                        let _ = s.images.import_tx.send(ImportResult {
                            job: result.job,
                            outcome: Ok(reference),
                        });
                    }
                    Insertion::Gone => {}
                }
            }
            Err(()) => {
                s.images.waits.remove(wait);
                s.set_error_notice(IMAGE_ERROR);
                changed = true;
            }
        }
    }
    changed |= sync_scans(s);
    apply_marks(s);
    if busy(s) {
        tx.wake_at_key(IMAGES_WAKE, now + 0.12);
    }
    changed
}

/// Refresh without timers: drains finished decodes, rescans changed texts and updates the marks.
/// Called after every editor edit and by tests.
pub fn refresh(s: &mut State) -> bool {
    let mut changed = drain(s);
    changed |= sync_scans(s);
    apply_marks(s);
    changed
}

/// Refresh after an edit. A reference that was just completed by hand stays plain text until the
/// caret leaves it, so typing on is never taken for typing over the picture.
pub fn edited(s: &mut State) {
    for pane in [Pane::Main, Pane::Comparison] {
        let Some(edit) = pane.edit(s) else { continue };
        let Some(at) = caret(edit).filter(|_| edit.focused) else { continue };
        let Some(old) = scan_for(s, pane) else { continue };
        let start = edit.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = edit.text[at..].find('\n').map_or(edit.text.len(), |i| at + i);
        let folder = folder_for(s, pane);
        let typed = scan_images(&edit.text[start..end], &folder)
            .pop()
            .map(|image| image.key)
            .filter(|key| !old.images.iter().any(|image| image.key == *key));
        if let Some(key) = typed {
            s.images.typing = Some((pane, key));
        }
    }
    refresh(s);
}

fn drain(s: &mut State) -> bool {
    let mut changed = false;
    loop {
        match s.images.decode_rx.try_recv() {
            Ok(result) => {
                if s.images.pending.remove(&result.key) {
                    match result.image {
                        Some(image) => {
                            s.images.failed.remove(&result.key);
                            s.images.cache.insert(result.key, image);
                        }
                        None => {
                            s.images.failed.insert(result.key);
                        }
                    }
                    changed = true;
                }
            }
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
        }
    }
    changed
}

enum Insertion {
    Done,
    Waiting,
    Gone,
}

fn insert_reference(s: &mut State, wait: &ImportWait, reference: &str) -> Insertion {
    let (edit, key) = match wait.pane {
        Pane::Main => {
            // The note it was added to, even when another one is open by now.
            let Some(note) = s.notes.iter_mut().find(|note| note.id == wait.note_id) else {
                return Insertion::Gone;
            };
            let key = format!("body-{}", note.id);
            (&mut note.body, key)
        }
        Pane::Comparison => {
            let Some(comparison) = s.comparison.as_mut() else { return Insertion::Gone };
            if comparison.draft_id != wait.draft_id {
                return Insertion::Gone;
            }
            let key = format!("comparison-body-{}", comparison.draft_id);
            (&mut comparison.body, key)
        }
    };
    if edit.is_composing() {
        return Insertion::Waiting;
    }
    let len = edit.text.len();
    let wanted = if edit.text == wait.text {
        wait.range.clone()
    } else {
        // Writing went on during the import: put the picture at the caret and replace nothing.
        let caret = insertion_range(edit).end;
        caret..caret
    };
    let mut start = wanted.start.min(len);
    let end = wanted.end.min(len);
    while start > 0 && !edit.text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = end;
    while end < len && !edit.text.is_char_boundary(end) {
        end += 1;
    }
    if start > end {
        return Insertion::Gone;
    }
    let leading = wait.leading_newlines
        || (start > 0 && edit.text.as_bytes().get(start - 1).is_some_and(|&b| b != b'\n'));
    let mut inserted = String::new();
    if leading {
        inserted.push_str("\n\n");
    }
    inserted.push_str("![Image](");
    inserted.push_str(reference);
    inserted.push_str(")\n\n");
    edit.set_selection(start, end);
    edit.insert(&inserted);
    let caret = start + inserted.len();
    edit.set_selection(caret, caret);
    let _ = key;
    Insertion::Done
}

/// The insertion point an image goes to: the body's selection when it is focused, else the end.
fn insertion_range(edit: &TextEdit) -> Range<usize> {
    let len = edit.text.len();
    if !edit.focused {
        return len..len;
    }
    let (a, b) = edit.range();
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let mut start = start.min(len);
    let mut end = end.min(len);
    while start > 0 && !edit.text.is_char_boundary(start) {
        start -= 1;
    }
    while end < len && !edit.text.is_char_boundary(end) {
        end += 1;
    }
    start..end.max(start)
}

fn start_import(s: &mut State, pane: Pane, source: Source, leading_newlines: bool) -> bool {
    let Some(workspace) = s.workspace.as_ref() else {
        s.set_error_notice(IMAGE_ERROR);
        return true;
    };
    let root = workspace.root().to_path_buf();
    let Some(edit) = pane.edit(s) else { return false };
    let range = insertion_range(edit);
    let text = edit.text.clone();
    let folder = folder_for(s, pane);
    let (note_id, draft_id) = match pane {
        Pane::Main => (s.notes.get(s.active).map(|note| note.id).unwrap_or(0), String::new()),
        Pane::Comparison => (0, s.comparison.as_ref().map(|c| c.draft_id.clone()).unwrap_or_default()),
    };
    let job = s.images.next_job;
    s.images.next_job += 1;
    let tx = s.images.import_tx.clone();
    let spawned = rune::task::spawn_background("matilde-image-import", move || {
        let outcome = run_import(&root, &folder, source);
        let _ = tx.send(ImportResult { job, outcome });
    });
    if spawned.is_err() {
        s.set_error_notice(IMAGE_ERROR);
        return true;
    }
    s.images.waits.push(ImportWait { job, pane, note_id, draft_id, range, text, leading_newlines });
    true
}

fn run_import(root: &Path, folder: &str, source: Source) -> Result<String, ()> {
    let bytes = match source {
        Source::Bytes(bytes) => bytes,
        Source::File(path) => {
            let meta = fs::metadata(&path).map_err(|_| ())?;
            if !meta.is_file() || meta.len() as usize > MAX_IMAGE_BYTES {
                return Err(());
            }
            fs::read(&path).map_err(|_| ())?
        }
    };
    import_bytes(root, folder, &bytes)
}

/// Handle a paste into the writing: an image is stored beside the note and referenced; a URL
/// over selected words becomes a Markdown link; anything else is left to the editor.
pub fn on_paste(s: &mut State, pane: Pane, content: &ClipboardContent, _tx: &mut Tx) -> bool {
    if pane.edit(s).is_some_and(|edit| edit.is_composing()) {
        return false;
    }
    if let Some(image) = content.image() {
        let (width, height) = image.size();
        let png = image.png();
        if png.len() > MAX_IMAGE_BYTES || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
            s.set_error_notice(IMAGE_ERROR);
            return true;
        }
        return start_import(s, pane, Source::Bytes(png.to_vec()), false);
    }
    let files = content.files();
    if files.len() == 1 && is_image_file(&files[0]) {
        return start_import(s, pane, Source::File(files[0].clone()), false);
    }
    if crate::links::paste_url_over_selection(s, pane, content.text()) {
        return true;
    }
    false
}

/// Handle image files dropped on the writing.
pub fn on_drop_files(s: &mut State, pane: Pane, paths: &[PathBuf]) {
    if paths.len() != 1 || !is_image_file(&paths[0]) {
        return;
    }
    start_import(s, pane, Source::File(paths[0].clone()), true);
}

/// Whether a file drag with these paths should be accepted by the writing.
pub fn accepts_drop(paths: &[PathBuf]) -> bool {
    paths.len() == 1 && is_image_file(&paths[0])
}


#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let rgba = vec![180u8; (width as usize) * (height as usize) * 4];
        rune::encode_png_rgba8(width, height, &rgba).unwrap()
    }

    /// The 24 bytes a PNG probe reads: signature and IHDR (enough to check dimensions).
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes
    }

    #[test]
    fn import_writes_an_immutable_png_beside_the_note() {
        let root = tempdir().unwrap();
        let reference = import_bytes(root.path(), "Essays", &png(4, 3)).unwrap();
        assert!(reference.starts_with(".assets/"), "{reference}");
        assert!(reference.ends_with(".png"));
        let name = reference.trim_start_matches(".assets/").trim_end_matches(".png");
        let uuid = uuid::Uuid::parse_str(name).unwrap();
        assert_eq!(name, uuid.to_string().to_uppercase(), "uppercase UUID like the Mac app");
        let path = root.path().join("Essays").join(&reference);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let second = import_bytes(root.path(), "Essays", &png(4, 3)).unwrap();
        assert_ne!(reference, second);
        assert_eq!(fs::read(&path).unwrap(), bytes, "the first file is untouched");
    }

    #[test]
    fn import_limits_match_the_mac_app() {
        // 40 megapixels passes the probe; one pixel more is refused before decoding.
        let limits = ImageLimits::new().with_max_pixels(MAX_IMAGE_PIXELS);
        assert!(rune::probe_raster(&png_header(8000, 5000), limits).is_ok());
        assert!(rune::probe_raster(&png_header(8192, 4883), limits).is_err());
        assert!(to_png(&png_header(8192, 4883)).is_err());
        // Over 32 MB is refused before decoding.
        let mut huge = png_header(10, 10);
        huge.resize(MAX_IMAGE_BYTES + 1, 0);
        assert!(to_png(&huge).is_err());
        // Garbage and empty input are refused.
        assert!(to_png(b"not an image").is_err());
        assert!(to_png(b"").is_err());
    }

    #[test]
    fn references_must_stay_inside_the_workspace() {
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let secret = outside.path().join("secret.png");
        fs::write(&secret, png(2, 2)).unwrap();
        assert!(NoteExport::image_data("../secret.png", root.path(), "").is_none());
        assert!(NoteExport::image_data(&secret.to_string_lossy(), root.path(), "").is_none());
        assert!(NoteExport::image_data("https://example.com/a.png", root.path(), "").is_none());
        assert!(NoteExport::image_data("/etc/hosts", root.path(), "").is_none());
        fs::create_dir_all(root.path().join("Notes/.assets")).unwrap();
        fs::write(root.path().join("Notes/.assets/a.png"), png(2, 2)).unwrap();
        assert!(NoteExport::image_data(".assets/a.png", root.path(), "Notes").is_some());
        assert!(NoteExport::image_data(".assets/a.png", root.path(), "").is_none());
    }

    #[test]
    fn scan_finds_only_standalone_images_outside_fences() {
        let text = "intro\n![diagram](.assets/a.png)\ninline ![x](y.png) text\n```\n![code](c.png)\n```\n![](b%20c.png)  \n![trailing text](z.png) more";
        let images = scan_images(text, "Essays");
        assert_eq!(images.len(), 2, "{images:?}");
        assert_eq!(&text[images[0].alt.clone()], "diagram");
        assert_eq!(&text[images[0].reference.clone()], ".assets/a.png");
        assert_eq!(&text[images[0].full.clone()], "![diagram](.assets/a.png)");
        assert_eq!(images[0].key, "Essays\u{1}.assets/a.png");
        assert_eq!(images[0].alt_text, "diagram");
        assert_eq!(&text[images[1].reference.clone()], "b%20c.png");
        assert!(images[1].alt.is_empty());
    }

    #[test]
    fn decoding_resolves_only_local_workspace_files() {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("Notes/.assets")).unwrap();
        fs::write(root.path().join("Notes/.assets/a.png"), png(4, 2)).unwrap();
        let loaded = decode_for_display(root.path(), "Notes", ".assets/a.png").expect("decodes");
        assert_eq!((loaded.width, loaded.height), (4, 2));
        assert!(decode_for_display(root.path(), "Notes", ".assets/missing.png").is_none());
        assert!(decode_for_display(root.path(), "Notes", "../a.png").is_none());
        assert!(decode_for_display(root.path(), "", "https://example.com/a.png").is_none());
    }
}
