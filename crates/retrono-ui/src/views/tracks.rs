use super::{empty_state, fmt_duration};
use crate::theme::Palette;
use gpui_kit::*;
use retrono_core::TrackRow;
use std::path::PathBuf;
use std::sync::Arc;

pub fn render_tracks(
    tracks: &[TrackRow],
    palette: Palette,
    on_play: impl Fn(Vec<PathBuf>, usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if tracks.is_empty() {
        return empty_state(
            "No Tracks Yet",
            "Add a music folder in Home or Settings to browse your tracks.",
            palette,
        )
        .into_any_element();
    }

    let data: Arc<[TrackRow]> = Arc::from(tracks);
    let paths: Arc<[PathBuf]> = Arc::from(tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>());

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p_6()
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
                        .child("Tracks"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.text_secondary)
                        .child(format!("{}", tracks.len())),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .h(px(28.0))
                .px_3()
                .gap_3()
                .border_b_1()
                .border_color(palette.border_subtle)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child(div().w(px(36.0)).child("#"))
                .child(div().flex_1().child("Title"))
                .child(div().w(px(200.0)).child("Artist"))
                .child(div().w(px(200.0)).child("Album"))
                .child(div().w(px(96.0)).child("Format"))
                .child(div().w(px(56.0)).text_right().child("Time")),
        )
        .child(
            uniform_list("tracks-list", data.len(), move |range, _, _| {
                range
                    .map(|idx| {
                        let t = &data[idx];
                        let cb = on_play.clone();
                        let queue_paths = paths.clone();
                        div()
                            .id(("track-row", idx))
                            .flex()
                            .items_center()
                            .h(px(38.0))
                            .px_3()
                            .gap_3()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_sm()
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| cb(queue_paths.to_vec(), idx, w, cx))
                            .child(
                                div()
                                    .w(px(36.0))
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(if t.track_no > 0 {
                                        t.track_no.to_string()
                                    } else {
                                        "—".into()
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(palette.text_primary)
                                    .child(t.title.clone()),
                            )
                            .child(
                                div()
                                    .w(px(200.0))
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(t.artist_name.clone()),
                            )
                            .child(
                                div()
                                    .w(px(200.0))
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(t.album_title.clone()),
                            )
                            .child(
                                div()
                                    .w(px(96.0))
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .truncate()
                                    .child(t.format_badge.clone()),
                            )
                            .child(
                                div()
                                    .w(px(56.0))
                                    .text_right()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(fmt_duration(t.duration_secs)),
                            )
                    })
                    .collect()
            })
            .flex_1()
            .min_h_0(),
        )
        .into_any_element()
}
