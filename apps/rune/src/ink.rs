//! The pictures in the sync and feedback dialogs, in one hand.
//!
//! Sync: a handwritten note leaves the sheet on the left as ink specks,
//! crosses unreadable, and is written again on both sheets: the same note in two places. Once
//! sync is on, a wax seal presses onto the copy that arrived.
//!
//! The ink follows the dialog (how much of the email and the code is typed). While sync is on and
//! working, a little ink keeps crossing to the other sheet and back.
//!
//! Feedback: a letter fills with handwriting as the message is typed. Sending it slides the letter
//! into its envelope, folds the flap down and seals it.
//!
//! One element shader draws each picture. Only the working sync picture has a clock; the rest
//! never moves or redraws while nobody does anything. Reduce Motion lands every change at once
//! and keeps the sync picture still.

use std::sync::LazyLock;

use rune::{Anim, AnimExt, Color, Curve, Easing, El, ElementShader, Live, ShaderSpec, ShaderUniforms, Tx, el};

use crate::sync::ui::SyncStage;
use crate::theme::Paper;

/// Height of the picture above the dialog title.
pub const INK_HEIGHT: f32 = 104.0;
/// Light over the seal while the pointer is elsewhere, from the picture's top-left corner.
const RESTING_LIGHT: [f32; 2] = [250.0, -20.0];
/// Typed characters after which an address has let go of all its ink.
const FULL_EMAIL: f32 = 18.0;

/// Where the ink is, kept across the dialog's steps so each change continues the last one.
pub struct SyncInk {
    /// 0: written on the left sheet. 0.5: all in the air. 1: written on both sheets.
    flow: Live<f32>,
    /// 0: no seal. 1: pressed.
    seal: Live<f32>,
    light: Live<[f32; 2]>,
    /// How much ink goes back and forth between the sheets. 0: none.
    exchange: Live<f32>,
}

/// Ink on its way between the sheets while everything is up to date, and during a sync.
const CALM: f32 = 0.7;
const LIVELY: f32 = 1.0;

/// What keeps moving in the picture: nothing until sync is on, and nothing while it has a problem.
pub fn exchange_target(stage: SyncStage, busy: bool, failed: bool, still: bool) -> f32 {
    match stage {
        SyncStage::Status if !failed && !still => if busy { LIVELY } else { CALM },
        _ => 0.0,
    }
}

impl Default for SyncInk {
    fn default() -> Self {
        Self {
            flow: Live::new(0.0),
            seal: Live::new(0.0),
            light: Live::new(RESTING_LIGHT),
            exchange: Live::new(0.0),
        }
    }
}

/// Where the ink and the seal belong for a step of the dialog.
pub fn ink_targets(stage: SyncStage, email_chars: usize, digits: usize) -> (f32, f32) {
    match stage {
        SyncStage::Closed | SyncStage::Email => (0.46 * (email_chars as f32 / FULL_EMAIL).min(1.0), 0.0),
        SyncStage::Code => (0.5 + 0.5 * (digits.min(6) as f32 / 6.0), 0.0),
        SyncStage::KeyShow | SyncStage::KeyEnter => (1.0, 0.0),
        SyncStage::Status => (1.0, 1.0),
    }
}

impl SyncInk {
    /// The picture for the current step. Setting a value that is already there does nothing.
    pub fn view(&self, targets: (f32, f32), exchange: f32, p: Paper, dark: bool) -> El {
        self.flow.set(targets.0);
        self.seal.set(targets.1);
        self.exchange.set(exchange);
        let (sheet, wax) = sheet_and_wax(dark);
        let uniforms = ShaderUniforms::new()
            .live_f32(self.flow.smooth_with(Curve::tween(0.9, Easing::EASE_OUT)))
            // The seal comes down after the last of the ink has settled.
            .live_f32(self.seal.smooth_with(Anim::new(Curve::tween(0.42, Easing::EASE_OUT)).delay(0.35)))
            .live_vec2(self.light.smooth_with(Curve::tween(0.18, Easing::EASE_OUT)))
            .vec4(srgb(p.ink))
            .vec4(srgb(sheet))
            .vec4(srgb(wax))
            .f32(if dark { 1.0 } else { 0.0 })
            .live_f32(self.exchange.smooth_with(Curve::tween(1.4, Easing::EASE_IN_OUT)));
        let moving = self.light.clone();
        let leaving = self.light.clone();
        el().key("sync-ink")
            .w_full()
            .h(INK_HEIGHT)
            .fill(p.card)
            .shader(ElementShader::new(spec().clone()).uniforms(uniforms).clock(exchange > 0.0))
            .on_pointer_move_any(move |at, tx: &mut Tx| {
                moving.set([at.x, at.y]);
                tx.live_only();
            })
            .on_hover_change_any(move |inside, tx: &mut Tx| {
                if !inside {
                    leaving.set(RESTING_LIGHT);
                }
                tx.live_only();
            })
    }
}

