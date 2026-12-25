use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, prelude::FluentBuilder, *};
use retrono_core::SignalPath;

pub fn render_signal_path_popover(
    path: &SignalPath,
    max_width: f32,
    max_height: f32,
    palette: Palette,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let overall = path.overall_quality();
    let badge_color = palette.signal_color(overall);

    let mut body = div()
        .id("sp-body")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .gap_2();
    if path.stages.is_empty() {
        body = body.child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("No active audio stream. Open a local audio file to inspect the signal path."),
        );
    } else {
        for (idx, stage) in path.stages.iter().enumerate() {
            let dot = palette.signal_color(stage.quality);
            body = body.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2p5()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .pt_1()
                            .child(div().size(px(10.0)).rounded_full().bg(dot))
                            .when(idx + 1 < path.stages.len(), |el| {
                                el.child(div().w(px(2.0)).h(px(22.0)).bg(palette.border_subtle))
                            }),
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
                                    .w_full()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_primary)
                                    .truncate()
                                    .child(stage.name.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .truncate()
                                    .child(stage.detail.clone()),
                            ),
                    ),
            );
        }
    }

    div()
        .w(px(max_width))
        .max_h(px(max_height))
        .overflow_hidden()
        .occlude()
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .p_4()
        .rounded_lg()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().size(px(10.0)).rounded_full().bg(badge_color))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(format!("Signal Path · {}", overall.label())),
                        ),
                )
                .child(
                    div()
                        .id("sp-close")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(22.0))
                        .rounded_sm()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| on_close(w, cx))
                        .child(icon(IconName::X, 14.0, palette.text_secondary)),
                ),
        )
        .child(body)
        .when(path.processing_speed.is_some() || path.clipping, |el| {
            let mut footer = div()
                .pt_2()
                .border_t_1()
                .border_color(palette.border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .text_xs();
            if let Some(speed) = path.processing_speed {
                footer = footer.child(
                    div()
                        .text_color(palette.text_secondary)
                        .child(format!("Processing Speed: {speed:.1}x")),
                );
            }
            if path.clipping {
                footer = footer.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xF04E58))
                        .child("CLIPPING"),
                );
            }
            el.child(footer)
        })
}
