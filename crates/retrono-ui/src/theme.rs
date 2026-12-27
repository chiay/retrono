use gpui_kit::{
    App, Rgba, Window, WindowAppearance,
    component::{Theme, ThemeMode as KitThemeMode, scroll::ScrollbarMode},
    rgb,
};
use retrono_core::{SignalQuality, ThemeMode};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg_base: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_surface: Rgba,
    pub bg_hover: Rgba,
    pub border_subtle: Rgba,
    pub border_popover: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub accent_primary: Rgba,
    pub accent_text: Rgba,
    pub error_bg: Rgba,
    pub error_text: Rgba,
    pub focus_ring: Rgba,
    pub signal_lossless: Rgba,
    pub signal_enhanced: Rgba,
    pub signal_high: Rgba,
    pub signal_low: Rgba,
    pub badge_hires_bg: Rgba,
    pub badge_hires_border: Rgba,
    pub badge_hires_text: Rgba,
    pub badge_mix_bg: Rgba,
    pub badge_mix_border: Rgba,
    pub badge_mix_text: Rgba,
    pub badge_dsd_bg: Rgba,
    pub badge_dsd_border: Rgba,
    pub badge_dsd_text: Rgba,
    pub badge_pcm_bg: Rgba,
    pub badge_pcm_border: Rgba,
    pub badge_pcm_text: Rgba,
    pub badge_lossless_bg: Rgba,
    pub badge_lossless_border: Rgba,
    pub badge_lossless_text: Rgba,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            bg_base: rgb(0x141519),
            bg_sidebar: rgb(0x1C1E24),
            bg_surface: rgb(0x252830),
            bg_hover: rgb(0x2E323D),
            border_subtle: rgb(0x2C303A),
            border_popover: rgb(0x3F4554),
            text_primary: rgb(0xF2F3F5),
            text_secondary: rgb(0xA4ACB9),
            accent_primary: rgb(0x6355E0),
            accent_text: rgb(0xA79BFF),
            error_bg: rgb(0xC92A38),
            error_text: rgb(0xFF7A85),
            focus_ring: rgb(0x9E91FF),
            signal_lossless: rgb(0xB36BFF),
            signal_enhanced: rgb(0x3B9EFF),
            signal_high: rgb(0x38C976),
            signal_low: rgb(0xF5B73B),
            badge_hires_bg: rgb(0x2E2410),
            badge_hires_border: rgb(0xC99728),
            badge_hires_text: rgb(0xF7CA5C),
            badge_mix_bg: rgb(0x2B2F3A),
            badge_mix_border: rgb(0x636C7F),
            badge_mix_text: rgb(0xE2E6EE),
            badge_dsd_bg: rgb(0x2A1D3B),
            badge_dsd_border: rgb(0x8A56C9),
            badge_dsd_text: rgb(0xD5B2FF),
            badge_pcm_bg: rgb(0x142C2E),
            badge_pcm_border: rgb(0x2B8F96),
            badge_pcm_text: rgb(0x6ADEE3),
            badge_lossless_bg: rgb(0x19253D),
            badge_lossless_border: rgb(0x3F72C4),
            badge_lossless_text: rgb(0x90C2FF),
        }
    }

    pub fn light() -> Self {
        Self {
            bg_base: rgb(0xF6F7F9),
            bg_sidebar: rgb(0xEFEFF2),
            bg_surface: rgb(0xFFFFFF),
            bg_hover: rgb(0xE6E8EE),
            border_subtle: rgb(0xDCE0E8),
            border_popover: rgb(0xC0C6D4),
            text_primary: rgb(0x16181D),
            text_secondary: rgb(0x525866),
            accent_primary: rgb(0x5B4FE9),
            accent_text: rgb(0x4F46E5),
            error_bg: rgb(0xC81E2E),
            error_text: rgb(0xB91C2B),
            focus_ring: rgb(0x4338CA),
            signal_lossless: rgb(0x8E3CF0),
            signal_enhanced: rgb(0x1B7CE0),
            signal_high: rgb(0x1EA357),
            signal_low: rgb(0xD4920E),
            badge_hires_bg: rgb(0xFDF4DC),
            badge_hires_border: rgb(0xB77D0F),
            badge_hires_text: rgb(0x704B04),
            badge_mix_bg: rgb(0xEAECEF),
            badge_mix_border: rgb(0x8B93A3),
            badge_mix_text: rgb(0x2C323D),
            badge_dsd_bg: rgb(0xF3ECFC),
            badge_dsd_border: rgb(0x8D58C7),
            badge_dsd_text: rgb(0x5B2496),
            badge_pcm_bg: rgb(0xE4F5F6),
            badge_pcm_border: rgb(0x248288),
            badge_pcm_text: rgb(0x0E565B),
            badge_lossless_bg: rgb(0xE8F0FC),
            badge_lossless_border: rgb(0x3B6EC4),
            badge_lossless_text: rgb(0x1A4896),
        }
    }

    pub fn for_mode(mode: ThemeMode, appearance: WindowAppearance) -> Self {
        if is_dark(mode, appearance) {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn signal_color(self, quality: SignalQuality) -> Rgba {
        match quality {
            SignalQuality::Lossless => self.signal_lossless,
            SignalQuality::Enhanced => self.signal_enhanced,
            SignalQuality::HighQuality => self.signal_high,
            SignalQuality::LowQuality => self.signal_low,
        }
    }
}

pub fn is_dark(mode: ThemeMode, appearance: WindowAppearance) -> bool {
    match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    }
}

