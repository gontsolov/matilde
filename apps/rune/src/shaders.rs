//! Procedural Japanese paper surface shaders and frosted-paper material helpers.
//!
//! The paper surface is a per-element WGSL fragment shader (Rune's `El::shader`): lightweight
//! value noise gives a fine tooth, two oblique anisotropic ridge fields draw sparse kozo fibers,
//! and a slow formation cloud keeps the sheet from looking mechanically uniform. It only modulates
//! the element's own paper fill, so type stays crisp on top of it.

use std::sync::LazyLock;

use rune::{BackdropBlur, Color, ElementShader, El, ShaderSpec, ShaderUniforms, Shadow};

/// Selectable procedural paper finishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaperPreset {
    /// Warm *Kinari* ivory: quiet natural paper for light mode.
    Kinari,
    /// *Washi*: slightly warmer handmade paper with longer, more visible fibers.
    Washi,
    /// *Sumi* charcoal ink: dark paper with the same quiet tooth and warm fibers.
    Sumi,
}

impl PaperPreset {
    /// The preset a theme mode uses by default: *Kinari* for light paper, *Sumi* for dark ink.
    pub const fn for_dark(dark: bool) -> Self {
        if dark {
            Self::Sumi
        } else {
            Self::Kinari
        }
    }

    /// Parses a preset name (case-insensitive, surrounding whitespace ignored).
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "kinari" => Some(Self::Kinari),
            "washi" => Some(Self::Washi),
            "sumi" => Some(Self::Sumi),
            _ => None,
        }
    }
}

/// Number of `f32` scalars packed into the paper shader's uniform block.
pub const PAPER_UNIFORM_COUNT: usize = 8;

/// Uniform slot indices, in packing order, matching the `rune_param(..)` reads in
/// [`PAPER_SURFACE_WGSL`].
pub mod paper_uniform {
    /// Fine paper tooth amplitude (straight sRGB offsets).
    pub const TOOTH: u32 = 0;
    /// Long kozo fiber highlight amplitude.
    pub const FIBER: u32 = 1;
    /// Warmth of fiber/cloud highlights (`0` neutral, `1` warm).
    pub const WARMTH: u32 = 2;
    /// Pattern seed so presets never share the same fibers.
    pub const SEED: u32 = 3;
    /// Slow formation-cloud amplitude across the sheet.
    pub const FORMATION: u32 = 4;
    /// Warm top-edge highlight on elevated cards.
    pub const EDGE_LIGHT: u32 = 5;
    /// Gentle edge depth on elevated cards.
    pub const EDGE_DEPTH: u32 = 6;
    /// Fiber density/length scale (`< 1` longer strands, `> 1` finer).
    pub const FIBER_SCALE: u32 = 7;
}

// Keep the slot table and the WGSL reads in sync at compile time.
const _: () = {
    assert!(paper_uniform::TOOTH == 0);
    assert!(paper_uniform::FIBER == 1);
    assert!(paper_uniform::WARMTH == 2);
    assert!(paper_uniform::SEED == 3);
    assert!(paper_uniform::FORMATION == 4);
    assert!(paper_uniform::EDGE_LIGHT == 5);
    assert!(paper_uniform::EDGE_DEPTH == 6);
    assert!(paper_uniform::FIBER_SCALE as usize + 1 == PAPER_UNIFORM_COUNT);
};

/// Tunable values packed into the paper surface shader's uniform block.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PaperTuning {
    tooth: f32,
    fiber: f32,
    warmth: f32,
    seed: f32,
    formation: f32,
    edge_light: f32,
    edge_depth: f32,
    fiber_scale: f32,
}

impl PaperTuning {
    /// Packs the scalars in `paper_uniform` order: two `vec4<f32>` slots.
    fn uniforms(self) -> ShaderUniforms {
        ShaderUniforms::new()
            .f32(self.tooth)
            .f32(self.fiber)
            .f32(self.warmth)
            .f32(self.seed)
            .f32(self.formation)
            .f32(self.edge_light)
            .f32(self.edge_depth)
            .f32(self.fiber_scale)
    }
}

