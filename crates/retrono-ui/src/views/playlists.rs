use super::empty_state;
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName, component::scroll::ScrollableElement as _, prelude::FluentBuilder, *,
};
use retrono_core::{PlaylistSummary, SmartPlaylistSummary};

pub fn render_playlists(
    playlists: &[PlaylistSummary],
    smart_playlists: &[SmartPlaylistSummary],
    layout: LayoutMetrics,
    palette: Palette,
    on_play: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_play_smart: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_delete_smart: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if playlists.is_empty() && smart_playlists.is_empty() {
        return empty_state(
            "No Playlists Yet",
            "Save the active Queue or save a Focus filter as a Smart Playlist.",
            palette,
        )
        .into_any_element();
    }

    let mut list = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2();

    if !smart_playlists.is_empty() {
        list = list.child(
            div()
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child("SMART PLAYLISTS"),
        );
        for (idx, sp) in smart_playlists.iter().enumerate() {
            let id = sp.id;
            let cb_play = on_play_smart.clone();
            let cb_del = on_delete_smart.clone();
            list = list.child(
                div()
                    .id(("sp-row", idx))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .gap_3()
                    .rounded_md()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.bg_hover))
                    .on_click(move |_, w, cx| cb_play(id, w, cx))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(icon(IconName::Search, 15.0, palette.accent_primary)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_primary)
                                    .child(sp.name.clone()),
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
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(format!(
                                        "{} rules · {} tracks",
                                        sp.focus.criteria.len(),
                                        sp.track_count
                                    )),
                            )
                            .child(
                                div()
                                    .id(("sp-del", idx))
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .justify_center()
                                    .size(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.bg_sidebar))
                                    .on_click(move |_, w, cx| {
                                        cx.stop_propagation();
                                        cb_del(id, w, cx);
                                    })
                                    .child(icon(IconName::X, 13.0, palette.text_secondary)),
                            ),
                    ),
            );
        }
    }

    if !playlists.is_empty() {
        list = list.child(
            div()
                .flex_shrink_0()
                .pt_2()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child("PLAYLISTS"),
        );
    }

    for (idx, pl) in playlists.iter().enumerate() {
        let id = pl.id;
        let cb = on_play.clone();
        list = list.child(
            div()
                .id(("pl-row", idx))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .w_full()
                .min_w_0()
                .p_3()
                .gap_3()
                .rounded_md()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .cursor_pointer()
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, w, cx| cb(id, w, cx))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2p5()
                        .child(
                            div()
                                .flex_shrink_0()
                                .child(icon(IconName::ListMusic, 16.0, palette.accent_primary)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(pl.name.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(format!("{} tracks", pl.track_count)),
                ),
        );
    }

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(layout.page_pad()))
        .gap_4()
        .when(true, |el| {
            el.child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(palette.text_primary)
                    .child("Playlists"),
            )
        })
        .child(list.overflow_y_scrollbar().id("pl-list"))
        .into_any_element()
}
