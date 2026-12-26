use super::{artwork_box, empty_state, fmt_duration};
use crate::{layout::LayoutMetrics, theme::Palette};
use gpui_kit::{component::scroll::ScrollableElement as _, prelude::FluentBuilder, *};
use retrono_core::HistoryEntry;
use std::path::PathBuf;
use std::sync::Arc;

pub fn render_history(
    entries: Arc<[HistoryEntry]>,
    scroll_handle: &UniformListScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_play: impl Fn(Arc<[PathBuf]>, usize, &mut Window, &mut App) + Clone + 'static,
    on_clear: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    if entries.is_empty() {
        return empty_state(
            "No Play History Yet",
            "Tracks you play are recorded here for the active profile.",
            palette,
        )
        .into_any_element();
    }

    let show_album = layout.content_w >= 740.0;
    let artist_w = if layout.content_w >= 960.0 { 180.0 } else { 136.0 };
    let album_w = if layout.content_w >= 960.0 { 180.0 } else { 140.0 };
    let pad = layout.page_pad();
    let count = entries.len();
    let paths: Arc<[PathBuf]> = Arc::from(entries.iter().map(|e| e.path.clone()).collect::<Vec<_>>());

    let list_el = uniform_list("hist-list", count, move |range, _, _| {
        range
            .map(|idx| {
                let h = &entries[idx];
                let q = paths.clone();
                let cb = on_play.clone();
                div()
                    .id(("hist-row", idx))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .w_full()
                    .min_w_0()
                    .h(px(44.0))
                    .px_3()
                    .gap_3()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.bg_hover))
                    .on_click(move |_, w, cx| cb(q.clone(), idx, w, cx))
                    .child(artwork_box(h.artwork_path.as_deref(), 32.0, false, palette))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .text_sm()
                            .text_color(palette.text_primary)
                            .child(h.title.clone()),
                    )
                    .child(
                        div()
                            .w(px(artist_w))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(h.artist_name.clone()),
                    )
                    .when(show_album, |el| {
                        el.child(
                            div()
                                .w(px(album_w))
                                .flex_shrink_0()
                                .overflow_hidden()
                                .truncate()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .child(h.album_title.clone()),
                        )
                    })
                    .child(
                        div()
                            .w(px(56.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(fmt_duration(h.duration_secs)),
                    )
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
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.text_primary)
                        .child("History"),
                )
                .child(
                    div()
                        .id("hist-clear")
                        .px_3()
                        .py_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| on_clear(w, cx))
                        .child("Clear History"),
                ),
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
