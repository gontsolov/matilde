//! Paper that moves the way paper does: a new note is a sheet slid off a pad, a note moved to
//! Trash is crumpled and tossed, and an empty one goes back down onto the pad.
//!
//! Only creating and deleting move paper; switching notes never does. The page you are on is always
//! the real one and takes typing and clicks at once: what is on its way out is a lifeless copy.
//! Under Reduce Motion nothing here plays.

use std::cell::Cell;
use std::sync::LazyLock;

use rune::{Curve, Cx, Easing, El, ElementShader, Live, ShaderSpec, ShaderUniforms, TextEdit, Tx, WakeKey, col, el, row, text, text_input};

use crate::markdown::style_markdown_with;
use crate::model::{Note, Screen, State};
use crate::shaders;
use crate::theme::{Paper, serif, ui_font};

const WAKE: WakeKey = WakeKey::new(27);

const NEW_SECONDS: f64 = 0.52;
const CRUMPLE_SECONDS: f64 = 0.78;
const BACK_SECONDS: f64 = 0.44;
/// When the pad starts to sink away again.
const PAD_SINKS: f64 = 0.26;
/// How far below the window's edge the pad rests.
const PAD_DOWN: f32 = 44.0;
const TILT: f32 = 0.022;

/// What lies under a new sheet while it comes in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Under {
    Home,
    Page { note: usize, offset: f32, column: Option<Column> },
}

enum Kind {
    New { note: usize, under: Under },
    Crumple { page: Box<Note>, offset: f32, column: Option<Column> },
    Back { page: Box<Note>, column: Option<Column> },
}

struct Playing {
    kind: Kind,
    /// The page this plays over: the open note, or none on Home. Going elsewhere ends it.
    over: Option<usize>,
    started: Option<f64>,
    pad_sunk: bool,
    /// Drawn at its first position, so it can start to move.
    seen: Cell<bool>,
}

pub struct PaperMotion {
    playing: Option<Playing>,
    slide: Live<[f32; 2]>,
    tilt: Live<f32>,
    pad: Live<[f32; 2]>,
    crumple: Live<f32>,
    /// What the last drawn frame knew: the window's height, and whether motion is unwanted.
    height: Cell<f32>,
    still: Cell<bool>,
    /// Where the open page's writing stands: its left edge, its top on the page and its width.
    column: Cell<Option<Column>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    x: f32,
    y: f32,
    width: f32,
}

impl Default for PaperMotion {
    fn default() -> Self {
        Self {
            playing: None,
            slide: Live::new([0.0, 0.0]),
            tilt: Live::new(0.0),
            pad: Live::new([0.0, PAD_DOWN]),
            crumple: Live::new(0.0),
            height: Cell::new(820.0),
            still: Cell::new(true),
            column: Cell::new(None),
        }
    }
}

impl PaperMotion {
    fn play(&mut self, kind: Kind, over: Option<usize>) {
        self.rest();
        if self.still.get() {
            return;
        }
        match kind {
            Kind::New { .. } => {
                self.slide.snap([0.0, self.height.get()]);
                self.tilt.snap(TILT);
            }
            Kind::Crumple { .. } => {
                self.crumple.snap(0.0);
            }
            Kind::Back { .. } => {}
        }
        self.playing = Some(Playing { kind, over, started: None, pad_sunk: false, seen: Cell::new(false) });
    }

    /// Everything flat and still.
    fn rest(&mut self) {
        self.playing = None;
        self.slide.snap([0.0, 0.0]);
        self.tilt.snap(0.0);
        self.pad.snap([0.0, PAD_DOWN]);
        self.crumple.snap(0.0);
    }

    #[cfg(test)]
    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }

    /// Whether the open page itself is still sliding in.
    pub fn sheet_moves(&self, note: usize) -> bool {
        matches!(self.playing, Some(Playing { kind: Kind::New { note: new, .. }, .. }) if new == note)
    }

    /// Keep where the open page's writing stands, for the copy of it. Called while drawing.
    pub fn look_at(&self, cx: &Cx<State>, note: usize) {
        let column = cx.layout("page-group").zip(cx.layout(&format!("title-{note}"))).map(|(page, title)| Column {
            x: title[0] - page[0],
            y: title[1] - page[1],
            width: title[2],
        });
        self.column.set(column);
    }

    /// Called while drawing.
    pub fn look(&self, height: f32, still: bool) {
        self.height.set(height);
        self.still.set(still);
        if let Some(playing) = &self.playing {
            playing.seen.set(true);
        }
    }
}

