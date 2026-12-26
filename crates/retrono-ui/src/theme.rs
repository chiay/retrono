use gpui_kit::{
    App, Rgba, Window, WindowAppearance,
    component::{Theme, ThemeMode as KitThemeMode},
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
    pub focus_ring: Rgba,
    pub signal_lossless: Rgba,
    pub signal_enhanced: Rgba,
    pub signal_high: Rgba,
    pub signal_low: Rgba,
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
            accent_primary: rgb(0x7C6CF6),
            focus_ring: rgb(0x9E91FF),
            signal_lossless: rgb(0xB36BFF),
            signal_enhanced: rgb(0x3B9EFF),
            signal_high: rgb(0x38C976),
            signal_low: rgb(0xF5B73B),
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
            focus_ring: rgb(0x4338CA),
            signal_lossless: rgb(0x8E3CF0),
            signal_enhanced: rgb(0x1B7CE0),
            signal_high: rgb(0x1EA357),
            signal_low: rgb(0xD4920E),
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
}
