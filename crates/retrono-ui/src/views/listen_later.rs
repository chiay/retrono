use super::{artwork_box, empty_state};
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{assets::IconName, component::scroll::ScrollableElement as _, *};
use retrono_core::ListenLaterItem;

pub fn render_listen_later(
    items: &[ListenLaterItem],
    layout: LayoutMetrics,
    palette: Palette,
    on_open_album: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_remove: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if items.is_empty() {
        return empty_state(
            "Listen Later is Empty",
            "Bookmark albums using the Listen Later button on any album page.",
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

    for (idx, item) in items.iter().enumerate() {
        let id = item.id;
        let eid = item.entity_id;
        let is_album = item.entity_type == "album";
        let cb_open = on_open_album.clone();
        let cb_rm = on_remove.clone();

        list = list.child(
            div()
                .id(("ll-item", idx))
                .flex()
                .flex_shrink_0()
                .items_center()
                .w_full()
                .min_w_0()
                .gap_3()
                .p_3()
                .rounded_md()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .hover(|s| s.bg(palette.bg_hover))
                .cursor_pointer()
                .on_click(move |_, w, cx| {
                    if is_album {
                        cb_open(eid, w, cx);
                    }
                })
                .child(artwork_box(item.artwork_path.as_deref(), 44.0, false, palette))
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
                                .child(item.title.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .truncate()
                                .child(item.subtitle.clone()),
                        ),
                )
                .child(
                    div()
                        .id(("ll-rm", idx))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.0))
                        .flex_shrink_0()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.bg_sidebar))
                        .on_click(move |_, w, cx| {
                            cx.stop_propagation();
                            cb_rm(id, w, cx);
                        })
                        .child(icon(IconName::X, 14.0, palette.text_secondary)),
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
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Listen Later"),
        )
        .child(list.overflow_y_scrollbar().id("ll-list"))
        .into_any_element()
}