fn is_blank(note: &Note) -> bool {
    [&note.title, &note.goal, &note.body].iter().all(|field| field.text.trim().is_empty())
}

impl State {
    /// What a new sheet would cover. Asked before the note is made.
    pub fn paper_under(&self) -> Under {
        match self.notes.get(self.active) {
            Some(note) if self.screen == Screen::Editor => {
                Under::Page { note: note.id, offset: self.place.offset_of(note.id), column: self.paper_motion.column.get() }
            },
            _ => Under::Home,
        }
    }

    pub fn play_new_sheet(&mut self, note: usize, under: Under) {
        self.paper_motion.play(Kind::New { note, under }, Some(note));
    }

    /// The page that was open has just gone to Trash.
    pub fn play_discard(&mut self, page: Note, offset: f32) {
        let over = (self.screen == Screen::Editor).then(|| self.notes.get(self.active).map(|note| note.id)).flatten();
        let column = self.paper_motion.column.get();
        let kind = if is_blank(&page) {
            Kind::Back { page: Box::new(page), column }
        } else {
            Kind::Crumple { page: Box::new(page), offset, column }
        };
        self.paper_motion.play(kind, over);
    }
}

/// Start what has been drawn once, and clear it away when it is over.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let open = (s.screen == Screen::Editor).then(|| s.notes.get(s.active).map(|note| note.id)).flatten();
    let motion = &mut s.paper_motion;
    let Some(playing) = motion.playing.as_mut() else { return false };
    if playing.over != open {
        motion.rest();
        return true;
    }
    let Some(started) = playing.started else {
        if playing.seen.get() {
            playing.started = Some(now);
            match playing.kind {
                Kind::New { .. } => {
                    motion.slide.set([0.0, 0.0]);
                    motion.tilt.set(0.0);
                    motion.pad.set([0.0, 0.0]);
                }
                Kind::Crumple { .. } => {
                    motion.crumple.set(1.0);
                }
                Kind::Back { .. } => {
                    motion.slide.set([0.0, motion.height.get()]);
                    motion.tilt.set(TILT);
                    motion.pad.set([0.0, 0.0]);
                }
            }
        }
        tx.wake_at_key(WAKE, now + 0.008);
        return true;
    };
    let length = match playing.kind {
        Kind::New { .. } => NEW_SECONDS,
        Kind::Crumple { .. } => CRUMPLE_SECONDS,
        Kind::Back { .. } => BACK_SECONDS,
    };
    if now >= started + length {
        motion.rest();
        return true;
    }
    if !playing.pad_sunk && !matches!(playing.kind, Kind::Crumple { .. }) {
        if now >= started + PAD_SINKS {
            playing.pad_sunk = true;
            motion.pad.set([0.0, PAD_DOWN]);
        } else {
            tx.wake_at_key(WAKE, started + PAD_SINKS);
            return false;
        }
    }
    tx.wake_at_key(WAKE, started + length);
    false
}

/// The open page as a sheet of paper that can slide. It is the same element at rest.
pub fn sheet(s: &State, note: usize, content: El, p: Paper) -> El {
    let mut sheet = el().key(format!("page-sheet-{note}")).w_full().h_full().absolute(0.0, 0.0).child(content);
    if s.paper_motion.sheet_moves(note) {
        sheet = slid(s, sheet.child(edge(p)), Easing::EASE_OUT, 0.44, p);
    }
    sheet
}

fn slid(s: &State, sheet: El, easing: Easing, seconds: f32, p: Paper) -> El {
    let curve = Curve::tween(seconds, easing);
    sheet
        .fill(p.bg)
        .shadow(0.0, 22.0, p.shadow)
        .live_offset(s.paper_motion.slide.smooth_with(curve))
        .live_rotation(s.paper_motion.tilt.smooth_with(curve))
}

/// The sheet's own top edge, so a blank page reads against the page it covers.
fn edge(p: Paper) -> El {
    el().w_full().h(1.0).fill(p.hairline).absolute(0.0, 0.0).inert()
}