impl PaperPreset {
    /// Uniform tuning for this preset. Flat sheets leave the card-edge terms at zero; `elevated`
    /// adds the subtle warm top-edge highlight and gentle paper edge depth. Amplitudes stay low so
    /// writing contrast is untouched.
    fn tuning(self, elevated: bool) -> PaperTuning {
        let (tooth, fiber, warmth, seed, formation, edge_light, edge_depth, fiber_scale) = match self {
            Self::Kinari => (0.030, 0.020, 0.55, 3.17, 0.012, 0.045, 0.035, 1.00),
            Self::Washi => (0.036, 0.032, 0.70, 7.43, 0.018, 0.050, 0.035, 0.78),
            Self::Sumi => (0.026, 0.030, 0.50, 23.61, 0.014, 0.036, 0.060, 1.10),
        };
        PaperTuning {
            tooth,
            fiber,
            warmth,
            seed,
            formation,
            edge_light: if elevated { edge_light } else { 0.0 },
            edge_depth: if elevated { edge_depth } else { 0.0 },
            fiber_scale,
        }
    }
}

/// Procedural paper surface fragment shader, appended after Rune's element-shader prelude
/// (`RuneShaderIn`, `u_rune`, `rune_param`, `rune_sample_srgb`, `rune_from_srgb`).
///
/// Coordinates are logical points (`in.uv * u_rune.size`), so the grain and fibers look the same
/// at every display scale. The shader samples the element's own paper fill and returns it with
/// the tooth, fibers, formation cloud, and optional card edges layered in.
pub const PAPER_SURFACE_WGSL: &str = r#"
// Matilde paper surface — procedural washi grain for light and dark sheets.

fn matilde_hash21(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    q += dot(q, q.yzx + vec3<f32>(33.33));
    return fract((q.x + q.y) * q.z);
}

fn matilde_value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = matilde_hash21(i);
    let b = matilde_hash21(i + vec2<f32>(1.0, 0.0));
    let c = matilde_hash21(i + vec2<f32>(0.0, 1.0));
    let d = matilde_hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Long, gently warped kozo fibers: an anisotropic value-noise field whose ridge crests
// read as sparse hairlines, turned off-axis so strands cross organically.
fn matilde_fiber(p: vec2<f32>, axis: vec2<f32>, seed: f32) -> f32 {
    let q = vec2<f32>(p.x * axis.x - p.y * axis.y, p.x * axis.y + p.y * axis.x);
    let warp = vec2<f32>(
        matilde_value_noise(q * 0.034 + vec2<f32>(seed, seed * 0.73)),
        matilde_value_noise(q * 0.034 + vec2<f32>(seed * 1.31 + 4.7, seed * 0.57)),
    ) - vec2<f32>(0.5, 0.5);
    let n = matilde_value_noise(
        vec2<f32>(q.x * 0.44, q.y * 0.042) + warp * 7.0 + vec2<f32>(seed * 0.37, seed)
    );
    let ridge = 1.0 - abs(2.0 * n - 1.0);
    return smoothstep(0.74, 0.99, ridge);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let base = rune_sample_srgb(in.uv);
    let px = in.uv * u_rune.size;

    let tooth = rune_param(0u);
    let fiber = rune_param(1u);
    let warmth = rune_param(2u);
    let seed = rune_param(3u);
    let formation = rune_param(4u);
    let edge_light = rune_param(5u);
    let edge_depth = rune_param(6u);
    let fiber_scale = rune_param(7u);

    // Handmade formation: sheet density drifts slowly across the paper.
    let cloud = matilde_value_noise(px * 0.011 + vec2<f32>(seed * 0.61, seed)) - 0.5;

    // Fine tooth: one main octave of value noise and a light finer one.
    let grain = (matilde_value_noise(px * 0.85 + vec2<f32>(seed, seed * 0.43)) - 0.5) * 0.76
        + (matilde_value_noise(px * 2.3 + vec2<f32>(seed * 1.7, seed * 0.3)) - 0.5) * 0.24;

    // Long fibers at two oblique angles, sparse enough to feel pressed in by hand.
    let fiber_px = px * fiber_scale;
    let strands = max(
        matilde_fiber(fiber_px, vec2<f32>(0.8829, 0.4695), seed),
        matilde_fiber(fiber_px * 1.13, vec2<f32>(0.7660, -0.6428), seed + 11.3),
    );

    // Warm fiber light: kozo strands catch pages light a touch warmer than the sheet.
    let warm = vec3<f32>(1.0, 1.0 - warmth * 0.22, 1.0 - warmth * 0.46);

    var col = base.rgb;
    col += grain * tooth;
    col += warm * (strands * fiber);
    col += warm * (cloud * formation);

    // Elevated cards: a soft warm top-edge highlight and gentle paper edge depth.
    let top = 1.0 - smoothstep(0.0, 7.0, px.y);
    col += warm * (top * top * edge_light);
    let bottom = 1.0 - smoothstep(0.0, 10.0, u_rune.size.y - px.y);
    let side = 1.0 - smoothstep(0.0, 6.0, min(px.x, u_rune.size.x - px.x));
    col = col * (1.0 - edge_depth * (bottom * 0.65 + side * 0.35));

    return rune_from_srgb(vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), base.a));
}
"#;

