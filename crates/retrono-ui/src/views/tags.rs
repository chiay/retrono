use super::{fmt_duration, render_album_grid_rows};
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName,
    component::{input::{Input, InputState}, scroll::ScrollableElement as _},
    prelude::FluentBuilder,
    *,
};
use retrono_core::{AlbumSummary, TagSummary, TrackRow};
use std::path::PathBuf;
use std::sync::Arc;

#[allow(clippy::too_many_arguments)]
pub fn render_tags(
    tags: &[TagSummary],
    selected_tag: Option<i64>,
    tagged_albums: &[AlbumSummary],
    tagged_tracks: Arc<[TrackRow]>,
    tracks_scroll: &UniformListScrollHandle,
    new_tag_input: &Entity<InputState>,
    layout: LayoutMetrics,
    palette: Palette,
    on_create: impl Fn(&mut Window, &mut App) + 'static,
    on_select: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_delete: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_open_album: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_play: impl Fn(Arc<[PathBuf]>, usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let mut chip_row = div().flex().flex_wrap().items_center().gap_2();
    for (i, tg) in tags.iter().enumerate() {
        let active = selected_tag == Some(tg.id);
        let id = tg.id;
        let cb_sel = on_select.clone();
        let cb_del = on_delete.clone();
        chip_row = chip_row.child(
            div()
                .id(("tg-chip", i))
                .flex()
                .items_center()
                .max_w_full()
                .overflow_hidden()
                .gap_1()
                .pl_3()
                .pr_1()
                .py_0p5()
                .rounded_full()
                .cursor_pointer()
                .text_xs()
                .when(active, |el| {
                    el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
                })
                .when(!active, |el| {
                    el.bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_color(palette.text_primary)
                        .hover(|s| s.bg(palette.bg_hover))
                })
                .on_click(move |_, w, cx| cb_sel(id, w, cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("#{} ({})", tg.name, tg.item_count)),
                )
                .child(
                    div()
                        .id(("tg-del", i))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(22.0))
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(if active {
                                rgba(0xFFFFFF33)
                            } else {
                                rgba(0x00000022)
                            })
                        })
                        .on_click(move |_, w, cx| {
                            cx.stop_propagation();
                            cb_del(id, w, cx);
                        })
                        .child(icon(
                            IconName::X,
                            11.0,
                            if active {
                                rgb(0xFFFFFF)
                            } else {
                                palette.text_secondary
                            },
                        )),
                ),
        );
    }

    let pad = layout.page_pad();
    let albums_grid = render_album_grid_rows(
        "tg-alb",
        tagged_albums,
        layout.album_grid(),
        palette,
        on_open_album,
    );

    let has_tracks = !tagged_tracks.is_empty();
    let track_count = tagged_tracks.len();
    let paths: Arc<[PathBuf]> = Arc::from(
        tagged_tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
    );
    let track_list_h = ((track_count as f32) * 34.0).clamp(68.0, 420.0);
    let track_list = uniform_list("tg-tracks-list", track_count, move |range, _, _| {
        range
            .map(|i| {
                let t = &tagged_tracks[i];
                let cb = on_play.clone();
                let q = paths.clone();
                div()
                    .id(("tg-tr", i))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .min_w_0()
                    .h(px(34.0))
                    .gap_3()
                    .px_3()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.bg_hover))
                    .on_click(move |_, w, cx| cb(q.clone(), i, w, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(palette.text_primary)
                            .child(t.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(fmt_duration(t.duration_secs)),
                    )
            })
            .collect()
    })
    .size_full()
    .track_scroll(tracks_scroll);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .gap_5()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.text_primary)
                        .child("Tags"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(200.0))
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .child(Input::new(new_tag_input).appearance(false)),
                        )
                        .child(
                            div()
                                .id("tg-create")
                                .px_3()
                                .py_1p5()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(palette.accent_primary)
                                .text_xs()
                                .text_color(rgb(0xFFFFFF))
                                .on_click(move |_, w, cx| on_create(w, cx))
                                .child("Add Tag"),
                        ),
                ),
        )
        .child(if tags.is_empty() {
            div()
                .flex_shrink_0()
                .text_sm()
                .text_color(palette.text_secondary)
                .child("Create a tag above, then attach it to albums inside Album Detail.")
                .into_any_element()
        } else {
            chip_row.flex_shrink_0().into_any_element()
        })
        .when(!tagged_albums.is_empty(), |el| {
            el.child(div().flex_shrink_0().child(albums_grid))
        })
        .when(has_tracks, |el| {
            el.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .w_full()
                    .h(px(track_list_h))
                    .child(track_list)
                    .vertical_scrollbar(tracks_scroll),
            )
        })
        .overflow_y_scrollbar()
        .id("view-tags")
}