/// Under a new sheet: the page that was open.
pub fn under(s: &State, cx: &Cx<State>, home: impl FnOnce(usize) -> El, p: Paper) -> Option<El> {
    let Playing { kind: Kind::New { note, under }, .. } = s.paper_motion.playing.as_ref()? else { return None };
    let page = match *under {
        Under::Home => home(*note),
        Under::Page { note, offset, column } => {
            let note = s.notes.iter().find(|other| other.id == note)?;
            still_page(s, cx, note, offset, column, p)
        }
    };
    Some(el().key("paper-under").w_full().h_full().absolute(0.0, 0.0).inert().instant_entrances().child(page))
}

/// Over the page: what has just been deleted, on its way out, or the pad a sheet comes off.
pub fn over(s: &State, cx: &Cx<State>, p: Paper, dark: bool) -> Option<El> {
    let playing = s.paper_motion.playing.as_ref()?;
    let layer = el().key("paper-over").w_full().h_full().absolute(0.0, 0.0).inert().instant_entrances().clip_y();
    Some(match &playing.kind {
        Kind::New { .. } => layer.child(pad(s, p)),
        Kind::Back { page, column } => {
            let blank = el()
                .key("paper-back")
                .w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .child(still_page(s, cx, page, 0.0, *column, p))
                .child(edge(p));
            layer.child(slid(s, blank, Easing::EASE_IN, 0.32, p)).child(pad(s, p))
        }
        Kind::Crumple { page, offset, column } => layer.child(
            el().key("paper-crumple")
                .w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .fill(p.bg)
                .shader(crumpled(&s.paper_motion.crumple, dark))
                .child(still_page(s, cx, page, *offset, *column, p)),
        ),
    })
}

/// The top edges of a few sheets, along the bottom of the window.
fn pad(s: &State, p: Paper) -> El {
    let mut pad = el()
        .key("paper-pad")
        .w_full()
        .h_full()
        .absolute(0.0, 0.0)
        .live_offset(s.paper_motion.pad.smooth_with(Curve::tween(0.18, Easing::EASE_OUT)));
    let height = s.paper_motion.height.get();
    for sheet in 0..4 {
        let step = sheet as f32;
        let row = row()
            .key(format!("paper-pad-{sheet}"))
            .w_full()
            .h(60.0)
            .px(14.0 - step * 3.0)
            .absolute(0.0, height - 26.0 + step * 6.0)
            .child(el().w_full().h_full().radius(3.0).fill(p.card).border(1.0, p.hairline).shadow(-1.0, 6.0, p.shadow.alpha(0.05)));
        pad = pad.child(row);
    }
    pad
}

fn crumpled(progress: &Live<f32>, dark: bool) -> ElementShader {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(CRUMPLE_WGSL));
    ElementShader::new((*SPEC).clone()).uniforms(
        ShaderUniforms::new()
            .live_f32(progress.smooth_with(Curve::linear(CRUMPLE_SECONDS as f32)))
            .f32(if dark { 1.0 } else { 0.0 }),
    )
}

/// One unseen point drawn with the crumple, so it is ready before the first note is deleted.
pub fn ready() -> El {
    static GONE: LazyLock<Live<f32>> = LazyLock::new(|| Live::new(1.0));
    el().key("paper-ready").size(1.0, 1.0).absolute(0.0, 0.0).inert().shader(crumpled(&GONE, false))
}

/// As much of a text as a page scrolled to offset can show, and no more.
fn visible_part(text: &str, offset: f32, height: f32, leading: f32) -> &str {
    let lines = ((offset + height) / leading.max(8.0)).ceil() as usize + 2;
    let (mut left, mut end) = (lines, text.len());
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        at += line.len();
        // No line of the page holds more characters than this.
        left = left.saturating_sub(1 + line.chars().count() / 130);
        if left == 0 {
            end = at;
            break;
        }
    }
    text[..end].trim_end_matches('\n')
}

