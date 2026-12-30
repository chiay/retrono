use super::{artwork_box, fmt_duration};
use crate::{
    format_badge::{render_album_badges, render_split_format_badge},
    icons::icon,
    layout::LayoutMetrics,
    theme::Palette,
};
use gpui_kit::{
    assets::IconName,
    component::{
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use retrono_core::{AlbumDetail, AlbumIdentificationCandidate, PlayAction, TagSummary, TrackTagEdit};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) fn pinned_header_threshold(layout: LayoutMetrics) -> f32 {
    if layout.content_w < 680.0 {
        144.0
    } else if layout.content_w < 920.0 {
        88.0
    } else {
        112.0
    }
}

pub(crate) fn should_show_pinned_album_header(
    scrolled_y: f32,
    max_scroll_y: f32,
    layout: LayoutMetrics,
) -> bool {
    max_scroll_y > 0.0 && scrolled_y >= pinned_header_threshold(layout)
}

pub(crate) fn pinned_header_bg(dominant_rgb: Option<[u8; 3]>, palette: Palette) -> Rgba {
    match dominant_rgb {
        Some([r, g, b]) => {
            let alpha = 0x38 as f32 / 255.0;
            let inv = 1.0 - alpha;
            Rgba {
                r: (r as f32 / 255.0) * alpha + palette.bg_base.r * inv,
                g: (g as f32 / 255.0) * alpha + palette.bg_base.g * inv,
                b: (b as f32 / 255.0) * alpha + palette.bg_base.b * inv,
                a: 1.0,
            }
        }
        None => palette.bg_surface,
    }
}

pub struct TagEditorInputs<'a> {
    pub editing_track_id: Option<i64>,
    pub title: &'a Entity<InputState>,
    pub artist: &'a Entity<InputState>,
    pub album: &'a Entity<InputState>,
    pub year: &'a Entity<InputState>,
    pub genre: &'a Entity<InputState>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_album_detail(
    detail: &AlbumDetail,
    all_tags: &[TagSummary],
    id_candidates: &[AlbumIdentificationCandidate],
    tag_editor: TagEditorInputs<'_>,
    scroll_handle: &ScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    default_play_action: PlayAction,
    on_default_play: impl Fn(Arc<[PathBuf]>, &mut Window, &mut App) + 'static,
    on_play_now: impl Fn(Arc<[PathBuf]>, &mut Window, &mut App) + 'static,
    on_play: impl Fn(Arc<[PathBuf]>, usize, &mut Window, &mut App) + Clone + 'static,
    on_play_next: impl Fn(Vec<PathBuf>, &mut Window, &mut App) + 'static,
    on_add_queue: impl Fn(Vec<PathBuf>, &mut Window, &mut App) + 'static,
    on_listen_later: impl Fn(i64, &mut Window, &mut App) + 'static,
    on_identify_album: impl Fn(i64, &mut Window, &mut App) + 'static,
    on_apply_id: impl Fn(i64, AlbumIdentificationCandidate, &mut Window, &mut App) + Clone + 'static,
    on_edit_track: impl Fn(Option<(i64, TrackTagEdit)>, &mut Window, &mut App) + Clone + 'static,
    on_save_track_tags: impl Fn(i64, PathBuf, String, String, &mut Window, &mut App) + Clone + 'static,
    on_open_artist: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_open_work: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_toggle_tag: impl Fn(i64, i64, &mut Window, &mut App) + Clone + 'static,
    on_select_version: impl Fn(i64, i64, &mut Window, &mut App) + Clone + 'static,
    on_set_primary: impl Fn(i64, i64, &mut Window, &mut App) + Clone + 'static,
    on_scroll_top: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let album = &detail.summary;
    let tint = album
        .dominant_rgb
        .map(|[r, g, b]| rgba(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0x38))
        .unwrap_or_else(|| palette.bg_surface.into());

    let on_default_play = Rc::new(on_default_play);
    let on_play_now = Rc::new(on_play_now);
    let on_play_next = Rc::new(on_play_next);
    let on_add_queue = Rc::new(on_add_queue);
    let on_listen_later = Rc::new(on_listen_later);
    let on_scroll_top = Rc::new(on_scroll_top);

    let all_paths_vec: Vec<PathBuf> = detail.tracks.iter().map(|t| t.path.clone()).collect();
    let all_paths: Arc<[PathBuf]> = Arc::from(all_paths_vec.as_slice());
    let play_default_paths = all_paths.clone();
    let play_now_paths = all_paths.clone();
    let next_paths = all_paths_vec.clone();
    let add_q_paths = all_paths_vec.clone();
    let pinned_default_paths = all_paths.clone();
    let pinned_now_paths = all_paths.clone();
    let pinned_next_paths = all_paths_vec.clone();
    let pinned_add_q_paths = all_paths_vec;
    let ll_album_id = album.id;
    let primary_icon = match default_play_action {
        PlayAction::PlayNow => IconName::Play,
        PlayAction::PlayNext => IconName::ListPlus,
        PlayAction::AddToQueue => IconName::Plus,
        PlayAction::Shuffle => IconName::Shuffle,
    };

    let hero_on_default_play = on_default_play.clone();
    let hero_on_play_now = on_play_now.clone();
    let hero_on_play_next = on_play_next.clone();
    let hero_on_add_queue = on_add_queue.clone();
    let hero_on_listen_later = on_listen_later.clone();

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
                        .text_color(palette.accent_text)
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
        let is_editing = tag_editor.editing_track_id == Some(t.id);
        let edit_seed = TrackTagEdit {
            track_id: t.id,
            path: t.path.clone(),
            title: t.title.clone(),
            artist: t.artist_name.clone(),
            album_artist: album.artist_name.clone(),
            album: album.title.clone(),
            genre: t.genre.clone().or_else(|| album.genre.clone()),
            year: album.year,
            track_no: Some(t.track_no),
            disc_no: Some(t.disc_no),
            composer: t.composer_name.clone(),
            label: detail.label.clone(),
            write_to_file: true,
        };
        let tid_edit = t.id;
        let cb_edit = on_edit_track.clone();
        let cb_save = on_save_track_tags.clone();
        let cb_cancel = on_edit_track.clone();
        let save_path = t.path.clone();
        let save_aa = album.artist_name.clone();
        let save_lbl = detail.label.clone().unwrap_or_default();
        track_list = track_list.child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .child(
                    div()
                        .id(("ad-track", idx))
                        .flex()
                        .items_center()
                        .w_full()
                        .min_w_0()
                        .min_h(px(38.0))
                        .py_1p5()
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
                        .when(layout.content_w >= 680.0, |el| {
                            el.child(render_split_format_badge(
                                &t.format_badge,
                                t.bitrate_kbps,
                                palette,
                            ))
                        })
                        .child(
                            div()
                                .id(("ad-edit", idx))
                                .px_2()
                                .py_1()
                                .min_h(px(22.0))
                                .rounded_sm()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .hover(|s| s.bg(palette.bg_surface).text_color(palette.accent_text))
                                .on_click(move |_, w, cx| {
                                    cx.stop_propagation();
                                    cb_edit(Some((tid_edit, edit_seed.clone())), w, cx);
                                })
                                .child("Edit"),
                        )
                        .child(
                            div()
                                .w(px(44.0))
                                .text_right()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .child(fmt_duration(t.duration_secs)),
                        ),
                )
                .when(is_editing, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_3()
                            .my_1()
                            .rounded_md()
                            .bg(palette.bg_surface)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(tag_field("Title", tag_editor.title, 190.0, palette))
                                    .child(tag_field("Artist", tag_editor.artist, 150.0, palette))
                                    .child(tag_field("Album", tag_editor.album, 170.0, palette))
                                    .child(tag_field("Year", tag_editor.year, 76.0, palette))
                                    .child(tag_field("Genre", tag_editor.genre, 120.0, palette)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id(("te-cancel", idx))
                                            .px_2p5()
                                            .py_1()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(palette.bg_sidebar)
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                            .on_click(move |_, w, cx| cb_cancel(None, w, cx))
                                            .child("Cancel"),
                                    )
                                    .child(
                                        div()
                                            .id(("te-save", idx))
                                            .px_2p5()
                                            .py_1()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(palette.accent_primary)
                                            .text_xs()
                                            .text_color(rgb(0xFFFFFF))
                                            .on_click(move |_, w, cx| {
                                                cb_save(
                                                    tid_edit,
                                                    save_path.clone(),
                                                    save_aa.clone(),
                                                    save_lbl.clone(),
                                                    w,
                                                    cx,
                                                );
                                            })
                                            .child("Save to File & Library"),
                                    ),
                            ),
                    )
                }),
        );
    }

    let art_path = detail
        .artwork_large_path
        .as_deref()
        .or(album.artwork_path.as_deref());
    let meta_parts = [
        album.year.map(|y| y.to_string()),
        Some(format!("{} tracks", detail.tracks.len())),
        album.genre.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");

    let stack_hero = layout.content_w < 680.0;
    let (hero_pad, art_size) = if stack_hero {
        (20.0, 136.0)
    } else if layout.content_w < 920.0 {
        (24.0, 160.0)
    } else {
        (32.0, 200.0)
    };
    let page_pad = layout.page_pad();
    let scrolled_y: f32 = (-scroll_handle.offset().y).into();
    let max_scroll_y: f32 = scroll_handle.max_offset().y.into();
    let show_pinned = should_show_pinned_album_header(scrolled_y, max_scroll_y, layout);
    let pinned_bg = pinned_header_bg(album.dominant_rgb, palette);
    let pinned_meta = meta_parts.clone();

    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .child(
            div()
                .id("view-album-detail")
                .size_full()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(scroll_handle)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .w_full()
                        .min_h_full()
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .when(stack_hero, |el| el.flex_col().items_start())
                                .when(!stack_hero, |el| el.items_end())
                                .gap_6()
                                .p(px(hero_pad))
                                .bg(tint)
                                .border_b_1()
                                .border_color(palette.border_subtle)
                                .child(artwork_box(art_path, art_size, false, palette))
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
                                                .text_color(palette.accent_text)
                                                .when_some(album.artist_id, |el, aid| {
                                                    el.cursor_pointer()
                                                        .on_click(move |_, w, cx| cb_art(aid, w, cx))
                                                })
                                                .child(album.artist_name.clone())
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .text_xs()
                                                .text_color(palette.text_secondary)
                                                .child(render_album_badges("ad-hero-badge", album, false, palette))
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
                                                            if !play_default_paths.is_empty() {
                                                                hero_on_default_play(play_default_paths.clone(), w, cx);
                                                            }
                                                        })
                                                        .child(icon(primary_icon, 14.0, rgb(0xFFFFFF)))
                                                        .child(default_play_action.label()),
                                                )
                                                .when(default_play_action != PlayAction::PlayNow, |el| {
                                                    el.child(
                                                        div()
                                                            .id("ad-play-now")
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
                                                                if !play_now_paths.is_empty() {
                                                                    hero_on_play_now(play_now_paths.clone(), w, cx);
                                                                }
                                                            })
                                                            .child(icon(IconName::Play, 14.0, palette.text_primary))
                                                            .child("Play Now"),
                                                    )
                                                })
                                                .when(default_play_action != PlayAction::PlayNext, |el| {
                                                    el.child(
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
                                                                    hero_on_play_next(next_paths.clone(), w, cx);
                                                                }
                                                            })
                                                            .child(icon(IconName::ListPlus, 14.0, palette.text_primary))
                                                            .child("Play Next"),
                                                    )
                                                })
                                                .when(default_play_action != PlayAction::AddToQueue, |el| {
                                                    el.child(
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
                                                                    hero_on_add_queue(add_q_paths.clone(), w, cx);
                                                                }
                                                            })
                                                            .child(icon(IconName::Plus, 14.0, palette.text_primary))
                                                            .child("Add to Queue"),
                                                    )
                                                })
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
                                                        .on_click(move |_, w, cx| hero_on_listen_later(ll_album_id, w, cx))
                                                        .child(icon(IconName::Bookmark, 14.0, palette.text_primary))
                                                        .child("Listen Later"),
                                                )
                                                .child(
                                                    div()
                                                        .id("ad-identify")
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
                                                        .on_click(move |_, w, cx| on_identify_album(ll_album_id, w, cx))
                                                        .child(icon(IconName::Search, 14.0, palette.text_primary))
                                                        .child("Identify Album"),
                                                ),
                                        ),
                                ),
                        )
                        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .p(px(page_pad))
                .gap_4()
                .when(detail.versions.len() > 1, |el| el.child(versions_bar))
                .when(!id_candidates.is_empty(), |el| {
                    let mut c_col = div()
                        .flex()
                        .flex_col()
                        .p_3()
                        .gap_1p5()
                        .rounded_md()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("MusicBrainz Identification Candidates"),
                        );
                    for (ci, cand) in id_candidates.iter().enumerate() {
                        let cand_c = cand.clone();
                        let aid = album.id;
                        let cb_id = on_apply_id.clone();
                        c_col = c_col.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .text_xs()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(palette.text_primary)
                                        .child(format!(
                                            "{} — {} ({}) · {} tracks · {}%",
                                            cand.title,
                                            cand.artist,
                                            cand.year.map(|y| y.to_string()).unwrap_or_else(|| "?".into()),
                                            cand.track_count,
                                            cand.score
                                        )),
                                )
                                .child(
                                    div()
                                        .id(("id-apply", ci))
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_1()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .bg(palette.accent_primary)
                                        .text_color(rgb(0xFFFFFF))
                                        .on_click(move |_, w, cx| cb_id(aid, cand_c.clone(), w, cx))
                                        .child("Apply"),
                                ),
                        );
                    }
                    el.child(c_col)
                })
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
                                .max_w_full()
                                .overflow_hidden()
                                .truncate()
                                .px_2()
                                .py_1()
                                .min_h(px(22.0))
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
                                .max_w_full()
                                .overflow_hidden()
                                .truncate()
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .text_xs()
                                .text_color(palette.accent_text)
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
                                .max_w_full()
                                .overflow_hidden()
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
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(palette.accent_text)
                                                .child(c.person_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_color(palette.text_secondary)
                                                .child(format!("({})", c.role_name)),
                                        ),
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
                        ),
                ),
        )
        .when(show_pinned, |el| {
            let show_meta = layout.content_w >= 620.0 && !pinned_meta.is_empty();
            let show_primary_label = layout.content_w >= 540.0;
            let show_play_next = default_play_action != PlayAction::PlayNext && layout.content_w >= 600.0;
            let show_add_queue = default_play_action != PlayAction::AddToQueue && layout.content_w >= 660.0;
            let show_listen_later = layout.content_w >= 720.0;
            let top_art = on_scroll_top.clone();
            let top_title = on_scroll_top.clone();
            let top_btn = on_scroll_top.clone();
            let cb_pinned_art = on_open_artist.clone();
            let primary_label = default_play_action.label();
            el.child(
                div()
                    .id("ad-pinned-header")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .pl(px(page_pad))
                    .pr(px(page_pad.max(20.0)))
                    .py_2p5()
                    .bg(pinned_bg)
                    .border_b_1()
                    .border_color(palette.border_subtle)
                    .shadow_sm()
                    .block_mouse_except_scroll()
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id("ad-pinned-art")
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .tooltip(|w, cx| {
                                        Tooltip::new("Back to album header").build(w, cx)
                                    })
                                    .on_click(move |_, w, cx| top_art(w, cx))
                                    .child(artwork_box(art_path, 42.0, false, palette)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .id("ad-pinned-title")
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.text_primary)
                                            .truncate()
                                            .cursor_pointer()
                                            .on_click(move |_, w, cx| top_title(w, cx))
                                            .child(album.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .min_w_0()
                                            .gap_1p5()
                                            .text_xs()
                                            .child(
                                                div()
                                                    .id("ad-pinned-artist")
                                                    .text_color(palette.accent_text)
                                                    .truncate()
                                                    .when_some(album.artist_id, |a_el, aid| {
                                                        a_el.cursor_pointer().on_click(
                                                            move |_, w, cx| {
                                                                cb_pinned_art(aid, w, cx)
                                                            },
                                                        )
                                                    })
                                                    .child(album.artist_name.clone()),
                                            )
                                            .when(show_meta, |sub| {
                                                sub.child(
                                                    div()
                                                        .text_color(palette.text_secondary)
                                                        .truncate()
                                                        .min_w_0()
                                                        .child(format!("· {pinned_meta}")),
                                                )
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap_1p5()
                            .child(
                                div()
                                    .id("ad-pinned-play-all")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap_1p5()
                                    .h(px(30.0))
                                    .when(show_primary_label, |b| b.px_3())
                                    .when(!show_primary_label, |b| b.w(px(30.0)))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(palette.accent_primary)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xFFFFFF))
                                    .tooltip(move |w, cx| Tooltip::new(primary_label).build(w, cx))
                                    .on_click(move |_, w, cx| {
                                        if !pinned_default_paths.is_empty() {
                                            on_default_play(pinned_default_paths.clone(), w, cx);
                                        }
                                    })
                                    .child(icon(primary_icon, 13.0, rgb(0xFFFFFF)))
                                    .when(show_primary_label, |b| b.child(primary_label)),
                            )
                            .when(default_play_action != PlayAction::PlayNow, |actions| {
                                actions.child(pinned_icon_btn(
                                    "ad-pinned-play-now",
                                    IconName::Play,
                                    "Play Now",
                                    palette,
                                    move |w, cx| {
                                        if !pinned_now_paths.is_empty() {
                                            on_play_now(pinned_now_paths.clone(), w, cx);
                                        }
                                    },
                                ))
                            })
                            .when(show_play_next, |actions| {
                                actions.child(pinned_icon_btn(
                                    "ad-pinned-play-next",
                                    IconName::ListPlus,
                                    "Play Next",
                                    palette,
                                    move |w, cx| {
                                        if !pinned_next_paths.is_empty() {
                                            on_play_next(pinned_next_paths.clone(), w, cx);
                                        }
                                    },
                                ))
                            })
                            .when(show_add_queue, |actions| {
                                actions.child(pinned_icon_btn(
                                    "ad-pinned-add-queue",
                                    IconName::Plus,
                                    "Add to Queue",
                                    palette,
                                    move |w, cx| {
                                        if !pinned_add_q_paths.is_empty() {
                                            on_add_queue(pinned_add_q_paths.clone(), w, cx);
                                        }
                                    },
                                ))
                            })
                            .when(show_listen_later, |actions| {
                                actions.child(pinned_icon_btn(
                                    "ad-pinned-listen-later",
                                    IconName::Bookmark,
                                    "Listen Later",
                                    palette,
                                    move |w, cx| on_listen_later(ll_album_id, w, cx),
                                ))
                            })
                            .child(pinned_icon_btn(
                                "ad-pinned-top",
                                IconName::ChevronUp,
                                "Back to album header",
                                palette,
                                move |w, cx| top_btn(w, cx),
                            )),
                    ),
            )
        })
        .vertical_scrollbar(scroll_handle)
}

