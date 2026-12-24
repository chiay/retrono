use super::{artwork_box, empty_state};
use crate::theme::Palette;
use gpui_kit::*;
use retrono_core::ArtistSummary;
use std::sync::Arc;

const COLS: usize = 5;

pub fn render_artists(
    artists: &[ArtistSummary],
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

    let data: Arc<[ArtistSummary]> = Arc::from(artists);
    let rows = data.len().div_ceil(COLS);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p_6()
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
                        .child(format!("{}", artists.len())),
                ),
        )
        .child(
            uniform_list("artists-grid", rows, move |range, _, _| {
                range
                    .map(|row_idx| {
                        let start = row_idx * COLS;
                        let end = (start + COLS).min(data.len());
                        let mut row = div().flex().w_full().gap_3().pb_3();
                        for i in start..end {
                            let a = &data[i];
                            let id = a.id;
                            let cb = on_open_artist.clone();
                            row = row.child(
                                div()
                                    .id(("artist", i))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .w(px(164.0))
                                    .p_3()
                                    .gap_2()
                                    .rounded_lg()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.bg_hover))
                                    .on_click(move |_, w, cx| cb(id, w, cx))
                                    .child(artwork_box(a.artwork_path.as_deref(), 120.0, true, palette))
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
            .w_full()
            .flex_1()
            .min_h_0(),
        )
        .into_any_element()
}