fn paper_spec() -> &'static ShaderSpec {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(PAPER_SURFACE_WGSL));
    &SPEC
}

/// Element shader for a paper preset. `elevated` adds the subtle card top-edge highlight and
/// gentle paper edge depth.
pub fn paper_shader(preset: PaperPreset, elevated: bool) -> ElementShader {
    ElementShader::new(paper_spec().clone()).uniforms(preset.tuning(elevated).uniforms())
}

/// A full-bleed, inert procedural paper layer over `fill`: pinned to all four edges of its
/// parent and painted behind the content that follows it.
pub fn paper_surface(
    key: impl Into<String>,
    fill: Color,
    preset: PaperPreset,
    elevated: bool,
) -> El {
    el().key(key.into())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(fill)
        .shader(paper_shader(preset, elevated))
        .inert()
}

/// Warm frosted backdrop blur for floating paper chrome (palette, top bar): a gentle blur that
/// keeps the sheet's warmth rather than going grey.
pub fn frosted_blur() -> BackdropBlur {
    BackdropBlur::new(20.0).saturate(1.14).contrast(1.02)
}

/// Delicate inner light along the top edge of a frosted paper surface.
pub fn inner_highlight(color: Color) -> Shadow {
    Shadow {
        x: 0.0,
        y: 1.0,
        blur: 1.5,
        spread: 0.0,
        color,
        inset: true,
    }
}

