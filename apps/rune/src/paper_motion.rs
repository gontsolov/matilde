//! Paper that moves the way paper does: a new note is a sheet laid down from the side, a note
//! moved to Trash is crumpled and tossed, and an empty one is slid away again.
//!
//! Only creating and deleting move paper; switching notes never does. The page you are on is always
//! the real one and takes typing and clicks at once: what is on its way out is a lifeless copy.
//! Under Reduce Motion nothing here plays.

use std::cell::Cell;
use std::sync::LazyLock;

use rune::{Curve, Cx, El, ElementShader, Live, ShaderPending, ShaderSpec, ShaderUniforms, TextEdit, Tx, WakeKey, col, el, row, text, text_input};

use crate::markdown::style_markdown_with;
use crate::model::{Note, Screen, State};
use crate::shaders;
use crate::theme::{Paper, serif};

const WAKE: WakeKey = WakeKey::new(27);

const NEW_SECONDS: f64 = 0.57;
const CRUMPLE_SECONDS: f64 = 0.68;
const BACK_SECONDS: f64 = 0.37;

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
    /// Drawn at its first position, so it can start to move.
    seen: Cell<bool>,
}

pub struct PaperMotion {
    playing: Option<Playing>,
    /// How far along the sheet, or the crumple, is.
    lay: Live<f32>,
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
            lay: Live::new(0.0),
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
        self.playing = Some(Playing { kind, over, started: None, seen: Cell::new(false) });
    }

    /// Everything flat and still.
    fn rest(&mut self) {
        self.playing = None;
        self.lay.snap(0.0);
        self.crumple.snap(0.0);
    }

    /// Whether motion is unwanted.
    pub fn is_still(&self) -> bool {
        self.still.get()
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
                Kind::Crumple { .. } => motion.crumple.set(1.0),
                Kind::New { .. } | Kind::Back { .. } => motion.lay.set(1.0),
            };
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
    tx.wake_at_key(WAKE, started + length);
    false
}

/// The open page as a sheet of paper that can be laid down. It is the same element at rest, and
/// stands where it will lie from the start: only its picture moves.
pub fn sheet(s: &State, note: usize, content: El, p: Paper, dark: bool) -> El {
    let sheet = el().key(format!("page-sheet-{note}")).w_full().h_full().absolute(0.0, 0.0).child(content);
    if s.paper_motion.sheet_moves(note) {
        sheet.fill(p.bg).shader(laid(&s.paper_motion.lay, dark, false, NEW_SECONDS))
    } else {
        sheet
    }
}

/// A sheet on its way down onto the page, or the same way back.
pub fn laid(progress: &Live<f32>, dark: bool, back: bool, seconds: f64) -> ElementShader {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(LAY_WGSL));
    ElementShader::new((*SPEC).clone()).uniforms(
        ShaderUniforms::new()
            .live_f32(progress.smooth_with(Curve::linear(seconds as f32)))
            .f32(if dark { 1.0 } else { 0.0 })
            .f32(if back { 1.0 } else { 0.0 }),
    )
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

