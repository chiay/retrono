use super::{artwork_box, empty_state, fmt_duration};
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName, component::scroll::ScrollableElement as _, prelude::FluentBuilder, *,
};
use retrono_core::{WorkDetail, WorkSummary};
use std::path::PathBuf;
use std::sync::Arc;

pub fn render_compositions(
    works: Arc<[WorkSummary]>,
    scroll_handle: &UniformListScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_open_work: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if works.is_empty() {
        return empty_state(
            "No Compositions Yet",
            "Works and movements are automatically grouped from classical tags or titles.",
            palette,
        )
        .into_any_element();
    }

    let count = works.len();
    let list_el = uniform_list("works-list", count, move |range, _, _| {
        range
            .map(|i| {
                let w = &works[i];
                let wid = w.id;
                let cb = on_open_work.clone();
                let sub = [
                    Some(w.composer_name.clone()),
                    w.catalog_no.clone(),
                    w.musical_key.clone(),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");

                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .min_w_0()
                    .h(px(64.0))
                    .pb_2()
                    .child(
                        div()
                            .id(("work-row", i))
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .h_full()
                            .min_w_0()
                            .gap_3()
                            .px_3()
                            .rounded_md()
                            .bg(palette.bg_surface)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| cb(wid, w, cx))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .child(icon(IconName::BookOpen, 15.0, palette.accent_primary)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(palette.text_primary)
                                                    .truncate()
                                                    .child(w.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(palette.text_secondary)
                                                    .truncate()
                                                    .child(sub),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(format!("{} perf", w.performance_count)),
                            ),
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
        .p(px(layout.page_pad()))
        .gap_4()
        .child(
            div()
                .flex_shrink_0()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Compositions"),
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

pub fn render_work_detail(
    detail: &WorkDetail,
    layout: LayoutMetrics,
    palette: Palette,
    on_open_album: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_play: impl Fn(Arc<[PathBuf]>, usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let w = &detail.summary;
    let meta = [
        Some(w.composer_name.clone()),
        w.catalog_no.clone(),
        w.musical_key.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");

    let mut perfs = div().flex().flex_col().gap_4();
    for (pi, p) in detail.performances.iter().enumerate() {
        let paths: Arc<[PathBuf]> = Arc::from(
            p.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
        );
        let cb_play_all = on_play.clone();
        let play_all_paths = paths.clone();
        let cb_alb = on_open_album.clone();
        let album_id = p.album_id;
        let perf_meta = [
            p.conductor.clone(),
            p.ensemble.clone(),
            p.recording_year.map(|y| y.to_string()),
            Some(p.format_badge.clone()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");

        let mut rows = div().flex().flex_col().gap_0p5();
        for (ti, t) in p.tracks.iter().enumerate() {
            let cb_t = on_play.clone();
            let q = paths.clone();
            rows = rows.child(
                div()
                    .id(("wk-tr", (pi << 20) | (ti & 0xF_FFFF)))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .px_2p5()
                    .py_1p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.bg_hover))
                    .on_click(move |_, w, cx| cb_t(q.clone(), ti, w, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_primary)
                            .child(t.movement_title.clone().unwrap_or_else(|| t.title.clone())),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(fmt_duration(t.duration_secs)),
                    ),
            );
        }

        perfs = perfs.child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .p_4()
                .gap_3()
                .rounded_lg()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_3()
                                .child(artwork_box(p.artwork_path.as_deref(), 52.0, false, palette))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .id(("wk-alb", pi))
                                                .truncate()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.accent_primary)
                                                .cursor_pointer()
                                                .on_click(move |_, w, cx| cb_alb(album_id, w, cx))
                                                .child(p.album_title.clone()),
                                        )
                                        .when(!perf_meta.is_empty(), |el| {
                                            el.child(
                                                div()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(palette.text_secondary)
                                                    .child(perf_meta),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .id(("wk-play", pi))
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap_1()
                                .px_3()
                                .py_1p5()
                                .rounded_full()
                                .cursor_pointer()
                                .bg(palette.accent_primary)
                                .text_xs()
                                .text_color(rgb(0xFFFFFF))
                                .on_click(move |_, w, cx| {
                                    if !play_all_paths.is_empty() {
                                        cb_play_all(play_all_paths.clone(), 0, w, cx);
                                    }
                                })
                                .child(icon(IconName::Play, 12.0, rgb(0xFFFFFF)))
                                .child("Play"),
                        ),
                )
                .child(rows),
        );
    }

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(layout.hero_pad()))
        .gap_5()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.text_primary)
                        .child(w.title.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.text_secondary)
                        .child(meta),
                ),
        )
        .child(perfs.flex_shrink_0())
        .overflow_y_scrollbar()
        .id("view-work-detail")
}