pub(crate) fn srgb(color: Color) -> [f32; 4] {
    let gamma = |v: f32| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    [gamma(color.r), gamma(color.g), gamma(color.b), color.a]
}

fn spec() -> &'static ShaderSpec {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(sync_wgsl()));
    &SPEC
}

/// The feedback picture.
pub struct LetterInk {
    /// How much of the letter is written, 0 to 1.
    written: Live<f32>,
    /// 0: open on the desk. 1: in its envelope, folded and sealed.
    sealed: Live<f32>,
}

impl Default for LetterInk {
    fn default() -> Self {
        Self { written: Live::new(0.0), sealed: Live::new(0.0) }
    }
}

/// How long the letter takes to be sealed.
pub const SEALING_SECONDS: f64 = 1.25;
/// Typed characters after which the letter is full.
const FULL_LETTER: f32 = 120.0;

pub fn letter_written(characters: usize) -> f32 {
    (characters as f32 / FULL_LETTER).min(1.0)
}

impl LetterInk {
    pub fn view(&self, characters: usize, sending: bool, p: Paper, dark: bool) -> El {
        static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(letter_wgsl()));
        self.written.set(letter_written(characters));
        self.sealed.set(if sending { 1.0 } else { 0.0 });
        let (sheet, wax) = sheet_and_wax(dark);
        let sealing = Curve::linear(SEALING_SECONDS as f32);
        let uniforms = ShaderUniforms::new()
            .live_f32(self.written.smooth_with(Curve::tween(0.5, Easing::EASE_OUT)))
            .live_f32(self.sealed.smooth_with(sealing))
            .vec2([0.0, 0.0])
            .vec4(srgb(p.ink))
            .vec4(srgb(sheet))
            .vec4(srgb(wax))
            .f32(if dark { 1.0 } else { 0.0 });
        el().key("letter-ink")
            .w_full()
            .h(INK_HEIGHT)
            .fill(p.card)
            .shader(ElementShader::new((*SPEC).clone()).uniforms(uniforms))
    }
}

fn sheet_and_wax(dark: bool) -> (Color, Color) {
    if dark {
        (Color::srgb_u8(54, 54, 53), Color::srgb_u8(158, 58, 46))
    } else {
        (Color::srgb_u8(248, 244, 234), Color::srgb_u8(156, 50, 40))
    }
}

pub fn sync_wgsl() -> String {
    format!("{HAND_WGSL}{SYNC_WGSL}")
}

pub fn letter_wgsl() -> String {
    format!("{HAND_WGSL}{LETTER_WGSL}")
}

/// Paper, handwriting and wax, shared by both pictures. Lengths are logical points.
const HAND_WGSL: &str = r#"
const SHEET: vec2<f32> = vec2<f32>(57.0, 40.0);
const TILT: f32 = 0.055;
const LINES: i32 = 4;

fn hash1(n: f32) -> f32 {
    return fract(sin(n * 127.1 + 11.7) * 4375.5453);
}

fn hash2(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    q += dot(q, q.yzx + vec3<f32>(33.33));
    return fract((q.x + q.y) * q.z);
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash2(i), hash2(i + vec2<f32>(1.0, 0.0)), u.x),
        mix(hash2(i + vec2<f32>(0.0, 1.0)), hash2(i + vec2<f32>(1.0, 1.0)), u.x),
        u.y,
    );
}

fn turn(p: vec2<f32>, a: f32) -> vec2<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec2<f32>(c * p.x - s * p.y, s * p.x + c * p.y);
}

fn over(under: vec4<f32>, color: vec3<f32>, alpha: f32) -> vec4<f32> {
    let a = clamp(alpha, 0.0, 1.0);
    return vec4<f32>(mix(under.rgb, color, a), under.a);
}

fn line_length(k: i32) -> f32 {
    if (k == 0) { return 44.0; }
    if (k == 1) { return 88.0; }
    if (k == 2) { return 82.0; }
    return 58.0;
}

