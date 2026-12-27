use super::{empty_state, fmt_duration};
use crate::{
    format_badge::render_split_format_badge,
    layout::LayoutMetrics,
    theme::Palette,
};
use gpui_kit::{component::scroll::ScrollableElement as _, prelude::FluentBuilder, *};
use retrono_core::TrackRow;
use std::path::PathBuf;
use std::sync::Arc;

pub fn render_tracks(
    tracks: Arc<[TrackRow]>,
    paths: Arc<[PathBuf]>,
    scroll_handle: &UniformListScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_play: impl Fn(Arc<[PathBuf]>, usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if tracks.is_empty() {
        return empty_state(
            "No Tracks Yet",
            "Add a music folder in Home or Settings to browse your tracks.",
            palette,
        )
        .into_any_element();
    }

    let (show_album, show_format, col_num, col_artist, col_album, col_format, col_time) =
        if layout.content_w >= 980.0 {
            (true, true, 36.0, 168.0, 168.0, 176.0, 56.0)
        } else if layout.content_w >= 740.0 {
            (true, false, 36.0, 156.0, 156.0, 0.0, 54.0)
        } else {
            (false, false, 32.0, 136.0, 0.0, 0.0, 52.0)
        };
    let pad = layout.page_pad();
    let count = tracks.len();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .px(px(pad))
        .pb(px(pad))
        .pt_2()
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
                        .child(format!("{count}")),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .w_full()
                .min_w_0()
                .h(px(28.0))
                .px_3()
                .gap_3()
                .border_b_1()
                .border_color(palette.border_subtle)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child(
                    div()
                        .w(px(col_num))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .text_right()
                        .child("#"),
                )
                .child(div().flex_1().min_w_0().overflow_hidden().child("Title"))
                .child(
                    div()
                        .w(px(col_artist))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child("Artist"),
                )
                .when(show_album, |el| {
                    el.child(
                        div()
                            .w(px(col_album))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child("Album"),
                    )
                })
                .when(show_format, |el| {
                    el.child(
                        div()
                            .w(px(col_format))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child("Format"),
                    )
                })
                .child(
                    div()
                        .w(px(col_time))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .text_right()
                        .child("Time"),
                ),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    uniform_list("tracks-list", count, move |range, _, _| {
                range
                    .map(|idx| {
                        let t = &tracks[idx];
                        let cb = on_play.clone();
                        let queue_paths = paths.clone();
                        div()
                            .id(("track-row", idx))
                            .flex()
                            .items_center()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .h(px(38.0))
                            .px_3()
                            .gap_3()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_sm()
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| cb(queue_paths.clone(), idx, w, cx))
                            .child(
                                div()
                                    .w(px(col_num))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .text_right()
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
                                    .overflow_hidden()
                                    .truncate()
                                    .text_color(palette.text_primary)
                                    .child(t.title.clone()),
                            )
                            .child(
                                div()
                                    .w(px(col_artist))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .truncate()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(t.artist_name.clone()),
                            )
                            .when(show_album, |el| {
                                el.child(
                                    div()
                                        .w(px(col_album))
                                        .flex_shrink_0()
                                        .overflow_hidden()
                                        .truncate()
                                        .text_xs()
                                        .text_color(palette.text_secondary)
                                        .child(t.album_title.clone()),
                                )
                            })
                            .when(show_format, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .w(px(col_format))
                                        .flex_shrink_0()
                                        .overflow_hidden()
                                        .child(render_split_format_badge(
                                            &t.format_badge,
                                            t.bitrate_kbps,
                                            palette,
                                        )),
                                )
                            })
                            .child(
                                div()
                                    .w(px(col_time))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .text_right()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(fmt_duration(t.duration_secs)),
                            )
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
