use super::{album_card, artwork_box, fmt_duration};
use crate::theme::Palette;
use gpui_kit::*;
use retrono_core::ArtistDetail;
use std::path::PathBuf;

pub fn render_artist_detail(
    detail: &ArtistDetail,
    palette: Palette,
    on_open_album: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_play: impl Fn(Vec<PathBuf>, usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let artist = &detail.summary;
    let mut albums_grid = div().flex().flex_wrap().gap_3();
    for (idx, album) in detail.albums.iter().enumerate() {
        albums_grid = albums_grid.child(album_card(
            ("art-album", idx).into(),
            album,
            172.0,
            palette,
            on_open_album.clone(),
        ));
    }

    let paths: Vec<PathBuf> = detail.tracks.iter().map(|t| t.path.clone()).collect();
    let mut tracks = div().flex().flex_col().gap_0p5();
    for (idx, t) in detail.tracks.iter().take(25).enumerate() {
        let cb = on_play.clone();
        let q = paths.clone();
        tracks = tracks.child(
            div()
                .id(("art-track", idx))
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
                        .w(px(200.0))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .truncate()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(t.album_title.clone()),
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

    div()
        .id("view-artist-detail")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p_8()
        .gap_6()
        .child(
            div()
                .flex()
                .items_center()
                .gap_5()
                .child(artwork_box(artist.artwork_path.as_deref(), 120.0, true, palette))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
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
        .child(
            div()
                .flex()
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
}
