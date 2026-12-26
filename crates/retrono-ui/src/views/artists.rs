use super::{artwork_box, empty_state};
use crate::{layout::LayoutMetrics, theme::Palette};
use gpui_kit::{component::scroll::ScrollableElement as _, *};
use retrono_core::ArtistSummary;
use std::sync::Arc;

pub fn render_artists(
    artists: Arc<[ArtistSummary]>,
    scroll_handle: &UniformListScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_open_artist: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if artists.is_empty() {
        return empty_state(
            "No Artists Yet",
            "Add a music folder in Home or Settings to browse your artists.",
            palette,
        )
        .into_any_element();
    }

    let grid = layout.artist_grid();
    let cols = grid.cols;
    let card_w = grid.card_w;
    let avatar_size = (card_w - 40.0).clamp(84.0, 144.0);
    let gap = grid.gap;
    let pad = layout.page_pad();
    let count = artists.len();
    let rows = count.div_ceil(cols);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .gap_4()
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
                        .child("Artists"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.text_secondary)
                        .child(format!("{count}")),
                ),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    uniform_list("artists-grid", rows, move |range, _, _| {
                        range
                            .map(|row_idx| {
                                let start = row_idx * cols;
                                let end = (start + cols).min(artists.len());
                                let mut row = div().flex().w_full().gap(px(gap)).pb(px(gap));
                                for i in start..end {
                                    let a = &artists[i];
                                    let id = a.id;
                                    let cb = on_open_artist.clone();
                                    row = row.child(
                                        div()
                                            .id(("artist", i))
                                            .flex()
                                            .flex_col()
                                            .flex_shrink_0()
                                            .overflow_hidden()
                                            .items_center()
                                            .w(px(card_w))
                                            .p_3()
                                            .gap_2()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(palette.bg_hover))
                                            .on_click(move |_, w, cx| cb(id, w, cx))
                                            .child(artwork_box(a.artwork_path.as_deref(), avatar_size, true, palette))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .text_center()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(palette.text_primary)
                                                    .truncate()
                                                    .child(a.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .text_center()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(palette.text_secondary)
                                                    .child(format!("{} albums · {} tracks", a.album_count, a.track_count)),
                                            ),
                                    );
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
