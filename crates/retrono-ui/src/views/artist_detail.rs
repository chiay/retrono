use super::{artwork_box, fmt_duration, render_album_grid_rows};
use crate::{layout::LayoutMetrics, theme::Palette};
use gpui_kit::{component::scroll::ScrollableElement as _, prelude::FluentBuilder, *};
use retrono_core::ArtistDetail;
use std::path::PathBuf;
use std::sync::Arc;

pub fn render_artist_detail(
    detail: &ArtistDetail,
    layout: LayoutMetrics,
    palette: Palette,
    on_open_album: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_open_work: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_play: impl Fn(Arc<[PathBuf]>, usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let artist = &detail.summary;
    let pad = layout.hero_pad();
    let avatar_size = if layout.is_compact() { 92.0 } else { 120.0 };
    let show_album_col = layout.content_w >= 680.0;
    let album_col_w = if layout.content_w >= 960.0 { 200.0 } else { 140.0 };
    let albums_grid = render_album_grid_rows(
        "art-album",
        &detail.albums,
        layout.album_grid_in(pad),
        palette,
        on_open_album.clone(),
    );

    let paths: Arc<[PathBuf]> = Arc::from(
        detail.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
    );
    let mut tracks = div().flex().flex_col().gap_0p5();
    for (idx, t) in detail.tracks.iter().take(25).enumerate() {
        let cb = on_play.clone();
        let q = paths.clone();
        tracks = tracks.child(
            div()
                .id(("art-track", idx))
                .flex()
                .flex_shrink_0()
                .items_center()
                .w_full()
                .min_w_0()
                .h(px(36.0))
                .px_3()
                .gap_3()
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, w, cx| cb(q.clone(), idx, w, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(palette.text_primary)
                        .child(t.title.clone()),
                )
                .when(show_album_col, |el| {
                    el.child(
                        div()
                            .w(px(album_col_w))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(t.album_title.clone()),
                    )
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(fmt_duration(t.duration_secs)),
                ),
        );
    }

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .gap_6()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_5()
                .child(artwork_box(artist.artwork_path.as_deref(), avatar_size, true, palette))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .truncate()
                                .text_3xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child(artist.name.clone()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(palette.text_secondary)
                                .child(format!(
                                    "{} albums · {} tracks",
                                    artist.album_count, artist.track_count
                                )),
                        ),
                ),
        )
        .when_some(detail.bio.clone(), |el, bio| {
            let wiki_url = super::wikipedia_article_url(&artist.name);
            el.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_lg()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.text_secondary)
                            .child(bio),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child("Source:")
                            .child(
                                div()
                                    .id("artist-wiki-link")
                                    .text_color(palette.accent_text)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .on_click(move |_, _, cx| cx.open_url(&wiki_url))
                                    .child("Wikipedia"),
                            )
                            .child("· Licensed under")
                            .child(
                                div()
                                    .id("artist-wiki-license-link")
                                    .text_color(palette.accent_text)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .on_click(|_, _, cx| cx.open_url(super::CC_BY_SA_4_URL))
                                    .child("CC BY-SA 4.0"),
                            ),
                    ),
            )
        })
        .when(!detail.compositions.is_empty(), |el| {
            let mut wr = div().flex().flex_wrap().gap_2();
            for (i, wk) in detail.compositions.iter().enumerate() {
                let wid = wk.id;
                let cb_w = on_open_work.clone();
                wr = wr.child(
                    div()
                        .id(("art-wk", i))
                        .max_w_full()
                        .overflow_hidden()
                        .truncate()
                        .px_3()
                        .py_1p5()
                        .rounded_md()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_xs()
                        .text_color(palette.accent_primary)
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| cb_w(wid, w, cx))
                        .child(wk.title.clone()),
                );
            }
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Compositions"),
                    )
                    .child(wr),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Albums"),
                )
                .child(albums_grid),
        )
        .when(!detail.credits.is_empty(), |el| {
            let mut cr = div().flex().flex_col().gap_1();
            for (i, c) in detail.credits.iter().take(20).enumerate() {
                let aid = c.album_id;
                let cb_a = on_open_album.clone();
                cr = cr.child(
                    div()
                        .id(("art-cr", i))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .px_3()
                        .py_1p5()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| cb_a(aid, w, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(palette.accent_primary)
                                .child(c.album_title.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .child(c.role_name.clone()),
                        ),
                );
            }
            el.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Credits"),
                    )
                    .child(cr),
            )
        })
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Tracks"),
                )
                .child(tracks),
        )
        .overflow_y_scrollbar()
        .id("view-artist-detail")
}
