use super::empty_state;
use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, *};
use retrono_core::PlaylistSummary;

pub fn render_playlists(
    playlists: &[PlaylistSummary],
    palette: Palette,
    on_play: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if playlists.is_empty() {
        return empty_state(
            "No Playlists Yet",
            "Save the active Queue to create a playlist.",
            palette,
        )
        .into_any_element();
    }

    let mut list = div()
        .id("pl-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .gap_2();

    for (idx, pl) in playlists.iter().enumerate() {
        let id = pl.id;
        let cb = on_play.clone();
        list = list.child(
            div()
                .id(("pl-row", idx))
                .flex()
                .items_center()
                .justify_between()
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
                        .items_center()
                        .gap_2p5()
                        .child(icon(IconName::ListMusic, 16.0, palette.accent_primary))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(pl.name.clone()),
                        ),
                )
                .child(
                    div()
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
        .p_6()
        .gap_4()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Playlists"),
        )
        .child(list)
        .into_any_element()
}
