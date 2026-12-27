use crate::theme::Palette;
use gpui_kit::{component::tooltip::Tooltip, *};
use retrono_core::{AlbumSummary, library::AlbumFormatClass};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    HiRes,
    Mix,
    Dsd,
    Pcm,
    Lossless,
    Lossy,
}

pub fn tone_for_codec(codec: &str) -> BadgeTone {
    let upper = codec.trim().to_ascii_uppercase();
    if upper.starts_with("DSD") {
        BadgeTone::Dsd
    } else if matches!(upper.as_str(), "WAV" | "AIFF") {
        BadgeTone::Pcm
    } else if matches!(upper.as_str(), "FLAC" | "ALAC") {
        BadgeTone::Lossless
    } else if upper == "MIX" {
        BadgeTone::Mix
    } else {
        BadgeTone::Lossy
    }
}

fn tone_colors(tone: BadgeTone, palette: Palette) -> (Rgba, Rgba, Rgba) {
    match tone {
        BadgeTone::HiRes => (
            palette.badge_hires_bg,
            palette.badge_hires_border,
            palette.badge_hires_text,
        ),
        BadgeTone::Mix => (
            palette.badge_mix_bg,
            palette.badge_mix_border,
            palette.badge_mix_text,
        ),
        BadgeTone::Dsd => (
            palette.badge_dsd_bg,
            palette.badge_dsd_border,
            palette.badge_dsd_text,
        ),
        BadgeTone::Pcm => (
            palette.badge_pcm_bg,
            palette.badge_pcm_border,
            palette.badge_pcm_text,
        ),
        BadgeTone::Lossless => (
            palette.badge_lossless_bg,
            palette.badge_lossless_border,
            palette.badge_lossless_text,
        ),
        BadgeTone::Lossy => (palette.bg_surface, palette.border_subtle, palette.text_secondary),
    }
}

pub fn parse_format_badge(badge: &str) -> (String, Option<String>) {
    let trimmed = badge.trim();
    if trimmed.is_empty() {
        return (String::new(), None);
    }
    match trimmed.split_once(char::is_whitespace) {
        Some((codec, rest)) => {
            let spec = rest.trim();
            if spec.is_empty() {
                (codec.to_ascii_uppercase(), None)
            } else {
                (codec.to_ascii_uppercase(), Some(spec.to_string()))
            }
        }
        None => (trimmed.to_ascii_uppercase(), None),
    }
}

