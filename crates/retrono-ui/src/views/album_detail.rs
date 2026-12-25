use super::{artwork_box, fmt_duration};
use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, prelude::FluentBuilder, *};
use retrono_core::{AlbumDetail, TagSummary};
use std::path::PathBuf;

#[allow(clippy::too_many_arguments)]
pub fn render_album_detail(
    detail: &AlbumDetail,
    all_tags: &[TagSummary],
    palette: Palette,
    on_play: impl Fn(Vec<PathBuf>, usize, &mut Window, &mut App) + Clone + 'static,
    on_play_next: impl Fn(Vec<PathBuf>, &mut Window, &mut App) + 'static,
    on_add_queue: impl Fn(Vec<PathBuf>, &mut Window, &mut App) + 'static,
    on_listen_later: impl Fn(i64, &mut Window, &mut App) + 'static,
    on_open_artist: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_open_work: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_toggle_tag: impl Fn(i64, i64, &mut Window, &mut App) + Clone + 'static,
    on_select_version: impl Fn(i64, i64, &mut Window, &mut App) + Clone + 'static,
    on_set_primary: impl Fn(i64, i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let album = &detail.summary;
    let tint = album
        .dominant_rgb
        .map(|[r, g, b]| rgba(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0x38))
        .unwrap_or_else(|| palette.bg_surface.into());

    let all_paths: Vec<PathBuf> = detail.tracks.iter().map(|t| t.path.clone()).collect();
    let play_all_paths = all_paths.clone();
    let next_paths = all_paths.clone();
    let add_q_paths = all_paths.clone();
    let ll_album_id = album.id;
    let cb_play_all = on_play.clone();

    let mut versions_bar = div().flex().flex_wrap().items_center().gap_2();
    if detail.versions.len() > 1 {
        for (idx, v) in detail.versions.iter().enumerate() {
            let active = v.id == detail.active_version_id;
            let album_id = album.id;
            let ver_id = v.id;
            let cb_sel = on_select_version.clone();
            versions_bar = versions_bar.child(
                div()
                    .id(("ver-pill", idx))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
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
                    .on_click(move |_, w, cx| cb_sel(album_id, ver_id, w, cx))
                    .child(format!(
                        "{} · {}{}",
                        v.label,
                        v.format_badge,
                        if v.is_primary { " ★" } else { "" }
                    )),
            );
        }
        if let Some(active_ver) = detail.versions.iter().find(|v| v.id == detail.active_version_id) {
            if !active_ver.is_primary {
                let album_id = album.id;
                let ver_id = active_ver.id;
                let cb_prim = on_set_primary.clone();
                versions_bar = versions_bar.child(
                    div()
                        .id("ver-set-primary")
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(palette.accent_primary)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| cb_prim(album_id, ver_id, w, cx))
                        .child("Set Primary"),
                );
            }
        }
    }

    let mut track_list = div().flex().flex_col().gap_0p5();
    let multi_disc = detail.tracks.iter().any(|t| t.disc_no > 1);
    let mut current_disc = 0u32;

    for (idx, t) in detail.tracks.iter().enumerate() {
        if multi_disc && t.disc_no != current_disc {
            current_disc = t.disc_no;
            track_list = track_list.child(
                div()
                    .pt_3()
                    .pb_1()
                    .px_3()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_secondary)
                    .child(format!("DISC {current_disc}")),
            );
        }
        let paths = all_paths.clone();
        let cb = on_play.clone();
        track_list = track_list.child(
            div()
                .id(("ad-track", idx))
                .flex()
                .items_center()
                .w_full()
                .min_w_0()
                .h(px(38.0))
                .px_3()
                .gap_3()
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, w, cx| cb(paths.clone(), idx, w, cx))
                .child(
                    div()
                        .w(px(32.0))
                        .flex_shrink_0()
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
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(t.title.clone()),
                        )
                        .when(t.artist_name != album.artist_name, |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .truncate()
                                    .child(t.artist_name.clone()),
                            )
                        }),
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

    let art_path = detail
        .artwork_large_path
        .as_deref()
        .or(album.artwork_path.as_deref());
    let meta_parts = [
        album.year.map(|y| y.to_string()),
        Some(album.format_badge.clone()),
        Some(format!("{} tracks", detail.tracks.len())),
        album.genre.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");

    div()
        .id("view-album-detail")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .items_end()
                .gap_6()
                .p_8()
                .bg(tint)
                .border_b_1()
                .border_color(palette.border_subtle)
                .child(artwork_box(art_path, 200.0, false, palette))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(
                            div()
                                .text_3xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child(album.title.clone()),
                        )
                        .child({
                            let cb_art = on_open_artist.clone();
                            div()
                                .id("ad-artist-link")
                                .flex()
                                .text_base()
                                .text_color(palette.accent_primary)
                                .when_some(album.artist_id, |el, aid| {
                                    el.cursor_pointer()
                                        .on_click(move |_, w, cx| cb_art(aid, w, cx))
                                })
                                .child(album.artist_name.clone())
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .child(meta_parts),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .pt_2()
                                .child(
                                    div()
                                        .id("ad-play-all")
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px_4()
                                        .py_2()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(palette.accent_primary)
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(0xFFFFFF))
                                        .on_click(move |_, w, cx| {
                                            if !play_all_paths.is_empty() {
                                                cb_play_all(play_all_paths.clone(), 0, w, cx);
                                            }
                                        })
                                        .child(icon(IconName::Play, 14.0, rgb(0xFFFFFF)))
                                        .child("Play Now"),
                                )
                                .child(
                                    div()
                                        .id("ad-play-next")
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .px_3()
                                        .py_2()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(palette.bg_surface)
                                        .border_1()
                                        .border_color(palette.border_subtle)
                                        .text_xs()
                                        .text_color(palette.text_primary)
                                        .hover(|s| s.bg(palette.bg_hover))
                                        .on_click(move |_, w, cx| {
                                            if !next_paths.is_empty() {
                                                on_play_next(next_paths.clone(), w, cx);
                                            }
                                        })
                                        .child(icon(IconName::ListPlus, 14.0, palette.text_primary))
                                        .child("Play Next"),
                                )
                                .child(
                                    div()
                                        .id("ad-add-queue")
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .px_3()
                                        .py_2()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(palette.bg_surface)
                                        .border_1()
                                        .border_color(palette.border_subtle)
                                        .text_xs()
                                        .text_color(palette.text_primary)
                                        .hover(|s| s.bg(palette.bg_hover))
                                        .on_click(move |_, w, cx| {
                                            if !add_q_paths.is_empty() {
                                                on_add_queue(add_q_paths.clone(), w, cx);
                                            }
                                        })
                                        .child(icon(IconName::Plus, 14.0, palette.text_primary))
                                        .child("Add to Queue"),
                                )
                                .child(
                                    div()
                                        .id("ad-listen-later")
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .px_3()
                                        .py_2()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(palette.bg_surface)
                                        .border_1()
                                        .border_color(palette.border_subtle)
                                        .text_xs()
                                        .text_color(palette.text_primary)
                                        .hover(|s| s.bg(palette.bg_hover))
                                        .on_click(move |_, w, cx| on_listen_later(ll_album_id, w, cx))
                                        .child(icon(IconName::Bookmark, 14.0, palette.text_primary))
                                        .child("Listen Later"),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .p_6()
                .gap_4()
                .when(detail.versions.len() > 1, |el| el.child(versions_bar))
                .when(!all_tags.is_empty(), |el| {
                    let mut tg_row = div().flex().flex_wrap().items_center().gap_1p5();
                    for (ti, tg) in all_tags.iter().enumerate() {
                        let applied = detail.tags.iter().any(|x| x.id == tg.id);
                        let aid = album.id;
                        let tid = tg.id;
                        let cb_tg = on_toggle_tag.clone();
                        tg_row = tg_row.child(
                            div()
                                .id(("ad-tg", ti))
                                .px_2()
                                .py_0p5()
                                .rounded_full()
                                .cursor_pointer()
                                .text_xs()
                                .when(applied, |e| {
                                    e.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
                                })
                                .when(!applied, |e| {
                                    e.bg(palette.bg_surface)
                                        .border_1()
                                        .border_color(palette.border_subtle)
                                        .text_color(palette.text_secondary)
                                        .hover(|s| s.bg(palette.bg_hover))
                                })
                                .on_click(move |_, w, cx| cb_tg(aid, tid, w, cx))
                                .child(format!("#{}", tg.name)),
                        );
                    }
                    el.child(tg_row)
                })
                .when(!detail.works.is_empty(), |el| {
                    let mut w_row = div().flex().flex_wrap().gap_2();
                    for (wi, wk) in detail.works.iter().enumerate() {
                        let wid = wk.work_id;
                        let cb_w = on_open_work.clone();
                        w_row = w_row.child(
                            div()
                                .id(("ad-wk", wi))
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .text_xs()
                                .text_color(palette.accent_primary)
                                .when(wid > 0, |e| {
                                    e.cursor_pointer()
                                        .hover(|s| s.bg(palette.bg_hover))
                                        .on_click(move |_, w, cx| cb_w(wid, w, cx))
                                })
                                .child(format!("{} · {}", wk.work_title, wk.composer_name)),
                        );
                    }
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_secondary)
                                    .child("COMPOSITIONS / WORKS"),
                            )
                            .child(w_row),
                    )
                })
                .child(track_list)
                .when(!detail.credits.is_empty(), |el| {
                    let mut cr_row = div().flex().flex_wrap().gap_2();
                    for (ci, c) in detail.credits.iter().enumerate() {
                        let pid = c.person_id;
                        let cb_a = on_open_artist.clone();
                        cr_row = cr_row.child(
                            div()
                                .id(("ad-cr", ci))
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .text_xs()
                                .cursor_pointer()
                                .hover(|s| s.bg(palette.bg_hover))
                                .on_click(move |_, w, cx| cb_a(pid, w, cx))
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .child(div().text_color(palette.accent_primary).child(c.person_name.clone()))
                                        .child(div().text_color(palette.text_secondary).child(format!("({})", c.role_name))),
                                ),
                        );
                    }
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .pt_3()
                            .border_t_1()
                            .border_color(palette.border_subtle)
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_secondary)
                                    .child("CREDITS"),
                            )
                            .child(cr_row),
                    )
                }),
        )
}