// A pen looping along line k; t runs 0..1.
fn pen(k: i32, t: f32) -> vec2<f32> {
    let len = line_length(k);
    let turns = len / 5.4;
    let a = t * turns * 6.28318;
    let beat = floor(t * turns);
    let tall = mix(1.5, 4.0, pow(hash1(beat + f32(k) * 31.0), 1.8));
    let swing = mix(0.9, 2.2, hash1(beat + f32(k) * 17.0 + 5.0));
    return vec2<f32>(
        -44.0 + t * len + swing * sin(a) - 0.25 * tall * cos(a),
        -23.0 + f32(k) * 15.0 - tall * cos(a) * 0.9 + sin(t * 5.0 + f32(k)) * 0.8,
    );
}

fn word_gap(k: i32, t: f32) -> bool {
    let beat = floor(t * line_length(k) / 5.4);
    let place = (beat + f32(k) * 2.0) % 5.0;
    return place > 3.5 && t > 0.05;
}

// When the ink at t on line k lets go of the first sheet, and when it lands again.
fn leaves(k: i32, t: f32) -> f32 {
    return 0.03 + 0.24 * t + 0.045 * f32(k);
}
fn lands(k: i32, t: f32) -> f32 {
    return 0.57 + 0.24 * t + 0.045 * f32(k);
}

const LEAVING: i32 = 0;
const LANDING: i32 = 1;
const TYPED: i32 = 2;

// Ink coverage of the handwriting at local point q: dissolving, landing all over at once, or
// written line after line.
fn writing(q: vec2<f32>, flow: f32, how: i32) -> f32 {
    var ink = 0.0;
    let crumble = (noise(q * 1.1 + vec2<f32>(9.0, 4.0)) - 0.5) * 0.07;
    for (var k = 0; k < LINES; k++) {
        if (abs(q.y + 23.0 - f32(k) * 15.0) > 7.0) { continue; }
        let len = line_length(k);
        let near = (q.x + 44.0) / len;
        let count = i32(len / 5.4 * 11.0);
        let first = max(0, i32((near - 5.0 / len) * f32(count)));
        let last = min(count, i32((near + 5.0 / len) * f32(count)) + 1);
        for (var i = first; i < last; i++) {
            let t0 = f32(i) / f32(count);
            let t1 = f32(i + 1) / f32(count);
            if (word_gap(k, t0) || word_gap(k, t1)) { continue; }
            var here = 0.0;
            if (how == TYPED) {
                here = smoothstep(0.0, 0.03, flow * 1.04 - (f32(k) + t0) / f32(LINES));
            } else if (how == LANDING) {
                here = smoothstep(-0.02, 0.04, flow - lands(k, t0) + crumble);
            } else {
                here = 1.0 - smoothstep(-0.02, 0.04, flow - leaves(k, t0) + crumble);
            }
            if (here <= 0.0) { continue; }
            let a = pen(k, t0);
            let b = pen(k, t1);
            let ab = b - a;
            let h = clamp(dot(q - a, ab) / max(dot(ab, ab), 0.0001), 0.0, 1.0);
            let d = length(q - a - ab * h);
            // A nib: heavier on the way down.
            let down = clamp(ab.y / max(length(ab), 0.001), 0.0, 1.0);
            let half_width = 0.34 + 0.3 * down;
            ink = max(ink, here * (1.0 - smoothstep(half_width - 0.25, half_width + 0.35, d)));
        }
    }
    return ink;
}

fn sheet_box(q: vec2<f32>, size: vec2<f32>, radius: f32) -> f32 {
    let d = abs(q) - size + vec2<f32>(radius);
    return length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0) - radius;
}

fn draw_sheet(under: vec4<f32>, q: vec2<f32>, paper: vec3<f32>, ink: vec3<f32>, dark: f32) -> vec4<f32> {
    var c = under;
    let shade = sheet_box(q - vec2<f32>(0.0, 3.0), SHEET, 3.0);
    c = over(c, vec3<f32>(0.10, 0.08, 0.05), (1.0 - smoothstep(-6.0, 9.0, shade)) * mix(0.13, 0.42, dark));
    let d = sheet_box(q, SHEET, 2.5);
    let grain = (noise(q * 1.7) - 0.5) * 0.022 + (noise(q * vec2<f32>(0.12, 0.7)) - 0.5) * 0.016;
    c = over(c, paper + vec3<f32>(grain), 1.0 - smoothstep(-0.4, 0.4, d));
    c = over(c, ink, (1.0 - smoothstep(0.2, 0.8, abs(d))) * mix(0.13, 0.16, dark));
    return c;
}

