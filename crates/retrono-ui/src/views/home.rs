use super::{artwork_box, fmt_total_hours, render_album_grid_rows};
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName, component::scroll::ScrollableElement as _, prelude::FluentBuilder, *,
};
use retrono_core::{DailyMix, LibrarySnapshot};

pub fn render_home(
    lib: &LibrarySnapshot,
    daily_mixes: &[DailyMix],
    layout: LayoutMetrics,
    palette: Palette,
    on_add_folder: impl Fn(&mut Window, &mut App) + 'static,
    on_rescan: impl Fn(&mut Window, &mut App) + 'static,
    on_open_album: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_play_mix: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let pad = layout.hero_pad();
    let recent_row = render_album_grid_rows(
        "home-recent",
        &lib.recent_albums,
        layout.album_grid_in(pad),
        palette,
        on_open_album,
    );
    let mix_grid = layout.card_grid(pad, 12.0, 230.0, 190.0, 320.0, 1, 4);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .gap_6()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.text_primary)
                        .child("Home"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(action_btn("home-add", IconName::FolderOpen, "Add Folder", true, palette, on_add_folder))
                        .child(action_btn("home-scan", IconName::Radio, "Rescan", false, palette, on_rescan)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_wrap()
                .gap_3()
                .child(stat_card("Albums", lib.stats.albums.to_string(), palette))
                .child(stat_card("Tracks", lib.stats.tracks.to_string(), palette))
                .child(stat_card("Artists", lib.stats.artists.to_string(), palette))
                .child(stat_card("Genres", lib.stats.genres.to_string(), palette))
                .child(stat_card(
                    "Duration",
                    fmt_total_hours(lib.stats.total_duration_secs),
                    palette,
                )),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Recently Added"),
                )
                .child(if lib.recent_albums.is_empty() {
                    div()
                        .p_6()
                        .rounded_lg()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_sm()
                        .text_color(palette.text_secondary)
                        .child("Add a music folder to index your local FLAC, WAV, ALAC, MP3, OGG, or DSD library.")
                        .into_any_element()
                } else {
                    recent_row.into_any_element()
                }),
        )
        .when(!daily_mixes.is_empty(), |el| {
            let mut mix_row = div().flex().flex_wrap().gap_3();
            for (i, m) in daily_mixes.iter().enumerate() {
                let id = m.id.clone();
                let cb = on_play_mix.clone();
                mix_row = mix_row.child(
                    div()
                        .id(("home-mix", i))
                        .flex()
                        .items_center()
                        .gap_3()
                        .w(px(mix_grid.card_w))
                        .p_3()
                        .rounded_lg()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| cb(id.clone(), w, cx))
                        .child(artwork_box(m.artwork_path.as_deref(), 48.0, false, palette))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .truncate()
                                        .child(m.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(palette.text_secondary)
                                        .truncate()
                                        .child(m.subtitle.clone()),
                                ),
                        ),
                );
            }
            el.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Daily Mixes"),
                    )
                    .child(mix_row),
            )
        })
        .overflow_y_scrollbar()
        .id("view-home")
}

fn stat_card(label: &'static str, value: String, palette: Palette) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(120.0))
        .p_4()
        .gap_1()
        .rounded_lg()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(label),
        )
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child(value),
        )
}

fn action_btn(
    id: &'static str,
    ico: IconName,
    label: &'static str,
    primary: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if primary {
        rgb(0xFFFFFF)
    } else {
        palette.text_primary
    };
    let bg = if primary {
        palette.accent_primary
    } else {
        palette.bg_surface
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1p5()
        .px_3()
        .py_1p5()
        .rounded_md()
        .cursor_pointer()
        .bg(bg)
        .border_1()
        .border_color(if primary {
            palette.accent_primary
        } else {
            palette.border_subtle
        })
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .on_click(move |_, w, cx| on_click(w, cx))
        .child(icon(ico, 13.0, fg))
        .child(label)
}