/// A copy of a page as it was left, which nothing can be done to.
fn still_page(s: &State, cx: &Cx<State>, note: &Note, offset: f32, place: Option<Column>, p: Paper) -> El {
    let height = s.paper_motion.height.get();
    let field = format!("still-body-{}", note.id);
    let shown = TextEdit::new(visible_part(&note.body.text, offset, height, s.prefs.body_leading()))
        .with_return_inserts_newline(true);
    let styled = style_markdown_with(&shown.text, None, p, s.prefs.scale());
    let gaps = styled.gaps(s.prefs.body_size(), s.prefs.body_leading());
    let empty = shown.text.is_empty();
    let body = text_input(&shown, serif(s.prefs.body_size(), 400.0, s.prefs.body_leading()))
        .key(field.clone())
        .return_inserts_newline(true)
        .placeholder(if empty { "Start writing…" } else { "" }, p.muted.alpha(0.45))
        .w_full()
        .color(p.ink)
        .spellcheck(false)
        .spans(styled.spans)
        .conceal(styled.conceal)
        .replace_ranges(styled.replacements)
        .line_widgets(crate::paragraph_gaps(&field, gaps, |_s: &mut State| None))
        .text_highlights(
            crate::checklist::marker_highlights(&field, &styled.checkboxes)
                .chain(crate::divider::marker_highlights(&field, &styled.dividers)),
        );
    let body = crate::divider::with_rules(body, &field, &styled.dividers, cx, p);
    let body = crate::checklist::with_boxes(body, &field, &styled.checkboxes, cx, p, s.prefs.scale(), |_s: &mut State| None);

    let (title, title_ink) = if note.title.text.is_empty() {
        ("Untitled".to_string(), p.muted.alpha(0.5))
    } else {
        (note.title.text.to_string(), p.ink)
    };
    let (goal, goal_ink) = if note.goal.text.is_empty() {
        ("Add a writing goal…".to_string(), p.muted.alpha(0.55))
    } else {
        (note.goal.text.to_string(), p.muted)
    };
    let column = match place {
        Some(place) => col().w(place.width).pt(place.y).absolute(place.x, 0.0),
        None => col().w_full().max_w(640.0).shrink().pt(54.0),
    };
    let column = column
        .gap(14.0)
        .child(text(title).font(serif(s.prefs.title_size(), 600.0, s.prefs.title_leading())).color(title_ink).w_full().wrap())
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(text("⚑").font(ui_font(12.5, 500.0)).color(p.muted.alpha(0.7)))
                .child(
                    text(goal)
                        .font(serif(s.prefs.goal_size(), 400.0, s.prefs.goal_leading()).italic())
                        .color(goal_ink)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                ),
        )
        .child(el().w_full().h(6.0))
        .child(body);
    el().key(format!("still-page-{}", note.id))
        .w_full()
        .h_full()
        .clip_y()
        .inert()
        .fill(p.bg)
        .child(shaders::paper_surface(format!("still-paper-{}", note.id), p.bg, p.preset, false))
        .child(row().w_full().h_full().justify_center().items_start().px(56.0).absolute(0.0, -offset).child(column))
}

/// For pictures: a new note made from a page, or from Home.
pub fn new_scene(dark: bool, home: bool) -> State {
    let mut s = State::default();
    s.theme_override = Some(dark);
    s.active = 0;
    s.screen = if home { Screen::Home } else { Screen::Editor };
    s.paper_motion.still.set(false);
    let under = s.paper_under();
    if let Some(id) = s.create_note_now() {
        s.play_new_sheet(id, under);
    }
    s
}

/// For pictures: a page with writing on it, or an empty one, that has just been deleted.
pub fn crumple_scene(dark: bool, blank: bool) -> State {
    let mut s = State::default();
    s.theme_override = Some(dark);
    s.active = 0;
    s.screen = Screen::Editor;
    s.paper_motion.still.set(false);
    if blank {
        s.create_note_now();
    }
    let page = s.notes.remove(0);
    s.play_discard(page, 0.0);
    s
}

/// The page creases into facets, draws together into a ball and drops out of the window. Each
/// facet shows its own part of the page, so the writing breaks along the folds.
const CRUMPLE_WGSL: &str = r#"
const BALL: f32 = 54.0;

