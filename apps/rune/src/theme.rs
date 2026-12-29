//! Matilde paper palette, typography helpers, and zero-bounce motion tokens.

use rune::tok::motion;
use rune::{Color, Family, Spring, TextStyle};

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
    pub hairline: Color,
    pub code_bg: Color,
    pub button_bg: Color,
    pub button_ink: Color,
    pub yellow_rule: Color,
    pub yellow_tint: Color,
    pub shadow: Color,
    pub palette_surface: Color,
    pub palette_border: Color,
    pub palette_selection: Color,
    pub palette_rule: Color,
    pub palette_glyph: Color,
}

impl Paper {
    pub fn of(dark: bool) -> Self {
        if dark {
            Self {
                bg: Color::srgb_u8(33, 34, 34),
                sidebar: Color::srgb_u8(27, 27, 28),
                card: Color::srgb_u8(40, 41, 41),
                ink: Color::srgb_u8(222, 222, 219),
                muted: Color::srgb_u8(158, 159, 161),
                accent: Color::srgb_u8(176, 166, 153),
                hairline: Color::srgba_u8(255, 255, 255, 24),
                code_bg: Color::srgba_u8(255, 255, 255, 18),
                button_bg: Color::srgb_u8(232, 229, 221),
                button_ink: Color::srgb_u8(28, 28, 27),
                yellow_rule: Color::srgb_u8(224, 190, 74),
                yellow_tint: Color::srgba_u8(224, 190, 74, 24),
                shadow: Color::srgba_u8(0, 0, 0, 110),
                // Palette surface, border, selection and glyph tones from PaperMaterial /
                // PaletteStyle in the Mac app.
                palette_surface: Color::srgb_u8(45, 46, 47),
                palette_border: Color::srgba_u8(255, 255, 255, 33),
                palette_selection: Color::srgba_u8(255, 255, 255, 20),
                palette_rule: Color::srgba_u8(255, 255, 255, 20),
                palette_glyph: Color::srgba_u8(222, 222, 219, 133),
            }
        } else {
            Self {
                bg: Color::srgb_u8(249, 246, 239),
                sidebar: Color::srgb_u8(244, 242, 238),
                card: Color::srgb_u8(253, 251, 246),
                ink: Color::srgb_u8(61, 64, 56),
                muted: Color::srgb_u8(122, 122, 110),
                accent: Color::srgb_u8(122, 82, 59),
                hairline: Color::srgba_u8(61, 64, 56, 26),
                code_bg: Color::srgba_u8(61, 64, 56, 16),
                button_bg: Color::srgb_u8(44, 42, 39),
                button_ink: Color::srgb_u8(249, 246, 239),
                yellow_rule: Color::srgb_u8(216, 174, 48),
                yellow_tint: Color::srgba_u8(232, 197, 71, 32),
                shadow: Color::srgba_u8(42, 36, 26, 32),
                palette_surface: Color::srgb_u8(254, 253, 250),
                palette_border: Color::srgba_u8(0, 0, 0, 33),
                palette_selection: Color::srgba_u8(0, 0, 0, 15),
                palette_rule: Color::srgba_u8(0, 0, 0, 18),
                palette_glyph: Color::srgba_u8(61, 64, 56, 143),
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
