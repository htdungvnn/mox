//! Design tokens extracted from the Stitch design system for this project.
//!
//! Colors map the Tailwind palette defined in the Stitch HTML onto
//! `0xRRGGBB` values consumed by [`gpui::rgb`].

use gpui::Rgba;

/// Window / app background (`bg`).
pub const BG: u32 = 0x0F_11_15;
/// Foreground text on the background (`on-bg`).
pub const ON_BG: u32 = 0xF3_F4_F6;
/// Card surface (`card`).
pub const CARD: u32 = 0x16_19_20;
/// Card surface on hover (`card-hover`).
pub const CARD_HOVER: u32 = 0x1E_22_2B;
/// Hairline borders (`border`).
pub const BORDER: u32 = 0x26_2A_34;
/// Primary text (`text-primary`).
pub const TEXT_PRIMARY: u32 = 0xF3_F4_F6;
/// Muted text (`text-muted`).
pub const TEXT_MUTED: u32 = 0x9C_A3_AF;
/// Blue accent for Instant content (`accent-blue`).
pub const ACCENT_BLUE: u32 = 0x3B_82_F6;
/// Text on the blue accent (`on-accent-blue`).
pub const ON_ACCENT_BLUE: u32 = 0x00_1A_42;
/// Blue tint container (`accent-blue-tint`).
pub const ACCENT_BLUE_TINT: u32 = 0x00_2E_6A;
/// Text on the blue tint (`on-accent-blue-tint`).
pub const ON_ACCENT_BLUE_TINT: u32 = 0xD8_E2_FF;
/// Emerald used for healthy/active states (`active-emerald`).
pub const ACTIVE_EMERALD: u32 = 0x10_B9_81;
/// Emerald tint container (`active-emerald-tint`).
pub const ACTIVE_EMERALD_TINT: u32 = 0x00_38_24;
/// Text on the emerald tint (`on-active-emerald-tint`).
pub const ON_ACTIVE_EMERALD_TINT: u32 = 0xBE_FF_DB;
/// Amber warning accent (`warning-amber`).
pub const WARNING_AMBER: u32 = 0xF5_9E_0B;
/// Amber tint container (`warning-amber-tint`).
pub const WARNING_AMBER_TINT: u32 = 0x50_24_00;
/// Text on the amber tint (`on-warning-amber-tint`).
pub const ON_WARNING_AMBER_TINT: u32 = 0xFF_DC_C6;
/// Red error accent (`error-red`).
pub const ERROR_RED: u32 = 0xEF_44_44;
/// Red tint container (`error-red-tint`).
pub const ERROR_RED_TINT: u32 = 0x69_00_05;
/// Text on the red tint (`on-error-red-tint`).
pub const ON_ERROR_RED_TINT: u32 = 0xFF_DA_D6;
/// Keyboard hint background (`kbd-bg`).
pub const KBD_BG: u32 = 0x1A_1C_20;
/// Keyboard hint text (`on-kbd-bg`).
pub const ON_KBD_BG: u32 = 0xC6_C6_CC;

/// Font family used by the design.
pub const FONT_SANS: &str = "Inter";
/// Monospace family used for numeric/status labels.
pub const FONT_MONO: &str = "JetBrains Mono";

/// Default logical window size (SPEC §13.1).
pub const WINDOW_WIDTH: f32 = 720.0;
pub const WINDOW_HEIGHT: f32 = 520.0;

/// Convert a token to an `Rgba` color.
pub fn color(token: u32) -> Rgba {
    gpui::rgb(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_size_matches_spec() {
        assert_eq!((WINDOW_WIDTH, WINDOW_HEIGHT), (720.0, 520.0));
    }

    #[test]
    fn tokens_are_stable_opaque_colors() {
        assert_eq!(color(BG), gpui::rgb(0x0F_11_15));
        assert!(color(TEXT_PRIMARY).a > 0.99);
    }
}
