use super::empty_state;
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName, component::scroll::ScrollableElement as _, *,
};
use retrono_core::{PlaylistSummary, SmartPlaylistSummary};
use std::sync::Arc;

enum PlaylistRowItem {
    Header(&'static str),
    Smart(usize, SmartPlaylistSummary),
    Regular(usize, PlaylistSummary),
}

pub fn render_playlists(
    playlists: &[PlaylistSummary],
    smart_playlists: &[SmartPlaylistSummary],
    scroll_handle: &UniformListScrollHandle,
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

    let mut items = Vec::with_capacity(playlists.len() + smart_playlists.len() + 2);
    if !smart_playlists.is_empty() {
        items.push(PlaylistRowItem::Header("SMART PLAYLISTS"));
        for (idx, sp) in smart_playlists.iter().enumerate() {
            items.push(PlaylistRowItem::Smart(idx, sp.clone()));
        }
    }
    if !playlists.is_empty() {
        items.push(PlaylistRowItem::Header("PLAYLISTS"));
        for (idx, pl) in playlists.iter().enumerate() {
            items.push(PlaylistRowItem::Regular(idx, pl.clone()));
        }
    }
    let items_arc: Arc<[PlaylistRowItem]> = Arc::from(items);
    let count = items_arc.len();

    let list_el = uniform_list("pl-list", count, move |range, _, _| {
        range
            .map(|r| match &items_arc[r] {
                PlaylistRowItem::Header(label) => div()
                    .flex()
                    .items_end()
                    .h(px(30.0))
                    .pb_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_secondary)
                    .child(*label)
                    .into_any_element(),
                PlaylistRowItem::Smart(idx, sp) => {
                    let idx = *idx;
                    let id = sp.id;
                    let cb_play = on_play_smart.clone();
                    let cb_del = on_delete_smart.clone();
                    div()
                        .flex()
                        .flex_shrink_0()
                        .w_full()
                        .min_w_0()
                        .h(px(52.0))
                        .pb_2()
                        .child(
                            div()
                                .id(("sp-row", idx))
                                .flex()
                                .items_center()
                                .justify_between()
                                .w_full()
                                .h_full()
                                .min_w_0()
                                .px_3()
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
                        )
                        .into_any_element()
                }
                PlaylistRowItem::Regular(idx, pl) => {
                    let idx = *idx;
                    let id = pl.id;
                    let cb = on_play.clone();
                    div()
                        .flex()
                        .flex_shrink_0()
                        .w_full()
                        .min_w_0()
                        .h(px(52.0))
                        .pb_2()
                        .child(
                            div()
                                .id(("pl-row", idx))
                                .flex()
                                .items_center()
                                .justify_between()
                                .w_full()
                                .h_full()
                                .min_w_0()
                                .px_3()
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
                        )
                        .into_any_element()
                }
            })
            .collect()
    })
    .size_full()
    .track_scroll(scroll_handle);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(layout.page_pad()))
        .gap_4()
        .child(
            div()
                .flex_shrink_0()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Playlists"),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(list_el)
                .vertical_scrollbar(scroll_handle),
        )
        .into_any_element()
}