fn pinned_icon_btn(
    id: &'static str,
    icon_name: IconName,
    tooltip_text: &'static str,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(30.0))
        .flex_shrink_0()
        .rounded_full()
        .cursor_pointer()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .hover(|s| s.bg(palette.bg_hover))
        .tooltip(move |w, cx| Tooltip::new(tooltip_text).build(w, cx))
        .on_click(move |_, w, cx| on_click(w, cx))
        .child(icon(icon_name, 13.0, palette.text_primary))
}

fn tag_field(
    label: &'static str,
    state: &Entity<InputState>,
    width_px: f32,
    palette: Palette,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .w(px(width_px))
        .child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(label),
        )
        .child(
            div()
                .px_2()
                .h(px(26.0))
                .flex()
                .items_center()
                .rounded_sm()
                .bg(palette.bg_sidebar)
                .border_1()
                .border_color(palette.border_subtle)
                .child(Input::new(state).appearance(false)),
        )
}

#[cfg(test)]
mod tests {
    use super::{pinned_header_bg, pinned_header_threshold, should_show_pinned_album_header};
    use crate::layout::LayoutMetrics;
    use crate::theme::Palette;

    fn layout_with_content_w(content_w: f32) -> LayoutMetrics {
        LayoutMetrics {
            viewport_w: content_w + 220.0,
            viewport_h: 800.0,
            sidebar_collapsed: false,
            content_w,
        }
    }

