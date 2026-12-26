use super::empty_state;
use crate::{layout::LayoutMetrics, theme::Palette};
use gpui_kit::{component::scroll::ScrollableElement as _, *};
use retrono_core::GenreSummary;

pub fn render_genres(
    genres: &[GenreSummary],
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
    let mut grid = div().flex().flex_col().flex_shrink_0().w_full().gap(px(grid_cfg.gap));
    for (ci, chunk) in genres.chunks(cols).enumerate() {
        let mut row = div().flex().flex_shrink_0().w_full().gap(px(grid_cfg.gap));
        for (gi, g) in chunk.iter().enumerate() {
            let idx = ci * cols + gi;
            let name = g.name.clone();
            let cb = on_select_genre.clone();
            row = row.child(
                div()
                    .id(("gn-card", idx))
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
        grid = grid.child(row);
    }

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
        .child(grid)
        .overflow_y_scrollbar()
        .id("view-genres")
        .into_any_element()
}