fn rnd(p: vec2<f32>) -> vec2<f32> {
    var q = fract(vec3<f32>(p.x, p.y, p.x) * vec3<f32>(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yzx + vec3<f32>(33.33));
    return fract((q.xx + q.yz) * q.zy);
}

fn spin(p: vec2<f32>, a: f32) -> vec2<f32> {
    return vec2<f32>(cos(a) * p.x - sin(a) * p.y, sin(a) * p.x + cos(a) * p.y);
}

fn drift(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(rnd(i).x, rnd(i + vec2<f32>(1.0, 0.0)).x, u.x),
        mix(rnd(i + vec2<f32>(0.0, 1.0)).x, rnd(i + vec2<f32>(1.0, 1.0)).x, u.x),
        u.y,
    ) * 2.0 - 1.0;
}

// The facet around p: its middle, which way it leans and its neighbour does, and how far p is
// from the fold between them.
struct Facet { middle: vec2<f32>, lean: vec2<f32>, next: vec2<f32>, fold: f32 }

fn facet(p: vec2<f32>) -> Facet {
    let base = floor(p);
    var near = 9.0;
    var second = 9.0;
    var out: Facet;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let cell = base + vec2<f32>(f32(x), f32(y));
            let r = rnd(cell + vec2<f32>(17.0, 41.0));
            let middle = cell + r;
            let d = length(p - middle);
            if (d < near) {
                second = near;
                near = d;
                out.next = out.lean;
                out.middle = middle;
                out.lean = rnd(cell + vec2<f32>(71.0, 3.0)) * 2.0 - 1.0;
            } else if (d < second) {
                second = d;
                out.next = rnd(cell + vec2<f32>(71.0, 3.0)) * 2.0 - 1.0;
            }
        }
    }
    out.fold = second - near;
    return out;
}