    #[test]
    fn pinned_header_triggers_only_when_overflowing_past_threshold() {
        let wide = layout_with_content_w(1000.0);
        let mid = layout_with_content_w(800.0);
        let narrow = layout_with_content_w(600.0);

        assert_eq!(pinned_header_threshold(wide), 112.0);
        assert_eq!(pinned_header_threshold(mid), 88.0);
        assert_eq!(pinned_header_threshold(narrow), 144.0);

        // Never shown when content does not overflow.
        assert!(!should_show_pinned_album_header(0.0, 0.0, wide));
        assert!(!should_show_pinned_album_header(200.0, 0.0, wide));
        assert!(!should_show_pinned_album_header(200.0, 0.0, mid));
        assert!(!should_show_pinned_album_header(200.0, 0.0, narrow));

        // Exact threshold boundaries when overflowing.
        assert!(!should_show_pinned_album_header(111.9, 300.0, wide));
        assert!(should_show_pinned_album_header(112.0, 300.0, wide));

        assert!(!should_show_pinned_album_header(87.9, 300.0, mid));
        assert!(should_show_pinned_album_header(88.0, 300.0, mid));

        assert!(!should_show_pinned_album_header(143.9, 300.0, narrow));
        assert!(should_show_pinned_album_header(144.0, 300.0, narrow));
    }

    #[test]
    fn pinned_header_bg_is_always_opaque() {
        for palette in [Palette::dark(), Palette::light()] {
            let tinted = pinned_header_bg(Some([180, 90, 40]), palette);
            assert_eq!(tinted.a, 1.0);
            assert!((0.0..=1.0).contains(&tinted.r));
            assert!((0.0..=1.0).contains(&tinted.g));
            assert!((0.0..=1.0).contains(&tinted.b));

            let fallback = pinned_header_bg(None, palette);
            assert_eq!(fallback.a, 1.0);
            assert_eq!(fallback, palette.bg_surface);
        }
    }
}
