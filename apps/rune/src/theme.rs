//! Matilde paper palette, typography helpers, and zero-bounce motion tokens.

use std::sync::LazyLock;

use rune::tok::motion;
use rune::{Color, Family, Spring, TextStyle};

pub use crate::shaders::PaperPreset;

/// Explicit paper finish selection from `MATILDE_PAPER` (`kinari`, `washi`, or `sumi`).
static PAPER_OVERRIDE: LazyLock<Option<PaperPreset>> =
    LazyLock::new(|| std::env::var("MATILDE_PAPER").ok().and_then(|name| PaperPreset::parse(&name)));

/// The selectable paper finish for a mode: an explicit `MATILDE_PAPER` selection when set,
/// otherwise *Kinari* ivory for light paper and *Sumi* ink for dark paper.
pub fn paper_preset(dark: bool) -> PaperPreset {
    PAPER_OVERRIDE.unwrap_or_else(|| PaperPreset::for_dark(dark))
}

pub const NEWSREADER_ROMAN: &[u8] = include_bytes!("../assets/fonts/Newsreader.ttf");
pub const NEWSREADER_ITALIC: &[u8] = include_bytes!("../assets/fonts/Newsreader-Italic.ttf");

pub const NEWSREADER: Family = Family::Named("Newsreader");

/// Smooth, critically-damped (zero-bounce) springs for Matilde's calm paper feel.
pub const CARD_MOTION: Spring = motion::GLIDE; // Spring::new(0.32, 0.0)
pub const SIDEBAR_MOTION: Spring = motion::SETTLE; // Spring::new(0.30, 0.0)
pub const BUTTON_MOTION: Spring = motion::SNAP; // Spring::new(0.25, 0.0)

#[derive(Clone, Copy)]
pub struct Paper {
    pub bg: Color,
    pub sidebar: Color,
    pub card: Color,
    pub ink: Color,
    pub muted: Color,
    pub accent: Color,
    /// Words that lead somewhere: links to notes and to the web. A warm terracotta.
    pub link: Color,
    pub hairline: Color,
    pub code_bg: Color,
    pub button_bg: Color,
    pub button_ink: Color,
    pub yellow_rule: Color,
    pub shadow: Color,
    /// Strength of the tight and the soft shadow under menus and dropdowns.
    pub menu_shadow: (f32, f32),
    pub palette_selection: Color,
    pub palette_rule: Color,
    pub palette_glyph: Color,
    /// Selected procedural paper finish: *Kinari* or *Washi* for light paper, *Sumi* for dark ink.
    pub preset: PaperPreset,
    /// Warm translucent frosted fill for floating chrome (palette, control chips, top bar).
    pub frost_fill: Color,
    /// Lit top rim of a frosted paper border.
    pub frost_border_top: Color,
    /// Shaded bottom rim of a frosted paper border.
    pub frost_border_bottom: Color,
    /// Delicate inner light along a frosted surface's top edge.
    pub frost_highlight: Color,
    /// Soft inner depth along a frosted surface's bottom edge.
    pub frost_depth: Color,
}

impl Paper {
    /// Theme palette with the selected paper preset (*Kinari* light, *Sumi* dark by default).
    pub fn of(dark: bool) -> Self {
        Self::of_preset(dark, paper_preset(dark))
    }

    /// Theme palette with an explicit paper preset (*Kinari*, *Washi*, or *Sumi*).
    pub fn of_preset(dark: bool, preset: PaperPreset) -> Self {
        if dark {
            Self {
                bg: Color::srgb_u8(33, 34, 34),
                sidebar: Color::srgb_u8(27, 27, 28),
                card: Color::srgb_u8(40, 41, 41),
                ink: Color::srgb_u8(222, 222, 219),
                muted: Color::srgb_u8(158, 159, 161),
                accent: Color::srgb_u8(176, 166, 153),
                link: Color::srgb_u8(224, 148, 104),
                hairline: Color::srgba_u8(255, 255, 255, 24),
                code_bg: Color::srgba_u8(255, 255, 255, 18),
                button_bg: Color::srgb_u8(232, 229, 221),
                button_ink: Color::srgb_u8(28, 28, 27),
                yellow_rule: Color::srgb_u8(224, 190, 74),
                shadow: Color::srgba_u8(0, 0, 0, 110),
                menu_shadow: (0.30, 0.46),
                // Palette surface, border, selection and glyph tones from PaperMaterial /
                // PaletteStyle in the Mac app.
                palette_selection: Color::srgba_u8(255, 255, 255, 20),
                palette_rule: Color::srgba_u8(255, 255, 255, 20),
                palette_glyph: Color::srgba_u8(222, 222, 219, 133),
                preset,
                frost_fill: Color::srgba_u8(40, 41, 41, 186),
                frost_border_top: Color::srgba_u8(255, 250, 240, 38),
                frost_border_bottom: Color::srgba_u8(0, 0, 0, 78),
                frost_highlight: Color::srgba_u8(255, 248, 236, 28),
                frost_depth: Color::srgba_u8(0, 0, 0, 70),
            }
        } else {
            Self {
                bg: Color::srgb_u8(249, 246, 239),
                sidebar: Color::srgb_u8(244, 242, 238),
                card: Color::srgb_u8(253, 251, 246),
                ink: Color::srgb_u8(61, 64, 56),
                muted: Color::srgb_u8(122, 122, 110),
                accent: Color::srgb_u8(122, 82, 59),
                link: Color::srgb_u8(176, 82, 36),
                hairline: Color::srgba_u8(61, 64, 56, 26),
                code_bg: Color::srgba_u8(61, 64, 56, 16),
                button_bg: Color::srgb_u8(44, 42, 39),
                button_ink: Color::srgb_u8(249, 246, 239),
                yellow_rule: Color::srgb_u8(216, 174, 48),
                shadow: Color::srgba_u8(42, 36, 26, 32),
                menu_shadow: (0.10, 0.20),
                palette_selection: Color::srgba_u8(0, 0, 0, 15),
                palette_rule: Color::srgba_u8(0, 0, 0, 18),
                palette_glyph: Color::srgba_u8(61, 64, 56, 143),
                preset,
                frost_fill: Color::srgba_u8(253, 251, 246, 196),
                frost_border_top: Color::srgba_u8(255, 253, 248, 158),
                frost_border_bottom: Color::srgba_u8(108, 98, 80, 44),
                frost_highlight: Color::srgba_u8(255, 255, 252, 132),
                frost_depth: Color::srgba_u8(60, 52, 40, 28),
            }
        }
    }
}

pub fn serif(size: f32, weight: f32, lh: f32) -> TextStyle {
    TextStyle::new(size, weight).family(NEWSREADER).lh(lh)
}

pub fn ui_font(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).lh(size * 1.35)
}
