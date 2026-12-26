use super::empty_state;
use crate::{layout::LayoutMetrics, theme::Palette};
use gpui_kit::{component::scroll::ScrollableElement as _, *};
use retrono_core::GenreSummary;
use std::sync::Arc;

pub fn render_genres(
    genres: Arc<[GenreSummary]>,
    scroll_handle: &UniformListScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_select_genre: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if genres.is_empty() {
        return empty_state(
            "No Genres Yet",
            "Genre tags from your indexed files will appear here.",
            palette,
        )
        .into_any_element();
    }

    let grid_cfg = layout.genre_grid();
    let pad = layout.page_pad();
    let cols = grid_cfg.cols.max(1);
    let card_w = grid_cfg.card_w;
    let gap = grid_cfg.gap;
    let rows = genres.len().div_ceil(cols);

    let list_el = uniform_list("genres-grid", rows, move |range, _, _| {
        range
            .map(|r| {
                let start = r * cols;
                let end = (start + cols).min(genres.len());
                let mut row = div().flex().w_full().gap(px(gap)).pb(px(gap));
                for idx in start..end {
                    let g = &genres[idx];
                    let name = g.name.clone();
                    let cb = on_select_genre.clone();
                    row = row.child(
                        div()
                            .id(("gn-card", idx))
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .w(px(card_w))
                            .p_4()
                            .gap_1()
                            .rounded_lg()
                            .bg(palette.bg_surface)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.bg_hover).border_color(palette.accent_text))
                            .on_click(move |_, w, cx| cb(name.clone(), w, cx))
                            .child(
                                div()
                                    .w_full()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .truncate()
                                    .child(g.name.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(format!("{} albums · {} tracks", g.album_count, g.track_count)),
                            ),
                    );
                }
                row
            })
            .collect()
    })
    .size_full()
    .track_scroll(scroll_handle);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .gap_4()
        .child(
            div()
                .flex_shrink_0()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Genres"),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(list_el)
                .vertical_scrollbar(scroll_handle),
        )
        .into_any_element()
}