pub fn apply_kit_theme(mode: ThemeMode, window: &mut Window, cx: &mut App) {
    let kit_mode = if is_dark(mode, window.appearance()) {
        KitThemeMode::Dark
    } else {
        KitThemeMode::Light
    };
    Theme::change(kit_mode, Some(window), cx);
    Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lin_channel(c: f32) -> f64 {
        let c = c as f64;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn rel_lum(c: Rgba) -> f64 {
        0.2126 * lin_channel(c.r) + 0.7152 * lin_channel(c.g) + 0.0722 * lin_channel(c.b)
    }

    fn contrast(fg: Rgba, bg: Rgba) -> f64 {
        let l1 = rel_lum(fg);
        let l2 = rel_lum(bg);
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn palettes_meet_wcag_aa_contrast() {
        let white = rgb(0xFFFFFF);
        for (name, p) in [("dark", Palette::dark()), ("light", Palette::light())] {
            assert!(
                contrast(white, p.accent_primary) >= 4.5,
                "{name}: white on accent_primary = {:.2}",
                contrast(white, p.accent_primary)
            );
            assert!(
                contrast(white, p.error_bg) >= 4.5,
                "{name}: white on error_bg = {:.2}",
                contrast(white, p.error_bg)
            );
            for (bg_name, bg) in [
                ("bg_base", p.bg_base),
                ("bg_sidebar", p.bg_sidebar),
                ("bg_surface", p.bg_surface),
                ("bg_hover", p.bg_hover),
            ] {
                assert!(
                    contrast(p.accent_text, bg) >= 4.5,
                    "{name}: accent_text on {bg_name} = {:.2}",
                    contrast(p.accent_text, bg)
                );
                assert!(
                    contrast(p.error_text, bg) >= 4.5,
                    "{name}: error_text on {bg_name} = {:.2}",
                    contrast(p.error_text, bg)
                );
            }
            for (bg_name, bg) in [
                ("bg_base", p.bg_base),
                ("bg_sidebar", p.bg_sidebar),
                ("bg_surface", p.bg_surface),
            ] {
                assert!(
                    contrast(p.text_primary, bg) >= 4.5,
                    "{name}: text_primary on {bg_name} = {:.2}",
                    contrast(p.text_primary, bg)
                );
                assert!(
                    contrast(p.text_secondary, bg) >= 4.5,
                    "{name}: text_secondary on {bg_name} = {:.2}",
                    contrast(p.text_secondary, bg)
                );
            }
            for (badge_name, fg, bg) in [
                ("hires", p.badge_hires_text, p.badge_hires_bg),
                ("mix", p.badge_mix_text, p.badge_mix_bg),
                ("dsd", p.badge_dsd_text, p.badge_dsd_bg),
                ("pcm", p.badge_pcm_text, p.badge_pcm_bg),
                ("lossless", p.badge_lossless_text, p.badge_lossless_bg),
                ("lossy", p.text_secondary, p.bg_surface),
            ] {
                assert!(
                    contrast(fg, bg) >= 4.5,
                    "{name}: badge {badge_name} contrast = {:.2}",
                    contrast(fg, bg)
                );
            }
        }
    }
}
