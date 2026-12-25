pub mod album_detail;
pub mod albums;
pub mod artist_detail;
pub mod artists;
pub mod composers;
pub mod compositions;
pub mod dsp;
pub mod dsp_eq_canvas;
pub mod focus_bar;
pub mod folders;
pub mod genres;
pub mod history;
pub mod home;
pub mod listen_later;
pub mod live_radio;
pub mod now_playing;
pub mod playlists;
pub mod search;
pub mod settings;
pub mod tags;
pub mod tracks;

use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, *};
use retrono_core::AlbumSummary;
use std::path::Path;

pub fn fmt_duration(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

pub fn fmt_total_hours(secs: u64) -> String {
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

pub fn artwork_box(
    path: Option<&Path>,
    size_px: f32,
    rounded_full: bool,
    palette: Palette,
) -> impl IntoElement {
    let base = div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .flex_shrink_0()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .overflow_hidden();
    let base = if rounded_full {
        base.rounded_full()
    } else {
        base.rounded_md()
    };

    if let Some(p) = path {
        base.child(
            img(p.to_path_buf())
                .size_full()
                .object_fit(ObjectFit::Cover),
        )
    } else {
        base.child(icon(IconName::Disc3, (size_px * 0.36).max(16.0), palette.text_secondary))
    }
}

pub fn album_card(
    id: ElementId,
    album: &AlbumSummary,
    card_size: f32,
    palette: Palette,
    on_open: impl Fn(i64, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let album_id = album.id;
    let meta = match (album.year, album.version_count > 1) {
        (Some(y), true) => format!("{y} · {} vers", album.version_count),
        (Some(y), false) => y.to_string(),
        (None, true) => format!("{} vers", album.version_count),
        (None, false) => album.format_badge.clone(),
    };

    div()
        .id(id)
        .flex()
        .flex_col()
        .w(px(card_size))
        .gap_1p5()
        .p_2()
        .rounded_lg()
        .cursor_pointer()
        .hover(|s| s.bg(palette.bg_hover))
        .on_click(move |_, w, cx| on_open(album_id, w, cx))
        .child(artwork_box(
            album.artwork_path.as_deref(),
            card_size - 16.0,
            false,
            palette,
        ))
        .child(
            div()
                .w_full()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .truncate()
                .child(album.title.clone()),
        )
        .child(
            div()
                .w_full()
                .text_xs()
                .text_color(palette.text_secondary)
                .truncate()
                .child(album.artist_name.clone()),
        )
        .child(
            div()
                .w_full()
                .text_xs()
                .text_color(palette.text_secondary)
                .truncate()
                .child(meta),
        )
}

pub fn empty_state(
    title: &'static str,
    subtitle: &'static str,
    palette: Palette,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .flex_1()
        .gap_2()
        .p_8()
        .child(icon(IconName::Disc3, 32.0, palette.text_secondary))
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(
            div()
                .text_sm()
                .text_color(palette.text_secondary)
                .child(subtitle),
        )
}
