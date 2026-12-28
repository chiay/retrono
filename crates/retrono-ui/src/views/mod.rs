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

use crate::{
    format_badge::render_album_badges,
    icons::icon,
    layout::GridLayout,
    theme::Palette,
};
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

fn default_artwork_content(size_px: f32, rounded_full: bool, palette: Palette) -> impl IntoElement {
    let icon_name = if rounded_full {
        IconName::Users
    } else {
        IconName::Music
    };
    if size_px < 56.0 {
        let inner_size = (size_px * 0.76).max(20.0);
        let icon_size = (size_px * 0.40).max(14.0);
        div()
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .bg(palette.bg_sidebar)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(inner_size))
                    .rounded_full()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_popover)
                    .child(icon(icon_name, icon_size, palette.accent_text)),
            )
            .into_any_element()
    } else {
        let disc_size = (size_px * 0.74).max(36.0);
        let groove_size = (size_px * 0.56).max(26.0);
        let label_size = (size_px * 0.34).max(18.0);
        let icon_size = (size_px * 0.16).max(14.0);
        div()
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .bg(palette.bg_sidebar)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(disc_size))
                    .rounded_full()
                    .bg(palette.bg_base)
                    .border_1()
                    .border_color(palette.border_popover)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(groove_size))
                            .rounded_full()
                            .border_1()
                            .border_color(palette.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(label_size))
                                    .rounded_full()
                                    .bg(palette.bg_surface)
                                    .border_1()
                                    .border_color(palette.accent_primary)
                                    .child(icon(icon_name, icon_size, palette.accent_text)),
                            ),
                    ),
            )
            .into_any_element()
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
        .bg(palette.bg_sidebar)
        .border_1()
        .border_color(palette.border_subtle)
        .overflow_hidden();
    let base = if rounded_full {
        base.rounded_full()
    } else {
        base.rounded_md()
    };

    if let Some(p) = path.filter(|p| !p.as_os_str().is_empty()) {
        base.child(
            img(p.to_path_buf())
                .size_full()
                .object_fit(ObjectFit::Cover)
                .with_loading(move || {
                    default_artwork_content(size_px, rounded_full, palette).into_any_element()
                })
                .with_fallback(move || {
                    default_artwork_content(size_px, rounded_full, palette).into_any_element()
                }),
        )
    } else {
        base.child(default_artwork_content(size_px, rounded_full, palette))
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
        (None, false) => String::new(),
    };

    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_shrink_0()
        .overflow_hidden()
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
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .min_w_0()
                .gap_1p5()
                .overflow_hidden()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(meta),
                )
                .child(render_album_badges(
                    ("alb-badge", album.id as usize),
                    album,
                    true,
                    palette,
                )),
        )
}

pub fn render_album_grid_rows(
    id_prefix: &'static str,
    albums: &[AlbumSummary],
    grid: GridLayout,
    palette: Palette,
    on_open: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let mut container = div().flex().flex_col().w_full().gap(px(grid.gap));
    for (row_idx, chunk) in albums.chunks(grid.cols.max(1)).enumerate() {
        let mut row = div().flex().w_full().gap(px(grid.gap));
        for (col_idx, album) in chunk.iter().enumerate() {
            let idx = row_idx * grid.cols.max(1) + col_idx;
            row = row.child(album_card(
                (id_prefix, idx).into(),
                album,
                grid.card_w,
                palette,
                on_open.clone(),
            ));
        }
        container = container.child(row);
    }
    container
}

pub const CC_BY_SA_4_URL: &str = "https://creativecommons.org/licenses/by-sa/4.0/";
pub const OPRA_REPO_URL: &str = "https://github.com/opra-project/OPRA";

pub fn wikipedia_article_url(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return "https://en.wikipedia.org/".to_string();
    }
    let mut encoded = String::with_capacity(trimmed.len());
    for byte in trimmed.replace(' ', "_").bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            b => {
                use std::fmt::Write;
                let _ = write!(encoded, "%{b:02X}");
            }
        }
    }
    format!("https://en.wikipedia.org/wiki/{encoded}")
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