/// Gentle inner depth along the bottom edge of a frosted paper surface.
pub fn inner_depth(color: Color) -> Shadow {
    Shadow {
        x: 0.0,
        y: -1.0,
        blur: 5.0,
        spread: 0.0,
        color,
        inset: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(preset: PaperPreset, elevated: bool) -> [f32; 8] {
        let (params, count) = preset.tuning(elevated).uniforms().resolve();
        assert_eq!(count, PAPER_UNIFORM_COUNT);
        [
            params[0][0],
            params[0][1],
            params[0][2],
            params[0][3],
            params[1][0],
            params[1][1],
            params[1][2],
            params[1][3],
        ]
    }

    #[test]
    fn paper_uniforms_pack_into_two_vec4_slots_in_shader_order() {
        let tuning = PaperTuning {
            tooth: 0.03,
            fiber: 0.02,
            warmth: 0.5,
            seed: 4.0,
            formation: 0.01,
            edge_light: 0.04,
            edge_depth: 0.03,
            fiber_scale: 1.2,
        };
        let (params, count) = tuning.uniforms().resolve();
        assert_eq!(count, 8);
        assert_eq!(params[0], [0.03, 0.02, 0.5, 4.0]);
        assert_eq!(params[1], [0.01, 0.04, 0.03, 1.2]);
        assert_eq!(params[2], [0.0; 4]);
        assert_eq!(paper_uniform::TOOTH, 0);
        assert_eq!(paper_uniform::FIBER, 1);
        assert_eq!(paper_uniform::WARMTH, 2);
        assert_eq!(paper_uniform::SEED, 3);
        assert_eq!(paper_uniform::FORMATION, 4);
        assert_eq!(paper_uniform::EDGE_LIGHT, 5);
        assert_eq!(paper_uniform::EDGE_DEPTH, 6);
        assert_eq!(paper_uniform::FIBER_SCALE as usize + 1, PAPER_UNIFORM_COUNT);
    }

    const ALL: [PaperPreset; 3] = [PaperPreset::Kinari, PaperPreset::Washi, PaperPreset::Sumi];

    #[test]
    fn presets_are_finite_distinct_and_theme_mapped() {
        assert_eq!(PaperPreset::for_dark(false), PaperPreset::Kinari);
        assert_eq!(PaperPreset::for_dark(true), PaperPreset::Sumi);
        assert_eq!(PaperPreset::parse("washi"), Some(PaperPreset::Washi));
        assert_eq!(PaperPreset::parse("  SUMI "), Some(PaperPreset::Sumi));
        assert_eq!(PaperPreset::parse("Kinari"), Some(PaperPreset::Kinari));
        assert_eq!(PaperPreset::parse("ink"), None);

        let flat: Vec<[f32; 8]> = ALL.iter().map(|p| values(*p, false)).collect();
        for (i, a) in flat.iter().enumerate() {
            assert!(a.iter().all(|v| v.is_finite()));
            assert!(a[0] > 0.0 && a[0] <= 0.05, "tooth stays subtle: {a:?}");
            assert!(a[1] > 0.0 && a[1] <= 0.04, "fibers stay subtle: {a:?}");
            assert!(a[2] >= 0.0 && a[2] <= 1.0, "warmth in range: {a:?}");
            assert!(a[4] > 0.0 && a[4] <= 0.03, "formation stays subtle: {a:?}");
            assert_eq!(a[5], 0.0, "flat sheets carry no card edge highlight");
            assert_eq!(a[6], 0.0, "flat sheets carry no card edge depth");
            assert!(a[7] > 0.5 && a[7] < 1.5, "fiber scale near 1: {a:?}");
            for b in flat.iter().skip(i + 1) {
                assert_ne!(a, b, "presets must be distinguishable");
            }
        }
    }

    #[test]
    fn elevated_cards_add_warm_highlight_and_edge_depth() {
        for preset in ALL {
            let flat = values(preset, false);
            let card = values(preset, true);
            assert_eq!(&flat[..5], &card[..5]);
            assert_eq!(card[7], flat[7]);
            assert_eq!(flat[5], 0.0);
            assert_eq!(flat[6], 0.0);
            assert!(card[5] > 0.0 && card[5] < 0.08, "{preset:?} highlight");
            assert!(card[6] > 0.0 && card[6] < 0.10, "{preset:?} depth");
        }
    }

    #[test]
    fn wgsl_source_is_sane() {
        let src = PAPER_SURFACE_WGSL;
        assert!(src.contains("@fragment"));
        assert!(src.contains("fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32>"));
        assert!(src.contains("rune_sample_srgb(in.uv)"));
        assert!(src.contains("rune_from_srgb"));
        assert!(src.contains("u_rune.size"));
        for i in 0..PAPER_UNIFORM_COUNT {
            let needle = format!("rune_param({i}u)");
            assert!(src.contains(&needle), "shader must read uniform slot {i}");
        }
        assert!(!src.contains("rune_param(8"), "no uniform slot past the packed block");
        assert!(!src.contains("@vertex"), "Rune's prelude owns the vertex stage");
        assert!(!src.contains("@group") && !src.contains("@binding"), "prelude owns bindings");
        assert!(!src.contains("// include") && !src.contains("#import"));
        assert_eq!(src.matches('{').count(), src.matches('}').count(), "balanced braces");
        assert_eq!(src.matches('(').count(), src.matches(')').count(), "balanced parens");
        assert!(src.len() > 400, "shader source was not emptied");
    }

    #[test]
    fn frosted_material_helpers_stay_calm() {
        let blur = frosted_blur();
        assert!(blur.sigma() >= 14.0 && blur.sigma() <= 30.0);
        assert!(blur.matrix().is_finite());
        assert!(!blur.matrix().is_identity());
        let hi = inner_highlight(Color::WHITE);
        assert!(hi.inset && hi.y > 0.0 && hi.color.a > 0.0);
        let depth = inner_depth(Color::BLACK);
        assert!(depth.inset && depth.y < 0.0);
    }
}