fn stroke(q: vec2<f32>, a: vec2<f32>, b: vec2<f32>, w: f32) -> f32 {
    let ab = b - a;
    let h = clamp(dot(q - a, ab) / dot(ab, ab), 0.0, 1.0);
    return length(q - a - ab * h) - w;
}

// Height of the pressed wax: a poured rim, a flat face, and a raised M.
fn wax_edge(q: vec2<f32>) -> f32 {
    let a = atan2(q.y, q.x);
    let wobble = 1.0 + 0.045 * sin(a * 3.0 + 0.8) + 0.035 * sin(a * 5.0 + 2.1) + 0.02 * sin(a * 8.0);
    return length(q) - 19.0 * wobble;
}

fn wax_height(q: vec2<f32>) -> f32 {
    let rim = 1.0 - smoothstep(-5.0, 0.0, wax_edge(q));
    let r = length(q);
    var h = rim * 2.6 - 1.5 * (1.0 - smoothstep(12.0, 14.0, r));
    var m = stroke(q, vec2<f32>(-5.6, 5.2), vec2<f32>(-5.0, -5.2), 0.55);
    m = min(m, stroke(q, vec2<f32>(-5.0, -5.2), vec2<f32>(0.0, 4.4), 1.15));
    m = min(m, stroke(q, vec2<f32>(0.0, 4.4), vec2<f32>(5.0, -5.2), 0.55));
    m = min(m, stroke(q, vec2<f32>(5.0, -5.2), vec2<f32>(5.6, 5.2), 1.15));
    m = min(m, stroke(q, vec2<f32>(-7.2, 5.4), vec2<f32>(-4.0, 5.4), 0.4));
    m = min(m, stroke(q, vec2<f32>(3.6, 5.4), vec2<f32>(7.6, 5.4), 0.4));
    m = min(m, stroke(q, vec2<f32>(-6.8, -5.4), vec2<f32>(-4.6, -5.4), 0.4));
    m = min(m, stroke(q, vec2<f32>(4.6, -5.4), vec2<f32>(7.0, -5.4), 0.4));
    h += 1.1 * (1.0 - smoothstep(-0.5, 0.8, m));
    h += (noise(q * 0.5) - 0.5) * 0.35;
    return h;
}

// The seal at local point q, lit from `light`; `press` runs 0 (above the paper) to 1.
fn draw_seal(under: vec4<f32>, at: vec2<f32>, press: f32, scale: f32, light: vec2<f32>, wax: vec3<f32>) -> vec4<f32> {
    if (press <= 0.002) { return under; }
    let size = mix(1.55, 1.0, press) * scale;
    let q = turn(at, 0.12) / size;
    let shown = smoothstep(0.0, 0.45, press);
    let lift = mix(9.0, 1.6, press);
    let shadow = wax_edge(q - vec2<f32>(0.0, lift / size));
    var c = over(under, vec3<f32>(0.12, 0.05, 0.03), (1.0 - smoothstep(-3.0, mix(9.0, 3.5, press), shadow)) * shown * 0.34);
    let edge = wax_edge(q);
    if (edge < 1.0) {
        let e = 0.35;
        let hx = wax_height(q + vec2<f32>(e, 0.0)) - wax_height(q - vec2<f32>(e, 0.0));
        let hy = wax_height(q + vec2<f32>(0.0, e)) - wax_height(q - vec2<f32>(0.0, e));
        let normal = normalize(vec3<f32>(-turn(vec2<f32>(hx, hy), -0.12) / (2.0 * e), 1.25));
        let ray = normalize(vec3<f32>(light - at, 46.0));
        let diffuse = max(dot(normal, ray), 0.0);
        let glint = pow(max(dot(normal, normalize(ray + vec3<f32>(0.0, 0.0, 1.0))), 0.0), 42.0);
        let body = wax * (0.52 + 0.66 * diffuse) + vec3<f32>(1.0, 0.80, 0.70) * glint * 0.34;
        c = over(c, body, (1.0 - smoothstep(-0.5, 0.5, edge)) * shown);
    }
    return c;
}
"#;

