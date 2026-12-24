use super::{album_card, empty_state};
use crate::theme::Palette;
use gpui_kit::*;
use retrono_core::AlbumSummary;
use std::sync::Arc;

const COLS: usize = 5;

pub fn render_albums(
    albums: &[AlbumSummary],
    palette: Palette,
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

    let data: Arc<[AlbumSummary]> = Arc::from(albums);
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
                        .child("Albums"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.text_secondary)
                        .child(format!("{}", albums.len())),
                ),
        )
        .child(
            uniform_list("albums-grid", rows, move |range, _, _| {
                range
                    .map(|row_idx| {
                        let start = row_idx * COLS;
                        let end = (start + COLS).min(data.len());
                        let mut row = div().flex().w_full().gap_3().pb_3();
                        for i in start..end {
                            row = row.child(album_card(
                                ("album", i).into(),
                                &data[i],
                                182.0,
                                palette,
                                on_open_album.clone(),
                            ));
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