fn outline(q: vec2<f32>, half: vec2<f32>, round: f32) -> f32 {
    let u = q / half;
    return mix(max(abs(u.x), abs(u.y)), length(u), round);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let t = clamp(rune_param(0u), 0.0, 1.0);
    let dark = rune_param(1u);
    if (t >= 1.0) { return vec4<f32>(0.0); }
    if (t <= 0.0) { return rune_sample(in.uv); }
    let size = u_rune.size;
    let page = size * 0.5;

    let crease = smoothstep(0.0, 0.26, t);
    let gather = smoothstep(0.05, 0.62, t);
    let fall = max(t - 0.56, 0.0) / 0.44;
    let half = mix(page, vec2<f32>(BALL), gather);
    let drop = fall * fall * (page.y + BALL + 120.0) - 46.0 * fall;
    let centre = page + vec2<f32>(34.0 * fall, drop);
    let turned = 0.16 * gather + 1.1 * fall;
    let round = smoothstep(0.25, 0.95, gather);

    let at = in.uv * size - centre;
    let q = spin(at, -turned);
    let p = q / half;

    // Folds keep their place on the sheet, so they gather with it. They run slantwise, longer
    // than they are wide.
    let shape = vec2<f32>(mix(size.x / size.y, 1.0, gather), 1.0);
    let sp = p * shape * 1.9;
    let across = vec2<f32>(sp.x * 0.95 + sp.y * 0.42, sp.y * 1.15 - sp.x * 0.30);
    let big = facet(across + vec2<f32>(5.3, 8.1));
    let small = facet(spin(across, 0.9) * vec2<f32>(1.9, 2.9) + vec2<f32>(31.0, 12.0));

    // The outline buckles as the sheet folds.
    let buckle = (0.55 * drift(sp * 1.7 + 3.0) + 0.45 * drift(sp * 4.6 + 9.0)) * crease;
    let n = outline(q, half, round) * (1.0 + 0.05 * crease + mix(0.035, 0.085, gather) * buckle);
    let inside = (1.0 - n) * min(half.x, half.y);

    let reach = spin(at - vec2<f32>(0.0, mix(6.0, 14.0, gather)), -turned);
    let corner = mix(26.0, BALL, round);
    let gap = abs(reach) - half + vec2<f32>(corner + 8.0);
    let beyond = length(max(gap, vec2<f32>(0.0))) + min(max(gap.x, gap.y), 0.0) - corner;
    let shadow = (1.0 - smoothstep(-14.0, 26.0, beyond)) * mix(0.11, 0.35, dark) * crease;
    if (inside < -1.0) { return vec4<f32>(0.0, 0.0, 0.0, shadow); }

    // Inside a facet the writing keeps nearly its own size instead of shrinking to dust.
    let slant = big.middle - vec2<f32>(5.3, 8.1);
    let middle = vec2<f32>(slant.x * 1.15 - slant.y * 0.42, slant.y * 0.95 + slant.x * 0.30) / (1.2185 * shape * 1.9);
    let zoom = min(vec2<f32>(1.0), 2.4 * half / page);
    let from_page = middle + (p - middle) * zoom + big.lean * 0.022 * crease;
    let uv = clamp(0.5 + 0.5 * from_page, vec2<f32>(0.001), vec2<f32>(0.999));
    let spread = 0.3 * zoom / half * 0.5;
    var c = rune_sample_srgb(uv + spread * vec2<f32>(1.0, 0.4)).rgb;
    c += rune_sample_srgb(uv + spread * vec2<f32>(-0.4, 1.0)).rgb;
    c += rune_sample_srgb(uv + spread * vec2<f32>(-1.0, -0.4)).rgb;
    c += rune_sample_srgb(uv + spread * vec2<f32>(0.4, -1.0)).rgb;
    c *= 0.25;

    // Light from the top left.
    let sun = vec2<f32>(-0.55, -0.83);
    let slope = spin(big.lean, turned);
    let ripple = spin(small.lean, turned);
    let strength = crease * mix(mix(0.07, 0.12, gather), mix(0.04, 0.075, gather), dark);
    // Each facet bends a little towards its folds, so none of them is flat.
    let bend = dot(p - middle, sun) * mix(0.9, 0.5, gather);
    c += vec3<f32>(1.0, 0.98, 0.93) * (dot(slope, sun) + 0.4 * dot(ripple, sun) + bend - 0.42) * strength;
    // A fold catches light on one side and holds shade on the other, the sharper the bend.
    let ridge = dot(spin(big.lean - big.next, turned), sun);
    let crest = dot(spin(small.lean - small.next, turned), sun);
    let lines = ridge * (1.0 - smoothstep(0.0, 0.05, big.fold)) + 0.45 * crest * (1.0 - smoothstep(0.0, 0.07, small.fold));
    c += vec3<f32>(1.0, 1.0, 0.95) * lines * crease * mix(0.075, 0.05, dark);
    // A ball is round.
    let bulge = dot(at / half, sun) * 0.5 - 0.34 * n * n;
    c += vec3<f32>(1.0, 0.98, 0.94) * bulge * gather * mix(0.24, 0.12, dark);
    c += vec3<f32>(0.035) * gather * dark;

    let alpha = clamp(inside + 0.5, 0.0, 1.0);
    let lit = rune_from_srgb(vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0)).rgb;
    return vec4<f32>(lit * alpha, alpha + shadow * (1.0 - alpha));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use rune::{Env, Runtime};
    use std::path::Path;

    const FRAME: f64 = 1.0 / 60.0;

    fn opened(root: &Path, store: &Path) -> Runtime<State> {
        std::fs::write(root.join("Letter.md"), "Dear you,\n\n- [ ] post it\n\n---\n\nYours").unwrap();
        std::fs::write(root.join("Second.md"), "Another page").unwrap();
        let mut state = State::loaded(Workspace::open(root, store).unwrap()).unwrap();
        state.theme_override = Some(false);
        let mut runtime = Runtime::new(state, crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.poll = Some(crate::model::poll_state);
        runtime.frame(0.0);
        runtime.update(|s, _tx| s.open_note(0));
        frames(&mut runtime, 3);
        runtime
    }

    fn frames(runtime: &mut Runtime<State>, count: usize) {
        for _ in 0..count {
            runtime.frame(FRAME);
        }
    }

    fn folders() -> (tempfile::TempDir, tempfile::TempDir) {
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
    }

    #[test]
    fn a_new_sheet_slides_in_and_takes_typing_at_once() {
        let (root, store) = folders();
        let mut runtime = opened(root.path(), store.path());
        runtime.update(|s, tx| s.create_note(tx));
        frames(&mut runtime, 4);
        let id = runtime.state.notes[0].id;
        let sheet = format!("page-sheet-{id}");
        let top = runtime.presented(&sheet).unwrap().0[1];
        assert!(top > 60.0, "still on its way: {top}");
        assert!(runtime.presented("paper-under").is_some());
        runtime.key(rune::KeyEvent { key: rune::Key::Text("Hello".into()), mods: rune::Mods::NONE });
        frames(&mut runtime, 1);
        assert_eq!(runtime.state.notes[0].title.text, "Hello");
        frames(&mut runtime, 50);
        assert!(!runtime.state.paper_motion.is_playing());
        assert!(runtime.presented(&sheet).unwrap().0[1].abs() < 0.5);
        assert!(runtime.presented("paper-under").is_none() && runtime.presented("paper-over").is_none());
        assert_eq!(runtime.state.notes[0].title.text, "Hello");
    }

    #[test]
    fn a_deleted_page_crumples_over_the_next_one_and_is_gone() {
        let (root, store) = folders();
        let mut runtime = opened(root.path(), store.path());
        runtime.update(|s, _tx| assert!(s.trash_active()));
        frames(&mut runtime, 6);
        assert!(runtime.presented("paper-crumple").is_some());
        // The next page is already there to write on.
        let id = runtime.state.notes[0].id;
        let body = runtime.presented(&format!("body-{id}")).unwrap().0;
        let (x, y) = (body[0] + 20.0, body[1] + 12.0);
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        frames(&mut runtime, 1);
        runtime.pointer_up(x, y);
        frames(&mut runtime, 1);
        assert!(runtime.state.notes[0].body.focused);
        frames(&mut runtime, 60);
        assert!(!runtime.state.paper_motion.is_playing());
        assert!(runtime.presented("paper-crumple").is_none());
        // The last note leaves Home behind it.
        runtime.update(|s, _tx| assert!(s.trash_active()));
        frames(&mut runtime, 6);
        assert_eq!(runtime.state.screen, Screen::Home);
        assert!(runtime.presented("paper-crumple").is_some());
        frames(&mut runtime, 60);
        assert!(!runtime.state.paper_motion.is_playing());
    }

    #[test]
    fn an_empty_page_goes_back_onto_the_pad() {
        let (root, store) = folders();
        let mut runtime = opened(root.path(), store.path());
        runtime.update(|s, tx| s.create_note(tx));
        frames(&mut runtime, 50);
        runtime.update(|s, _tx| {
            s.notes[0].title = TextEdit::new("");
            assert!(s.trash_active());
        });
        frames(&mut runtime, 6);
        assert!(runtime.presented("paper-back").is_some());
        assert!(runtime.presented("paper-crumple").is_none());
        frames(&mut runtime, 40);
        assert!(!runtime.state.paper_motion.is_playing());
    }

    #[test]
    fn nothing_plays_for_other_notes_when_switching_or_under_reduce_motion() {
        let (root, store) = folders();
        let mut runtime = opened(root.path(), store.path());
        runtime.update(|s, _tx| s.open_note(1));
        assert!(!runtime.state.paper_motion.is_playing());
        let other = usize::from(runtime.state.active == 0);
        // Going to another note ends what is playing.
        runtime.update(|s, tx| s.create_note(tx));
        frames(&mut runtime, 3);
        assert!(runtime.state.paper_motion.is_playing());
        runtime.update(move |s, _tx| s.open_note(other + 1));
        frames(&mut runtime, 2);
        assert!(!runtime.state.paper_motion.is_playing());
        let open = runtime.state.active;
        runtime.update(move |s, _tx| assert!(s.trash_note((open + 1) % 3)));
        assert!(!runtime.state.paper_motion.is_playing());
        runtime.state.paper_motion.look(820.0, true);
        runtime.state.play_new_sheet(0, Under::Home);
        assert!(!runtime.state.paper_motion.is_playing());
    }

    #[test]
    fn a_copy_holds_only_what_the_page_can_show() {
        let long = "A line of writing.\n".repeat(20_000);
        assert!(visible_part(&long, 900.0, 820.0, 27.0).len() < 3_000);
        assert_eq!(visible_part("Short\n\nnote", 0.0, 820.0, 27.0), "Short\n\nnote");
        assert_eq!(visible_part("", 0.0, 820.0, 27.0), "");
    }
}
