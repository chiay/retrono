use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, component::scroll::ScrollableElement as _, prelude::FluentBuilder, *};
use retrono_core::SignalPath;

fn compute_card_height(stage_count: usize, has_footer: bool, max_height: f32) -> f32 {
    let header_h = 36.0;
    let footer_h = if has_footer { 36.0 } else { 0.0 };
    let stages_h = if stage_count == 0 {
        44.0
    } else {
        stage_count as f32 * 48.0 + stage_count.saturating_sub(1) as f32 * 8.0
    };
    let padding = 44.0;
    (header_h + footer_h + stages_h + padding)
        .min(max_height)
        .max(160.0_f32.min(max_height))
}

pub fn render_signal_path_popover(
    path: &SignalPath,
    max_width: f32,
    max_height: f32,
    palette: Palette,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let overall = path.overall_quality();
    let badge_color = palette.signal_color(overall);
    let has_footer = path.processing_speed.is_some() || path.clipping;
    let card_h = compute_card_height(path.stages.len(), has_footer, max_height);

    let mut body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2();
    if path.stages.is_empty() {
        body = body.child(
            div()
                .flex_shrink_0()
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
                    .flex_shrink_0()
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
        .h(px(card_h))
        .overflow_hidden()
        .occlude()
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .p_4()
        .rounded_lg()
        .shadow_xl()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_popover)
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_shrink_0()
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
        .child(body.overflow_y_scrollbar().id("sp-body"))
        .when(has_footer, |el| {
            let mut footer = div()
                .flex_shrink_0()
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
                        .text_color(palette.error_text)
                        .child("CLIPPING"),
                );
            }
            el.child(footer)
        })
}

#[cfg(test)]
mod tests {
    use super::compute_card_height;

    #[test]
    fn card_height_clamps_and_never_collapses() {
        assert_eq!(compute_card_height(0, false, 460.0), 160.0);
        assert_eq!(compute_card_height(8, true, 430.0), 430.0);
        assert!(compute_card_height(2, true, 460.0) > 160.0);
        assert!(compute_card_height(2, true, 460.0) < 460.0);
        assert_eq!(compute_card_height(0, false, 120.0), 120.0);
    }
}
