//! The picture in the sync dialog: a handwritten note leaves the sheet on the left as ink specks,
//! crosses unreadable, and is written again on both sheets: the same note in two places. Once
//! sync is on, a wax seal presses onto the copy that arrived.
//!
//! One element shader draws all of it. It has no clock: the ink follows the dialog (how much of
//! the email and the code is typed), so nothing moves or redraws while nobody does anything.
//! Reduce Motion lands every change at once.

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
}

impl Default for SyncInk {
    fn default() -> Self {
        Self {
            flow: Live::new(0.0),
            seal: Live::new(0.0),
            light: Live::new(RESTING_LIGHT),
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
    pub fn view(&self, targets: (f32, f32), p: Paper, dark: bool) -> El {
        self.flow.set(targets.0);
        self.seal.set(targets.1);
        let sheet = if dark { Color::srgb_u8(54, 54, 53) } else { Color::srgb_u8(248, 244, 234) };
        let wax = if dark { Color::srgb_u8(158, 58, 46) } else { Color::srgb_u8(156, 50, 40) };
        let uniforms = ShaderUniforms::new()
            .live_f32(self.flow.smooth_with(Curve::tween(0.9, Easing::EASE_OUT)))
            // The seal comes down after the last of the ink has settled.
            .live_f32(self.seal.smooth_with(Anim::new(Curve::tween(0.42, Easing::EASE_OUT)).delay(0.35)))
            .live_vec2(self.light.smooth_with(Curve::tween(0.18, Easing::EASE_OUT)))
            .vec4(srgb(p.ink))
            .vec4(srgb(sheet))
            .vec4(srgb(wax))
            .f32(if dark { 1.0 } else { 0.0 });
        let moving = self.light.clone();
        let leaving = self.light.clone();
        el().key("sync-ink")
            .w_full()
            .h(INK_HEIGHT)
            .fill(p.card)
            .shader(ElementShader::new(spec().clone()).uniforms(uniforms))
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

fn srgb(color: Color) -> [f32; 4] {
    let gamma = |v: f32| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    [gamma(color.r), gamma(color.g), gamma(color.b), color.a]
}

fn spec() -> &'static ShaderSpec {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(SYNC_INK_WGSL));
    &SPEC
}

/// Lengths are logical points; both sheets are drawn in their own turned coordinates.
pub const SYNC_INK_WGSL: &str = r#"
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

// Ink coverage of the handwriting at local point q; landing writes instead of dissolving.
fn writing(q: vec2<f32>, flow: f32, landing: bool) -> f32 {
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
            if (landing) {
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

    let mid_y = u_rune.size.y * 0.5 - 2.0;
    let left = vec2<f32>(SHEET.x + 9.0, mid_y);
    let right = vec2<f32>(u_rune.size.x - SHEET.x - 9.0, mid_y);

    var c = rune_sample_srgb(in.uv);
    let ql = turn(px - left, TILT);
    let qr = turn(px - right, -TILT);
    c = draw_sheet(c, ql, paper, ink, dark);
    c = draw_sheet(c, qr, paper, ink, dark);
    if (abs(ql.x) < SHEET.x && flow < 0.6) {
        c = over(c, ink, writing(ql, flow, false) * 0.88);
    }
    if (abs(ql.x) < SHEET.x && flow > 0.5) {
        c = over(c, ink, writing(ql, flow, true) * 0.88);
    }
    if (abs(qr.x) < SHEET.x && flow > 0.5) {
        c = over(c, ink, writing(qr, flow, true) * 0.88);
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

    // The seal, pressed into the corner of the letter that arrived.
    if (seal > 0.002) {
        let center = right + turn(vec2<f32>(34.0, 22.0), TILT);
        let size = mix(1.55, 1.0, seal);
        let q = turn(px - center, 0.12) / size;
        let shown = smoothstep(0.0, 0.45, seal);
        let lift = mix(9.0, 1.6, seal);
        let shadow = wax_edge(q - vec2<f32>(0.0, lift / size));
        c = over(c, vec3<f32>(0.12, 0.05, 0.03), (1.0 - smoothstep(-3.0, mix(9.0, 3.5, seal), shadow)) * shown * 0.34);
        let edge = wax_edge(q);
        if (edge < 1.0) {
            let e = 0.35;
            let hx = wax_height(q + vec2<f32>(e, 0.0)) - wax_height(q - vec2<f32>(e, 0.0));
            let hy = wax_height(q + vec2<f32>(0.0, e)) - wax_height(q - vec2<f32>(0.0, e));
            let normal = normalize(vec3<f32>(-turn(vec2<f32>(hx, hy), -0.12) / (2.0 * e), 1.25));
            let ray = normalize(vec3<f32>(light - px, 46.0));
            let diffuse = max(dot(normal, ray), 0.0);
            let glint = pow(max(dot(normal, normalize(ray + vec3<f32>(0.0, 0.0, 1.0))), 0.0), 42.0);
            let body = wax * (0.52 + 0.66 * diffuse) + vec3<f32>(1.0, 0.80, 0.70) * glint * 0.34;
            c = over(c, body, (1.0 - smoothstep(-0.5, 0.5, edge)) * shown);
        }
    }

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
}