/// Both sheets are drawn in their own turned coordinates.
const SYNC_WGSL: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let px = in.uv * u_rune.size;
    let flow = rune_param(0u);
    let seal = rune_param(1u);
    let light = vec2<f32>(rune_param(2u), rune_param(3u));
    let ink = vec3<f32>(rune_param(4u), rune_param(5u), rune_param(6u));
    let paper = vec3<f32>(rune_param(8u), rune_param(9u), rune_param(10u));
    let wax = vec3<f32>(rune_param(12u), rune_param(13u), rune_param(14u));
    let dark = rune_param(16u);
    let exchange = rune_param(17u);

    let mid_y = u_rune.size.y * 0.5 - 2.0;
    // Far enough in that the dialog's close button has its corner to itself.
    let inset = SHEET.x + 42.0;
    let left = vec2<f32>(inset, mid_y);
    let right = vec2<f32>(u_rune.size.x - inset, mid_y);

    var c = rune_sample_srgb(in.uv);
    let ql = turn(px - left, TILT);
    let qr = turn(px - right, -TILT);
    c = draw_sheet(c, ql, paper, ink, dark);
    c = draw_sheet(c, qr, paper, ink, dark);
    if (abs(ql.x) < SHEET.x && flow < 0.6) {
        c = over(c, ink, writing(ql, flow, LEAVING) * 0.88);
    }
    if (abs(ql.x) < SHEET.x && flow > 0.5) {
        c = over(c, ink, writing(ql, flow, LANDING) * 0.88);
    }
    if (abs(qr.x) < SHEET.x && flow > 0.5) {
        c = over(c, ink, writing(qr, flow, LANDING) * 0.88);
    }

    // The ink in the air.
    if (flow > 0.01 && flow < 0.99) {
        var specks = 0.0;
        for (var i = 0; i < 230; i++) {
            let n = f32(i);
            let k = i % LINES;
            let t = hash1(n * 1.37);
            let from_time = leaves(k, t);
            let to_time = lands(k, t);
            let s = (flow - from_time) / (to_time - from_time);
            if (s <= 0.0 || s >= 1.0) { continue; }
            let home = pen(k, t);
            let start = left + turn(home, -TILT);
            let end = right + turn(home, TILT);
            // Every third speck turns back, so the first sheet keeps its note.
            let glide = s * s * (3.0 - 2.0 * s);
            let e = select(glide, sin(s * 3.14159) * mix(0.3, 0.6, hash1(n + 4.4)), i % 3 == 0);
            let loose = sin(s * 3.14159);
            let a = hash1(n + 3.1) * 6.28318 + s * mix(-2.0, 2.0, hash1(n + 8.0));
            let reach = loose * mix(4.0, 34.0, hash1(n + 5.3));
            let at = mix(start, end, e) + vec2<f32>(cos(a) * reach * 1.3, sin(a) * reach * 0.85);
            let r = mix(0.55, mix(0.6, 1.75, pow(hash1(n + 2.2), 3.0)), loose);
            let d = length(px - at);
            if (d > r + 1.0) { continue; }
            let there = smoothstep(0.0, 0.08, s) * (1.0 - smoothstep(0.92, 1.0, s));
            specks = max(specks, (1.0 - smoothstep(r - 0.45, r + 0.45, d)) * there * mix(0.45, 0.9, hash1(n + 6.6)));
        }
        c = over(c, ink, specks);
    }

    // In sync: a loose ribbon of ink drifts over, rests, and drifts back below it.
    if (exchange > 0.01 && flow > 0.97) {
        let turns = u_rune.time / 3.8;
        let back = i32(floor(turns)) % 2 == 1;
        let phase = fract(turns) * 1.5;
        var specks = 0.0;
        for (var i = 0; i < 130; i++) {
            let n = f32(i) + 400.0;
            if (hash1(n + 7.7) > exchange) { continue; }
            let k = i % LINES;
            let t = hash1(n * 1.37);
            let s = phase - 0.24 * select(1.0 - t, t, back) - 0.05 * f32(k) - 0.1 * hash1(n + 1.9);
            if (s <= 0.0 || s >= 1.0) { continue; }
            let home = pen(k, t);
            let near = left + turn(home, -TILT);
            let far = right + turn(home, TILT);
            let glide = s * s * (3.0 - 2.0 * s);
            let loose = sin(s * 3.14159);
            let a = hash1(n + 3.1) * 6.28318 + s * mix(-1.6, 1.6, hash1(n + 8.0));
            let reach = loose * mix(2.0, 15.0, hash1(n + 5.3));
            var at = select(mix(near, far, glide), mix(far, near, glide), back);
            at.y += loose * select(-11.0, 11.0, back);
            at += vec2<f32>(cos(a) * reach * 1.4, sin(a) * reach * 0.7);
            let r = mix(0.5, mix(0.6, 1.5, pow(hash1(n + 2.2), 3.0)), loose);
            let d = length(px - at);
            if (d > r + 1.0) { continue; }
            let there = smoothstep(0.0, 0.14, s) * (1.0 - smoothstep(0.86, 1.0, s));
            specks = max(specks, (1.0 - smoothstep(r - 0.45, r + 0.45, d)) * there * mix(0.35, 0.8, hash1(n + 6.6)));
        }
        c = over(c, ink, specks * smoothstep(0.97, 1.0, flow));
    }

    // The seal, pressed into the corner of the letter that arrived.
    let center = right + turn(vec2<f32>(34.0, 22.0), TILT);
    c = draw_seal(c, px - center, seal, 1.0, light - center, wax);

    return rune_from_srgb(vec4<f32>(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), c.a));
}
"#;

