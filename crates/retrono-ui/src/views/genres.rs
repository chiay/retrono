use super::empty_state;
use crate::theme::Palette;
use gpui_kit::*;
use retrono_core::GenreSummary;

pub fn render_genres(genres: &[GenreSummary], palette: Palette) -> impl IntoElement {
    if genres.is_empty() {
        return empty_state(
            "No Genres Yet",
            "Genre tags from your indexed files will appear here.",
            palette,
        )
        .into_any_element();
    }

    let mut grid = div().flex().flex_wrap().gap_3();
    for g in genres {
        grid = grid.child(
            div()
                .flex()
                .flex_col()
                .w(px(200.0))
                .p_4()
                .gap_1()
                .rounded_lg()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(g.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(format!("{} albums · {} tracks", g.album_count, g.track_count)),
                ),
        );
    }

    div()
        .id("view-genres")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p_6()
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
