use crate::theme::Palette;
use gpui_kit::{prelude::FluentBuilder, *};
use retrono_core::SignalQuality;

pub fn render_playbar(
    playing: bool,
    signal_quality: SignalQuality,
    palette: Palette,
    on_toggle_play: impl Fn(&mut Window, &mut App) + 'static,
    on_prev: impl Fn(&mut Window, &mut App) + 'static,
    on_next: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let play_label = if playing { "Pause" } else { "Play" };
    let led_color = palette.signal_color(signal_quality);

    div()
        .flex()
        .items_center()
        .justify_between()
        .w_full()
        .h(px(72.0))
        .flex_shrink_0()
        .px_4()
        .gap_4()
        .bg(palette.bg_sidebar)
        .border_t_1()
        .border_color(palette.border_subtle)
        // Left: current track summary
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .w(px(260.0))
                .child(
                    div()
                        .size(px(44.0))
                        .rounded_sm()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child("Nothing Playing"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .child("Select a track to begin"),
                        ),
                ),
        )
        // Center: transport + waveform placeholder
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .flex_1()
                .max_w(px(560.0))
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(transport_btn("pb-prev", "Prev", false, palette, on_prev))
                        .child(transport_btn("pb-play", play_label, true, palette, on_toggle_play))
                        .child(transport_btn("pb-next", "Next", false, palette, on_next)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .gap_2()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child("0:00")
                        .child(
                            div()
                                .flex_1()
                                .h(px(14.0))
                                .rounded_sm()
                                .bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle),
                        )
                        .child("0:00"),
                ),
        )
        // Right: signal path LED + zone controls
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .w(px(260.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .h(px(26.0))
                        .rounded_md()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .child(div().size(px(8.0)).rounded_full().bg(led_color))
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .child("Path"),
                        ),
                )
                .child(pill("Queue", palette))
                .child(pill("DSP", palette))
                .child(pill("Zone", palette)),
        )
}

fn transport_btn(
    id: &'static str,
    label: &'static str,
    primary: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(28.0))
        .px_3()
        .rounded_full()
        .cursor_pointer()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .when(primary, |el| {
            el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
        })
        .when(!primary, |el| {
            el.bg(palette.bg_surface)
                .text_color(palette.text_primary)
                .border_1()
                .border_color(palette.border_subtle)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(label)
}

fn pill(label: &'static str, palette: Palette) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .px_2()
        .h(px(26.0))
        .rounded_md()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .text_xs()
        .text_color(palette.text_secondary)
        .child(label)
}