pub fn format_kbps(kbps: u32) -> String {
    let s = kbps.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 5);
    for (idx, ch) in s.chars().enumerate() {
        if idx > 0 && (s.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.push_str(" kbps");
    out
}

pub fn format_track_spec(badge: &str, bitrate_kbps: Option<u32>) -> (String, Option<String>) {
    let (codec, raw_spec) = parse_format_badge(badge);
    if codec.is_empty() {
        return (codec, None);
    }
    let kbps_str = bitrate_kbps.filter(|&b| b > 0).map(format_kbps);
    let spec = if codec.starts_with("DSD") {
        kbps_str.or(raw_spec)
    } else if matches!(codec.as_str(), "MP3" | "AAC" | "OGG" | "OPUS") {
        kbps_str.or(raw_spec)
    } else {
        match (raw_spec, kbps_str) {
            (Some(s), Some(k)) => Some(format!("{s} · {k}")),
            (Some(s), None) => Some(s),
            (None, Some(k)) => Some(k),
            (None, None) => None,
        }
    };
    (codec, spec)
}

fn single_pill(label: String, tone: BadgeTone, palette: Palette) -> Div {
    let (bg, border, text) = tone_colors(tone, palette);
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .px_1p5()
        .h(px(18.0))
        .rounded_sm()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(px(12.0))
        .text_color(text)
        .child(label)
}

pub fn render_compact_codec_pill(badge: &str, palette: Palette) -> AnyElement {
    let (codec, _) = parse_format_badge(badge);
    if codec.is_empty() {
        return div().into_any_element();
    }
    single_pill(codec.clone(), tone_for_codec(&codec), palette).into_any_element()
}

pub fn render_split_format_badge(
    badge: &str,
    bitrate_kbps: Option<u32>,
    palette: Palette,
) -> AnyElement {
    let (codec, spec) = format_track_spec(badge, bitrate_kbps);
    if codec.is_empty() {
        return div().into_any_element();
    }
    let tone = tone_for_codec(&codec);
    let (bg, border, text) = tone_colors(tone, palette);
    let Some(spec_text) = spec else {
        return single_pill(codec, tone, palette).into_any_element();
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(18.0))
        .rounded_sm()
        .overflow_hidden()
        .border_1()
        .border_color(border)
        .bg(palette.bg_surface)
        .text_size(px(10.0))
        .line_height(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .h_full()
                .px_1p5()
                .bg(bg)
                .border_r_1()
                .border_color(border)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(text)
                .child(codec),
        )
        .child(
            div()
                .flex()
                .items_center()
                .h_full()
                .px_1p5()
                .text_color(palette.text_secondary)
                .child(spec_text),
        )
        .into_any_element()
}

pub fn render_album_badges(
    id_prefix: impl Into<ElementId>,
    album: &AlbumSummary,
    compact: bool,
    palette: Palette,
) -> AnyElement {
    let tip_id = id_prefix.into();
    match album.format_class {
        AlbumFormatClass::HiRes => {
            let mut hr_pill = single_pill("HI-RES".into(), BadgeTone::HiRes, palette).id(tip_id);
            if let Some(bd) = album.format_breakdown.clone() {
                hr_pill = hr_pill.tooltip(move |w, cx| Tooltip::new(bd.clone()).build(w, cx));
            }
            let mut row = div().flex().flex_shrink_0().items_center().gap_1().child(hr_pill);
            if !album.format_badge.is_empty() {
                let (_, spec) = parse_format_badge(&album.format_badge);
                let codec_el = if compact || spec.is_none() {
                    render_compact_codec_pill(&album.format_badge, palette)
                } else {
                    render_split_format_badge(&album.format_badge, None, palette)
                };
                row = row.child(codec_el);
            }
            row.into_any_element()
        }
        AlbumFormatClass::Mix => {
            let mut mix_pill = single_pill("MIX".into(), BadgeTone::Mix, palette).id(tip_id);
            let bd = album
                .format_breakdown
                .clone()
                .unwrap_or_else(|| "Mixed audio formats".into());
            mix_pill = mix_pill.tooltip(move |w, cx| Tooltip::new(bd.clone()).build(w, cx));
            mix_pill.into_any_element()
        }
        AlbumFormatClass::Standard => {
            if album.format_badge.is_empty() {
                return div().into_any_element();
            }
            if compact {
                render_compact_codec_pill(&album.format_badge, palette)
            } else {
                render_split_format_badge(&album.format_badge, None, palette)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BadgeTone, format_kbps, format_track_spec, parse_format_badge, tone_for_codec};

    #[test]
    fn format_kbps_adds_thousands_separators() {
        assert_eq!(format_kbps(320), "320 kbps");
        assert_eq!(format_kbps(1411), "1,411 kbps");
        assert_eq!(format_kbps(2840), "2,840 kbps");
        assert_eq!(format_kbps(11290), "11,290 kbps");
    }

    #[test]
    fn parse_format_badge_splits_codec_and_spec() {
        assert_eq!(
            parse_format_badge("flac 24/96"),
            ("FLAC".into(), Some("24/96".into()))
        );
        assert_eq!(parse_format_badge("DSD64"), ("DSD64".into(), None));
        assert_eq!(parse_format_badge(""), (String::new(), None));
    }

    #[test]
    fn format_track_spec_matches_codec_conventions() {
        assert_eq!(
            format_track_spec("FLAC 24/96", Some(2840)),
            ("FLAC".into(), Some("24/96 · 2,840 kbps".into()))
        );
        assert_eq!(
            format_track_spec("WAV 16/44.1", Some(1411)),
            ("WAV".into(), Some("16/44.1 · 1,411 kbps".into()))
        );
        assert_eq!(
            format_track_spec("DSD64", Some(5645)),
            ("DSD64".into(), Some("5,645 kbps".into()))
        );
        assert_eq!(
            format_track_spec("MP3 44.1 kHz", Some(320)),
            ("MP3".into(), Some("320 kbps".into()))
        );
        assert_eq!(
            format_track_spec("MP3 44.1 kHz", None),
            ("MP3".into(), Some("44.1 kHz".into()))
        );
    }

    #[test]
    fn tone_for_codec_maps_expected_families() {
        assert_eq!(tone_for_codec("DSD64"), BadgeTone::Dsd);
        assert_eq!(tone_for_codec("DSD256"), BadgeTone::Dsd);
        assert_eq!(tone_for_codec("WAV"), BadgeTone::Pcm);
        assert_eq!(tone_for_codec("AIFF"), BadgeTone::Pcm);
        assert_eq!(tone_for_codec("FLAC"), BadgeTone::Lossless);
        assert_eq!(tone_for_codec("ALAC"), BadgeTone::Lossless);
        assert_eq!(tone_for_codec("MP3"), BadgeTone::Lossy);
        assert_eq!(tone_for_codec("AAC"), BadgeTone::Lossy);
        assert_eq!(tone_for_codec("OGG"), BadgeTone::Lossy);
        assert_eq!(tone_for_codec("OPUS"), BadgeTone::Lossy);
    }
}
