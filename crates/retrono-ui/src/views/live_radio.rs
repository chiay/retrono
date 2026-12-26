use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName,
    component::{input::{Input, InputState}, scroll::ScrollableElement as _},
    prelude::FluentBuilder,
    *,
};
use retrono_core::RadioStation;
use std::sync::Arc;

fn partition_radio_stations<'a>(
    saved: &'a [RadioStation],
    directory: &'a [RadioStation],
) -> (Vec<&'a RadioStation>, Vec<&'a RadioStation>) {
    let favs: Vec<&RadioStation> = saved.iter().filter(|s| s.is_favorite).collect();
    let list_src: Vec<&RadioStation> = if !directory.is_empty() {
        directory
            .iter()
            .filter(|d| {
                !favs.iter().any(|f| {
                    (d.id > 0 && d.id == f.id)
                        || d.stream_url.trim().eq_ignore_ascii_case(f.stream_url.trim())
                })
            })
            .collect()
    } else {
        saved.iter().filter(|s| !s.is_favorite).collect()
    };
    (favs, list_src)
}

#[allow(clippy::too_many_arguments)]
pub fn render_live_radio(
    saved: &[RadioStation],
    directory: &[RadioStation],
    dir_scroll: &UniformListScrollHandle,
    search_input: &Entity<InputState>,
    layout: LayoutMetrics,
    palette: Palette,
    on_search: impl Fn(&mut Window, &mut App) + 'static,
    on_play_station: impl Fn(RadioStation, &mut Window, &mut App) + Clone + 'static,
    on_toggle_fav: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_add_url: impl Fn(String, String, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let (favs, list_src) = partition_radio_stations(saved, directory);

    let mut fav_section = div().flex().flex_col().gap_2();
    for (i, st) in favs.iter().enumerate() {
        fav_section = fav_section.child(station_row(
            "rad-fav",
            i,
            st,
            palette,
            on_play_station.clone(),
            on_toggle_fav.clone(),
        ));
    }

    let dir_owned: Arc<[RadioStation]> = Arc::from(list_src.into_iter().cloned().collect::<Vec<_>>());
    let dir_count = dir_owned.len();
    let dir_h = ((dir_count as f32) * 66.0).clamp(66.0, 460.0);
    let play_cb = on_play_station;
    let fav_cb = on_toggle_fav;
    let dir_section = uniform_list("rad-dir-list", dir_count, move |range, _, _| {
        range
            .map(|i| {
                div()
                    .h(px(66.0))
                    .pb_2()
                    .child(station_row(
                        "rad-dir",
                        i,
                        &dir_owned[i],
                        palette,
                        play_cb.clone(),
                        fav_cb.clone(),
                    ))
            })
            .collect()
    })
    .size_full()
    .track_scroll(dir_scroll);

    let pad = layout.page_pad();
    let search_w = if layout.is_compact() { 180.0 } else { 240.0 };
    let cb_add = on_add_url;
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
                        .child("Live Radio"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(search_w))
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .child(Input::new(search_input).appearance(false)),
                        )
                        .child(
                            div()
                                .id("rad-search")
                                .px_3()
                                .py_1p5()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(palette.accent_primary)
                                .text_xs()
                                .text_color(rgb(0xFFFFFF))
                                .on_click(move |_, w, cx| on_search(w, cx))
                                .child("Search"),
                        )
                        .child(
                            div()
                                .id("rad-add-rp")
                                .px_3()
                                .py_1p5()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .text_xs()
                                .text_color(palette.text_primary)
                                .hover(|s| s.bg(palette.bg_hover))
                                .on_click(move |_, w, cx| {
                                    cb_add(
                                        "Radio Paradise Rock (FLAC)".into(),
                                        "https://stream.radioparadise.com/rock-flac".into(),
                                        w,
                                        cx,
                                    );
                                })
                                .child("+ RP Rock FLAC"),
                        ),
                ),
        )
        .when(!favs.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("My Live Radio"),
                    )
                    .child(fav_section),
            )
        })
        .when(dir_count > 0, |el| {
            el.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Stations"),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(dir_h))
                            .child(dir_section)
                            .vertical_scrollbar(dir_scroll),
                    ),
            )
        })
        .when(favs.is_empty() && dir_count == 0, |el| {
            el.child(
                div()
                    .flex_shrink_0()
                    .child(super::empty_state(
                        "No Stations Found",
                        "Search the directory above or add a custom stream URL.",
                        palette,
                    )),
            )
        })
        .overflow_y_scrollbar()
        .id("view-live-radio")
}

