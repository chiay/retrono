use super::empty_state;
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{assets::IconName, component::scroll::ScrollableElement as _, *};
use retrono_core::ComposerSummary;

pub fn render_composers(
    composers: &[ComposerSummary],
    layout: LayoutMetrics,
    palette: Palette,
    on_open_artist: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    if composers.is_empty() {
        return empty_state(
            "No Composers Yet",
            "Scan music with Composer or Work tags to populate classical composers.",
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

    for (i, c) in composers.iter().enumerate() {
        let pid = c.person_id;
        let cb = on_open_artist.clone();
        list = list.child(
            div()
                .id(("comp-row", i))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .w_full()
                .min_w_0()
                .gap_3()
                .p_3()
                .rounded_md()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .cursor_pointer()
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, w, cx| cb(pid, w, cx))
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
                                .child(icon(IconName::PenTool, 15.0, palette.accent_primary)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(c.name.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(format!(
                            "{} works · {} performances",
                            c.work_count, c.performance_count
                        )),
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
                .child("Composers"),
        )
        .child(list.overflow_y_scrollbar().id("composers-list"))
        .into_any_element()
}
