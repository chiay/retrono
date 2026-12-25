use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName,
    component::input::{Input, InputState},
    prelude::FluentBuilder,
    *,
};
use retrono_core::RadioStation;

#[allow(clippy::too_many_arguments)]
pub fn render_live_radio(
    saved: &[RadioStation],
    directory: &[RadioStation],
    search_input: &Entity<InputState>,
    layout: LayoutMetrics,
    palette: Palette,
    on_search: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_fav: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_add_url: impl Fn(String, String, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let favs: Vec<&RadioStation> = saved.iter().filter(|s| s.is_favorite).collect();
    let list_src: Vec<&RadioStation> = if !directory.is_empty() {
        directory.iter().collect()
    } else {
        saved.iter().collect()
    };

    let mut fav_section = div().flex().flex_col().gap_2();
    for (i, st) in favs.iter().enumerate() {
        fav_section = fav_section.child(station_row(("rad-fav", i).into(), st, palette, on_toggle_fav.clone()));
    }

    let mut dir_section = div().flex().flex_col().gap_2();
    for (i, st) in list_src.iter().enumerate() {
        dir_section = dir_section.child(station_row(("rad-dir", i).into(), st, palette, on_toggle_fav.clone()));
    }

    let pad = layout.page_pad();
    let search_w = if layout.is_compact() { 180.0 } else { 240.0 };
    let cb_add = on_add_url;
    div()
        .id("view-live-radio")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(pad))
        .gap_5()
        .child(
            div()
                .flex()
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
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Stations"),
                )
                .child(dir_section),
        )
}

fn station_row(
    id: ElementId,
    st: &RadioStation,
    palette: Palette,
    on_toggle_fav: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let sid = st.id;
    let is_fav = st.is_favorite;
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
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .p_3()
        .gap_3()
        .rounded_md()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .min_w_0()
                .flex_1()
                .child(icon(IconName::Radio, 16.0, palette.accent_primary))
                .child(
                    div()
                        .flex()
                        .flex_col()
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
        .when(sid > 0, |el| {
            el.child(
                div()
                    .id(("rad-fav-btn", sid as usize))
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
                    .on_click(move |_, w, cx| on_toggle_fav(sid, w, cx))
                    .child(if is_fav { "Saved" } else { "Save" }),
            )
        })
}