fn station_row(
    section_key: &'static str,
    row_idx: usize,
    st: &RadioStation,
    palette: Palette,
    on_play_station: impl Fn(RadioStation, &mut Window, &mut App) + Clone + 'static,
    on_toggle_fav: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let sid = st.id;
    let is_fav = st.is_favorite;
    let play_btn_key = if section_key == "rad-fav" {
        "rad-fav-play"
    } else {
        "rad-dir-play"
    };
    let fav_btn_key = if section_key == "rad-fav" {
        "rad-fav-save"
    } else {
        "rad-dir-save"
    };
    let st_row_play = st.clone();
    let st_btn_play = st.clone();
    let cb_row_play = on_play_station.clone();
    let cb_btn_play = on_play_station;
    let meta = format!(
        "{}{}{}",
        st.codec,
        if st.bitrate > 0 {
            format!(" · {} kbps", st.bitrate)
        } else {
            String::new()
        },
        if !st.country.is_empty() {
            format!(" · {}", st.country)
        } else {
            String::new()
        }
    );

    div()
        .id((section_key, row_idx))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .p_3()
        .gap_3()
        .rounded_md()
        .cursor_pointer()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .hover(|s| s.bg(palette.bg_hover))
        .on_click(move |_, w, cx| cb_row_play(st_row_play.clone(), w, cx))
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
                        .child(icon(IconName::Radio, 16.0, palette.accent_text)),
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
                                .child(st.name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .truncate()
                                .child(meta),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id((play_btn_key, row_idx))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(palette.accent_primary)
                        .on_click(move |_, w, cx| {
                            cx.stop_propagation();
                            cb_btn_play(st_btn_play.clone(), w, cx);
                        })
                        .child(icon(IconName::Play, 13.0, rgb(0xFFFFFF))),
                )
                .when(sid > 0, |el| {
                    el.child(
                        div()
                            .id((fav_btn_key, row_idx))
                            .flex_shrink_0()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .bg(if is_fav {
                                palette.accent_primary
                            } else {
                                palette.bg_sidebar
                            })
                            .text_color(if is_fav {
                                rgb(0xFFFFFF)
                            } else {
                                palette.text_secondary
                            })
                            .on_click(move |_, w, cx| {
                                cx.stop_propagation();
                                on_toggle_fav(sid, w, cx);
                            })
                            .child(if is_fav { "Saved" } else { "Save" }),
                    )
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::partition_radio_stations;
    use retrono_core::RadioStation;

    fn mk(id: i64, name: &str, fav: bool) -> RadioStation {
        RadioStation {
            id,
            name: name.into(),
            stream_url: format!("https://example.com/{id}.mp3"),
            country: String::new(),
            codec: "MP3".into(),
            bitrate: 128,
            tags: String::new(),
            is_favorite: fav,
        }
    }

    #[test]
    fn favorites_are_not_duplicated_when_directory_is_empty() {
        let saved = vec![mk(1, "Fav One", true), mk(2, "Other", false)];
        let (favs, list_src) = partition_radio_stations(&saved, &[]);
        assert_eq!(favs.len(), 1);
        assert_eq!(favs[0].id, 1);
        assert_eq!(list_src.len(), 1);
        assert_eq!(list_src[0].id, 2);

        let dir = vec![mk(1, "Fav One Dup", false), mk(10, "Dir Station", false)];
        let (favs2, list_src2) = partition_radio_stations(&saved, &dir);
        assert_eq!(favs2.len(), 1);
        assert_eq!(list_src2.len(), 1);
        assert_eq!(list_src2[0].id, 10);

        let dir_url_dup = vec![mk(99, "Fav URL Dup", false)];
        let mut dup = dir_url_dup;
        dup[0].stream_url = saved[0].stream_url.clone();
        let (_, list_src3) = partition_radio_stations(&saved, &dup);
        assert!(list_src3.is_empty(), "favorite URL should be deduplicated from directory");
    }
}