/// The envelope is seen from the back, in coordinates around its middle.
const LETTER_WGSL: &str = r#"
const ENVELOPE: vec2<f32> = vec2<f32>(66.0, 31.0);
const LETTER: vec2<f32> = vec2<f32>(57.0, 40.0);
// How far the flap reaches down when it is closed.
const FLAP: f32 = 37.0;

fn grained(color: vec3<f32>, q: vec2<f32>) -> vec3<f32> {
    return color + vec3<f32>((noise(q * 1.7) - 0.5) * 0.022 + (noise(q * vec2<f32>(0.12, 0.7)) - 0.5) * 0.016);
}

// The flap, hinged on the top edge: signed distance for a tip `reach` below the hinge.
fn flap_edge(q: vec2<f32>, reach: f32) -> f32 {
    let along = abs(q.x) / ENVELOPE.x;
    let y = (q.y + ENVELOPE.y) * sign(reach);
    let slope = abs(reach) / ENVELOPE.x;
    // Rounded at the tip.
    let edge = abs(reach) * (1.0 - sqrt(along * along + 0.004) + 0.03);
    return max((y - edge) / sqrt(1.0 + slope * slope), -y);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let px = in.uv * u_rune.size;
    let written = rune_param(0u);
    let sealed = rune_param(1u);
    let ink = vec3<f32>(rune_param(4u), rune_param(5u), rune_param(6u));
    let paper = vec3<f32>(rune_param(8u), rune_param(9u), rune_param(10u));
    let wax = vec3<f32>(rune_param(12u), rune_param(13u), rune_param(14u));
    let dark = rune_param(16u);

    let slide = smoothstep(0.0, 0.42, sealed);
    let fold = smoothstep(0.36, 0.72, sealed);
    let press = smoothstep(0.70, 0.96, sealed);

    let q = turn(px - vec2<f32>(u_rune.size.x * 0.5, u_rune.size.y - ENVELOPE.y - 11.0), 0.03);
    let kraft = mix(paper, ink, mix(0.045, 0.07, dark));
    let inside = mix(paper, ink, mix(0.13, 0.03, dark));
    let line = mix(0.15, 0.2, dark);
    let shade = vec3<f32>(0.10, 0.08, 0.05);
    var c = rune_sample_srgb(in.uv);

    // The envelope's back and its open flap.
    let body = sheet_box(q, ENVELOPE, 3.0);
    let under = sheet_box(q - vec2<f32>(0.0, 3.0), ENVELOPE, 3.0);
    c = over(c, shade, (1.0 - smoothstep(-6.0, 9.0, under)) * mix(0.13, 0.42, dark));
    let reach = mix(-26.0, FLAP, fold);
    if (reach < -0.5) {
        let d = flap_edge(q, reach);
        c = over(c, grained(inside, q), 1.0 - smoothstep(-0.4, 0.4, d));
        c = over(c, ink, (1.0 - smoothstep(0.2, 0.8, abs(d))) * line);
    }
    c = over(c, grained(inside, q), 1.0 - smoothstep(-0.4, 0.4, body));

    // The letter, on its way in.
    let ql = turn(q - vec2<f32>(1.0, mix(-19.0, -4.0, slide)), mix(-0.035, 0.0, slide));
    if (q.y < ENVELOPE.y - 2.0) {
        let d = sheet_box(ql, LETTER * vec2<f32>(1.0, mix(1.0, 0.62, slide)), 2.5);
        c = over(c, shade, (1.0 - smoothstep(-3.0, 5.0, d)) * mix(0.08, 0.25, dark));
        c = over(c, grained(paper, ql), 1.0 - smoothstep(-0.4, 0.4, d));
        c = over(c, ink, (1.0 - smoothstep(0.2, 0.8, abs(d))) * mix(0.13, 0.16, dark));
        if (d < 0.0 && written > 0.0) {
            c = over(c, ink, writing(ql + vec2<f32>(0.0, 5.0), written, TYPED) * 0.88);
        }
    }

    // The pocket: a V where the side flaps meet, over the letter.
    let mouth = -ENVELOPE.y + 30.0 * (1.0 - sqrt(pow(q.x / ENVELOPE.x, 2.0) + 0.003) + 0.027);
    let pocket = max(body, (mouth - q.y) * 0.91);
    c = over(c, shade, (1.0 - smoothstep(-1.0, 4.0, pocket)) * step(body, 0.0) * mix(0.10, 0.25, dark));
    c = over(c, grained(kraft, q), 1.0 - smoothstep(-0.4, 0.4, pocket));
    c = over(c, ink, (1.0 - smoothstep(0.2, 0.8, abs(pocket))) * line);
    let seam = min(
        stroke(q, vec2<f32>(-ENVELOPE.x + 2.0, ENVELOPE.y - 2.0), vec2<f32>(-9.0, 4.0), 0.0),
        stroke(q, vec2<f32>(ENVELOPE.x - 2.0, ENVELOPE.y - 2.0), vec2<f32>(9.0, 4.0), 0.0),
    );
    c = over(c, ink, (1.0 - smoothstep(0.2, 0.9, seam)) * line * 0.7 * step(pocket, 0.0));

    // The flap comes down over it all.
    if (reach > 0.5) {
        let d = flap_edge(q, reach);
        c = over(c, shade, (1.0 - smoothstep(-1.0, 6.0, d)) * step(body, 0.0) * mix(0.13, 0.35, dark));
        c = over(c, grained(mix(kraft, paper, 0.35), q), 1.0 - smoothstep(-0.4, 0.4, d));
        c = over(c, ink, (1.0 - smoothstep(0.2, 0.8, abs(d))) * line);
    }
    c = draw_seal(c, q - vec2<f32>(0.0, FLAP - ENVELOPE.y - 3.0), press, 0.78, vec2<f32>(-30.0, -40.0), wax);

    return rune_from_srgb(vec4<f32>(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), c.a));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_follows_the_dialog_and_the_seal_waits_for_sync() {
        assert_eq!(ink_targets(SyncStage::Email, 0, 0), (0.0, 0.0));
        let (typing, _) = ink_targets(SyncStage::Email, 9, 0);
        let (typed, _) = ink_targets(SyncStage::Email, 60, 0);
        assert!(0.0 < typing && typing < typed && typed < 0.5);
        assert_eq!(ink_targets(SyncStage::Code, 60, 0), (0.5, 0.0));
        assert!(ink_targets(SyncStage::Code, 60, 3).0 > 0.5);
        assert_eq!(ink_targets(SyncStage::Code, 60, 6), (1.0, 0.0));
        assert_eq!(ink_targets(SyncStage::KeyShow, 60, 6), (1.0, 0.0));
        assert_eq!(ink_targets(SyncStage::Status, 0, 0), (1.0, 1.0));
    }

    #[test]
    fn ink_crosses_only_while_sync_is_on_and_well() {
        let calm = exchange_target(SyncStage::Status, false, false, false);
        assert!(calm > 0.0 && exchange_target(SyncStage::Status, true, false, false) > calm);
        assert_eq!(exchange_target(SyncStage::Status, false, true, false), 0.0);
        assert_eq!(exchange_target(SyncStage::Status, true, false, true), 0.0, "Reduce Motion");
        assert_eq!(exchange_target(SyncStage::Code, true, false, false), 0.0);
    }

    #[test]
    fn a_letter_fills_as_it_is_typed() {
        assert_eq!(letter_written(0), 0.0);
        assert!(letter_written(30) < letter_written(60));
        assert_eq!(letter_written(4000), 1.0);
    }
}
