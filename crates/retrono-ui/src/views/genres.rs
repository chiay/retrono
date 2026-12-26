use super::empty_state;
use crate::{layout::LayoutMetrics, theme::Palette};
use gpui_kit::*;
use retrono_core::GenreSummary;

pub fn render_genres(
    genres: &[GenreSummary],
    layout: LayoutMetrics,
    palette: Palette,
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
    let mut grid = div().flex().flex_col().w_full().gap(px(grid_cfg.gap));
    for chunk in genres.chunks(grid_cfg.cols.max(1)) {
        let mut row = div().flex().w_full().gap(px(grid_cfg.gap));
        for g in chunk {
            row = row.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .w(px(grid_cfg.card_w))
                    .p_4()
                    .gap_1()
                    .rounded_lg()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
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
        grid = grid.child(row);
    }

    div()
        .id("view-genres")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(pad))
        .gap_4()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Genres"),
        )
        .child(grid)
        .into_any_element()
}
