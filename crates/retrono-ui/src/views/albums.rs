use super::{album_card, empty_state};
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName,
    component::{scroll::ScrollableElement as _, tooltip::Tooltip},
    prelude::FluentBuilder,
    *,
};
use retrono_core::AlbumSummary;
use std::sync::Arc;

pub fn render_albums(
    albums: Arc<[AlbumSummary]>,
    play_across_albums: bool,
    scroll_handle: &UniformListScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_toggle_play_across_albums: impl Fn(&mut Window, &mut App) + 'static,
    on_open_album: impl Fn(i64, &mut Window, &mut App) + Send + Sync + Clone + 'static,
) -> impl IntoElement {
    if albums.is_empty() {
        return empty_state(
            "No Albums Yet",
            "Add a music folder in Home or Settings to browse your album collection.",
            palette,
        )
        .into_any_element();
    }

    let grid = layout.album_grid();
    let cols = grid.cols;
    let card_w = grid.card_w;
    let gap = grid.gap;
    let pad = layout.page_pad();
    let count = albums.len();
    let rows = count.div_ceil(cols);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .px(px(pad))
        .pb(px(pad))
        .pt_2()
        .gap_4()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_3()
                        .child(
                            div()
                                .text_2xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child("Albums"),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(palette.text_secondary)
                                .child(format!("{count}")),
                        ),
                )
                .child({
                    let fg = if play_across_albums {
                        rgb(0xFFFFFF)
                    } else {
                        palette.text_secondary
                    };
                    div()
                        .id("alb-play-across")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2p5()
                        .py_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .tooltip(|w, cx| {
                            Tooltip::new(
                                "Continue sequentially across albums in Albums view order (disables Shuffle & Local Radio; wraps to first album when Repeat All is on)",
                            )
                            .build(w, cx)
                        })
                        .when(play_across_albums, |el| {
                            el.bg(palette.accent_primary)
                                .border_1()
                                .border_color(palette.focus_ring)
                                .text_color(fg)
                        })
                        .when(!play_across_albums, |el| {
                            el.bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .text_color(fg)
                                .hover(|s| s.bg(palette.bg_hover))
                        })
                        .on_click(move |_, w, cx| on_toggle_play_across_albums(w, cx))
                        .child(icon(IconName::Disc3, 13.0, fg))
                        .child("Play Across Albums")
                }),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    uniform_list("albums-grid", rows, move |range, _, _| {
                        range
                            .map(|row_idx| {
                                let start = row_idx * cols;
                                let end = (start + cols).min(albums.len());
                                let mut row = div().flex().w_full().gap(px(gap)).pb(px(gap));
                                for i in start..end {
                                    row = row.child(album_card(
                                        ("album", i).into(),
                                        &albums[i],
                                        card_w,
                                        palette,
                                        on_open_album.clone(),
                                    ));
                                }
                                row
                            })
                            .collect()
                    })
                    .track_scroll(scroll_handle)
                    .size_full(),
                )
                .vertical_scrollbar(scroll_handle),
        )
        .into_any_element()
}