/// Over the page: what has just been deleted, on its way out.
pub fn over(s: &State, cx: &Cx<State>, p: Paper, dark: bool) -> Option<El> {
    let playing = s.paper_motion.playing.as_ref()?;
    let layer = el().key("paper-over").w_full().h_full().absolute(0.0, 0.0).inert().instant_entrances().clip_y();
    Some(match &playing.kind {
        Kind::New { .. } => return None,
        Kind::Back { page, column } => layer.child(
            el().key("paper-back")
                .w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .fill(p.bg)
                .shader(laid(&s.paper_motion.lay, dark, true, BACK_SECONDS))
                .child(still_page(s, cx, page, 0.0, *column, p)),
        ),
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

fn crumpled(progress: &Live<f32>, dark: bool) -> ElementShader {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| {
        ShaderSpec::new(format!("{POSE_WGSL}{PAPER_BALL_WGSL}{CRUMPLE_WGSL}"))
    });
    ElementShader::new((*SPEC).clone()).uniforms(
        ShaderUniforms::new()
            .live_f32(progress.smooth_with(Curve::linear(CRUMPLE_SECONDS as f32)))
            .f32(if dark { 1.0 } else { 0.0 }),
    )
}

pub const UNFOLD_SECONDS: f64 = 2.0;

pub static UNFOLD: LazyLock<ShaderSpec> = LazyLock::new(|| {
    ShaderSpec::new(format!(
        "const SECONDS: f32 = {UNFOLD_SECONDS:?};\n{POSE_WGSL}{PAPER_BALL_WGSL}{UNFOLD_WGSL}"
    ))
});

/// The crumple the other way round: a ball drops in and opens into the page.
pub fn unfolded(progress: &Live<f32>, dark: bool) -> ElementShader {
    ElementShader::new((*UNFOLD).clone()).pending(ShaderPending::Hidden).uniforms(
        ShaderUniforms::new()
            .live_f32(progress.smooth_with(Curve::linear(UNFOLD_SECONDS as f32)))
            .f32(if dark { 1.0 } else { 0.0 }),
    )
}

/// Unseen points drawn with both papers, so they are ready before the first note is made or deleted.
pub fn ready() -> El {
    static GONE: LazyLock<Live<f32>> = LazyLock::new(|| Live::new(1.0));
    let point = |key: &str, shader| el().key(key.to_string()).size(1.0, 1.0).absolute(0.0, 0.0).inert().shader(shader);
    el().size(1.0, 1.0)
        .absolute(0.0, 0.0)
        .inert()
        .child(point("paper-ready-crumple", crumpled(&GONE, false)))
        .child(point("paper-ready-lay", laid(&GONE, false, true, BACK_SECONDS)))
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
    let column = match place {
        Some(place) => col().w(place.width).pt(place.y).absolute(place.x, 0.0),
        None => col().w_full().max_w(640.0).shrink().pt(54.0),
    };
    let column = column
        .gap(14.0)
        .child(text(title).font(serif(s.prefs.title_size(), 600.0, s.prefs.title_leading())).color(title_ink).w_full().wrap())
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

/// The sheet comes in from the lower right, turned a little and held above the page, and is laid
/// down: its near corner touches last. It is a bent surface with a height at every point; that
/// height decides how large it looks, how the light falls on it and where its shadow lies, so the
/// shadow draws in under the paper as it lands.
const LAY_WGSL: &str = r#"
const EYE: f32 = 1500.0;

fn spin(p: vec2<f32>, a: f32) -> vec2<f32> {
    return vec2<f32>(cos(a) * p.x - sin(a) * p.y, sin(a) * p.x + cos(a) * p.y);
}

fn arrive(t: f32, from_t: f32, to_t: f32, power: f32) -> f32 {
    return pow(1.0 - clamp((t - from_t) / (to_t - from_t), 0.0, 1.0), power);
}

// How far above the page the sheet is at p, measured from its middle.
fn height(p: vec2<f32>, half: vec2<f32>, t: f32) -> f32 {
    let q = clamp(p / half, vec2<f32>(-1.0), vec2<f32>(1.0));
    // 0 at the far corner, 1 at the near one.
    let u = clamp(0.5 + 0.5 * (q.x * 0.42 + q.y * 0.58), 0.0, 1.0);
    let held = 40.0 * arrive(t, 0.0, 0.9, 1.5);
    let front = 150.0 * pow(1.0 - u, 3.0) * arrive(t, 0.0, 0.9, 1.3);
    let corner = 150.0 * u * u * u * arrive(t, 0.12, 1.0, 2.2);
    let air = 13.0 * (1.0 + sin(6.2 * u - 7.0 * t)) * arrive(t, 0.0, 0.92, 1.6);
    return held + front + corner + air;
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    var t = clamp(rune_param(0u), 0.0, 1.0);
    let dark = rune_param(1u);
    if (rune_param(2u) > 0.5) { t = 1.0 - t; }
    if (t >= 1.0) { return rune_sample(in.uv); }
    if (t <= 0.0) { return vec4<f32>(0.0); }
    let size = u_rune.size;
    let half = size * 0.5;
    let away = arrive(t, 0.0, 0.88, 3.0);
    let turned = 0.17 * arrive(t, 0.0, 0.94, 2.3);
    // An arm swings: it comes up first and across a little later.
    let off = vec2<f32>(size.x * 0.24 * arrive(t, 0.0, 0.94, 2.3), (size.y + size.x * 0.09 + 90.0) * away);
    let at = in.uv * size - half;

    var p = spin(at - off, -turned);
    var z = 0.0;
    for (var i = 0; i < 5; i++) {
        z = height(p, half, t);
        p = spin(at * (1.0 - z / EYE) - off, -turned);
    }

    // The desk under this point: which part of the sheet stands between it and the light.
    // It comes from the upper right, so the shadow falls on the side the sheet has yet to cover.
    let sun = vec2<f32>(0.66, -0.36);
    var g = spin(at - off, -turned);
    var above = 0.0;
    for (var i = 0; i < 5; i++) {
        above = height(g, half, t);
        g = spin(at + sun * above * 0.62 - off, -turned);
    }
    let out = abs(g) - half;
    let beyond = length(max(out, vec2<f32>(0.0))) + min(max(out.x, out.y), 0.0);
    let soft = 3.0 + above * 0.55;
    let near = 1.0 - smoothstep(-soft, soft, beyond);
    // The higher the paper, the fainter its shadow; it is gone once the paper lies flat.
    let shade = near * mix(0.27, 0.6, dark) * smoothstep(0.0, 16.0, above) / (1.0 + above * 0.0045);

    let edge = half - abs(p);
    let inside = min(edge.x, edge.y);
    if (inside < -1.0) { return vec4<f32>(0.0, 0.0, 0.0, shade); }

    let uv = clamp((p + half) / size, vec2<f32>(0.0005), vec2<f32>(0.9995));
    var c = rune_sample_srgb(uv).rgb;
    let step = 6.0;
    let slope = spin(vec2<f32>(
        height(p + vec2<f32>(step, 0.0), half, t) - height(p - vec2<f32>(step, 0.0), half, t),
        height(p + vec2<f32>(0.0, step), half, t) - height(p - vec2<f32>(0.0, step), half, t),
    ) / (2.0 * step), turned);
    // Paper leaning away from the light darkens; paper leaning towards it warms a little.
    let light = -dot(slope, sun);
    c *= 1.0 + clamp(light, -0.4, 0.4) * mix(0.6, 0.9, dark);
    c += vec3<f32>(1.0, 0.98, 0.93) * max(light, 0.0) * mix(0.05, 0.12, dark);
    // The cut edge catches the light while it is off the page.
    let rim = (1.0 - smoothstep(0.0, 1.6, inside)) * smoothstep(0.0, 14.0, z);
    c = mix(c, mix(vec3<f32>(0.80, 0.78, 0.73), vec3<f32>(0.34, 0.34, 0.32), dark), rim * 0.6);

    let alpha = clamp(inside + 0.5, 0.0, 1.0);
    let lit = rune_from_srgb(vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0)).rgb;
    return vec4<f32>(lit * alpha, alpha + shade * (1.0 - alpha));
}
"#;

/// The page creases into facets, draws together into a ball and drops out of the window. Each
/// facet shows its own part of the page, so the writing breaks along the folds.
const PAPER_BALL_WGSL: &str = r#"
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
    if (t == GONE) { return vec4<f32>(0.0); }
    if (t == FLAT) { return rune_sample(in.uv); }
    let size = u_rune.size;
    let page = size * 0.5;
    let stand = pose(t, page);
    let crease = stand.crease;
    let gather = stand.gather;
    let half = stand.half;
    let turned = stand.turned;
    let round = smoothstep(0.25, 0.95, gather);
    // Paper coming into the window from above does not show the window's edge.
    let veil = mix(1.0, smoothstep(0.0, 90.0, in.uv.y * size.y), stand.veil);

    let at = in.uv * size - stand.centre;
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

    let reach = spin(at - vec2<f32>(0.0, mix(6.0, 14.0, gather) + stand.lift * 0.5), -turned);
    let corner = mix(26.0, BALL, round);
    let gap = abs(reach) - half + vec2<f32>(corner + 8.0);
    let beyond = length(max(gap, vec2<f32>(0.0))) + min(max(gap.x, gap.y), 0.0) - corner;
    let shadow = (1.0 - smoothstep(-14.0 - stand.lift * 0.2, 26.0 + stand.lift * 0.4, beyond)) * mix(0.11, 0.35, dark) * crease
        / (1.0 + stand.lift * 0.02);
    if (inside < -1.0) { return vec4<f32>(0.0, 0.0, 0.0, shadow * veil); }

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
    return vec4<f32>(lit * alpha, alpha + shadow * (1.0 - alpha)) * veil;
}
"#;

/// How the sheet stands at a moment: how creased and gathered it is, where, how large, how far it
/// has turned, how high it is above what lies under it, and whether it is coming in from above.
const POSE_WGSL: &str = r#"
struct Pose {
    crease: f32, gather: f32, centre: vec2<f32>, half: vec2<f32>, turned: f32, lift: f32, veil: f32,
}
"#;

/// A page gathers into a ball and is tossed away.
const CRUMPLE_WGSL: &str = r#"
const FLAT: f32 = 0.0;
const GONE: f32 = 1.0;

fn pose(t: f32, page: vec2<f32>) -> Pose {
    let gather = smoothstep(0.05, 0.62, t);
    let fall = max(t - 0.56, 0.0) / 0.44;
    let drop = fall * fall * (page.y + BALL + 120.0) - 46.0 * fall;
    return Pose(
        smoothstep(0.0, 0.26, t), gather, page + vec2<f32>(34.0 * fall, drop),
        mix(page, vec2<f32>(BALL), gather), 0.16 * gather + 1.1 * fall, 0.0, 0.0,
    );
}
"#;

/// A ball drops in from above, lands with one small hop, and opens into the page.
const UNFOLD_WGSL: &str = r#"
const GONE: f32 = 0.0;
const FLAT: f32 = 1.0;

fn pose(t: f32, page: vec2<f32>) -> Pose {
    let s = t * SECONDS;
    let fall = clamp(s / 0.52, 0.0, 1.0);
    let hop = clamp((s - 0.52) / 0.24, 0.0, 1.0);
    let height = (1.0 - fall * fall) * (page.y + BALL + 60.0) + 15.0 * 4.0 * hop * (1.0 - hop);
    // It gives a little as it touches down.
    let hit = max(s - 0.52, 0.0);
    let squash = 0.16 * exp(-hit * 13.0) * smoothstep(0.0, 0.03, hit);
    let open = clamp((s - 0.86) / 1.0, 0.0, 1.0);
    let gather = 1.0 - open * open * open * (open * (open * 6.0 - 15.0) + 10.0);
    let ball = vec2<f32>(BALL) * vec2<f32>(1.0 + 0.7 * squash, 1.0 - squash);
    return Pose(
        1.0 - smoothstep(1.35, SECONDS - 0.02, s), gather,
        page + vec2<f32>(-26.0 * (1.0 - fall), -height + BALL * squash * gather),
        mix(page, ball, gather), (0.24 - 1.5 * (1.0 - fall) + 0.12 * hop) * gather,
        min(height, 90.0), 1.0 - step(0.8, s),
    );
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
    fn a_new_sheet_is_laid_down_and_takes_typing_at_once() {
        let (root, store) = folders();
        let mut runtime = opened(root.path(), store.path());
        runtime.update(|s, tx| s.create_note(tx));
        frames(&mut runtime, 4);
        let id = runtime.state.notes[0].id;
        let sheet = format!("page-sheet-{id}");
        assert!(runtime.state.paper_motion.sheet_moves(id), "still on its way");
        assert!(runtime.presented(&sheet).unwrap().0[1].abs() < 0.5, "clicks land where it will lie");
        assert!(runtime.presented("paper-under").is_some());
        runtime.key(rune::KeyEvent { key: rune::Key::Text("Hello".into()), mods: rune::Mods::NONE });
        frames(&mut runtime, 1);
        assert_eq!(runtime.state.notes[0].title.text, "Hello");
        frames(&mut runtime, 70);
        assert!(!runtime.state.paper_motion.is_playing());
        assert!(runtime.presented(&sheet).unwrap().0[1].abs() < 0.5);
        assert!(runtime.presented("paper-under").is_none() && runtime.presented("paper-over").is_none());
        assert_eq!(runtime.state.notes[0].title.text, "Hello");
    }

    #[test]
    fn a_new_sheet_covers_the_cards_on_home() {
        let (root, store) = folders();
        let mut runtime = opened(root.path(), store.path());
        runtime.update(|s, _tx| s.screen = Screen::Home);
        frames(&mut runtime, 60);
        let card = format!("card-{}", runtime.state.notes[0].id);
        let lies = runtime.presented(&card).unwrap();
        runtime.update(|s, tx| s.create_note(tx));
        frames(&mut runtime, 4);
        // Home is beneath the sheet, whole and where it was.
        assert_eq!(runtime.presented(&card).unwrap(), lies);
        frames(&mut runtime, 70);
        assert!(runtime.presented(&card).is_none());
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
    fn an_empty_page_is_slid_away() {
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

    /// Metal refuses a value named after the function it comes from; the other systems allow it.
    #[test]
    fn no_shader_value_is_named_after_its_function() {
        for source in [
            include_str!("paper_motion.rs"),
            include_str!("first_page.rs"),
            include_str!("finished.rs"),
            include_str!("shaders.rs"),
            include_str!("ink.rs"),
        ] {
            for shader in source.split("_WGSL: &str = r#\"").skip(1).filter_map(|rest| rest.split("\"#;").next()) {
                for line in shader.lines() {
                    let Some((name, value)) = line.trim().strip_prefix("let ").and_then(|l| l.split_once(" = ")) else {
                        continue;
                    };
                    let calls_itself = value
                        .match_indices(&format!("{name}("))
                        .any(|(at, _)| !value[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
                    assert!(!calls_itself, "{line}");
                }
            }
        }
    }

    #[test]
    fn a_copy_holds_only_what_the_page_can_show() {
        let long = "A line of writing.\n".repeat(20_000);
        assert!(visible_part(&long, 900.0, 820.0, 27.0).len() < 3_000);
        assert_eq!(visible_part("Short\n\nnote", 0.0, 820.0, 27.0), "Short\n\nnote");
        assert_eq!(visible_part("", 0.0, 820.0, 27.0), "");
    }
}
