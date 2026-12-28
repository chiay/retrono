use super::{artwork_box, empty_state, fmt_duration, render_album_grid_rows};
use crate::{layout::LayoutMetrics, theme::Palette};
use gpui_kit::{component::scroll::ScrollableElement as _, *};
use retrono_core::SearchResults;
use std::path::PathBuf;
use std::sync::Arc;

pub fn render_search_results(
    results: &SearchResults,
    tracks_scroll: &UniformListScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_open_album: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_open_artist: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_play: impl Fn(Arc<[PathBuf]>, usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if results.artists.is_empty() && results.albums.is_empty() && results.tracks.is_empty() {
        if results.query.trim().is_empty() {
            return empty_state(
                "Search Your Library",
                "Type an artist, album, or track title above.",
                palette,
            )
            .into_any_element();
        }
        return empty_state(
            "No Matching Results",
            "Try a different artist, album, or track title.",
            palette,
        )
        .into_any_element();
    }

    let pad = layout.page_pad();
    let artist_col_w = if layout.is_compact() { 130.0 } else { 180.0 };

    let mut content = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .gap_6()
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .min_w_0()
                .truncate()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child(format!("Search: \"{}\"", results.query)),
        );

    if !results.artists.is_empty() {
        let mut row = div().flex().flex_wrap().gap_3();
        for (idx, a) in results.artists.iter().enumerate() {
            let id = a.id;
            let cb = on_open_artist.clone();
            row = row.child(
                div()
                    .id(("sr-artist", idx))
                    .flex()
                    .items_center()
                    .max_w(px(220.0))
                    .overflow_hidden()
                    .gap_2p5()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .cursor_pointer()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .hover(|s| s.bg(palette.bg_hover))
                    .on_click(move |_, w, cx| cb(id, w, cx))
                    .child(artwork_box(a.artwork_path.as_deref(), 36.0, true, palette))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(palette.text_primary)
                            .child(a.name.clone()),
                    ),
            );
        }
        content = content.child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(palette.text_secondary).child("ARTISTS"))
                .child(row),
        );
    }

    if !results.albums.is_empty() {
        let row = render_album_grid_rows(
            "sr-album",
            &results.albums,
            layout.album_grid(),
            palette,
            on_open_album.clone(),
        );
        content = content.child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(palette.text_secondary).child("ALBUMS"))
                .child(row),
        );
    }

    if !results.tracks.is_empty() {
        let tracks_arc: Arc<[retrono_core::TrackRow]> = Arc::from(results.tracks.as_slice());
        let paths: Arc<[PathBuf]> = Arc::from(
            results.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
        );
        let t_count = tracks_arc.len();
        let list_h = ((t_count as f32) * 36.0).clamp(36.0, 420.0);
        let list = uniform_list("sr-tracks-list", t_count, move |range, _, _| {
            range
                .map(|idx| {
                    let t = &tracks_arc[idx];
                    let cb = on_play.clone();
                    let q = paths.clone();
                    div()
                        .id(("sr-track", idx))
                        .flex()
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
                        .child(div().flex_1().min_w_0().truncate().text_sm().text_color(palette.text_primary).child(t.title.clone()))
                        .child(div().w(px(artist_col_w)).flex_shrink_0().overflow_hidden().truncate().text_xs().text_color(palette.text_secondary).child(t.artist_name.clone()))
                        .child(div().flex_shrink_0().text_xs().text_color(palette.text_secondary).child(fmt_duration(t.duration_secs)))
                })
                .collect()
        })
        .size_full()
        .track_scroll(tracks_scroll);
        content = content.child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(palette.text_secondary).child("TRACKS"))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(list_h))
                        .child(list)
                        .vertical_scrollbar(tracks_scroll),
                ),
        );
    }

    content.overflow_y_scrollbar().id("view-search").into_any_element()
}
