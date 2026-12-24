use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, prelude::FluentBuilder, *};
use retrono_core::PlaybackState;

fn fmt_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

#[allow(clippy::too_many_arguments)]
pub fn render_playbar(
    playback: &PlaybackState,
    palette: Palette,
    on_toggle_play: impl Fn(&mut Window, &mut App) + 'static,
    on_prev: impl Fn(&mut Window, &mut App) + 'static,
    on_next: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_mute: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_signal_path: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_devices: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let play_icon = if playback.playing {
        IconName::Pause
    } else {
        IconName::Play
    };
    let vol_icon = if playback.muted {
        IconName::VolumeX
    } else {
        IconName::Volume2
    };
    let led_color = palette.signal_color(playback.signal_path.overall_quality());
    let (title, subtitle) = match playback.current_track.as_ref() {
        Some(track) => (track.title.clone(), track.format.display_badge()),
        None => ("Nothing Playing".into(), "Open an audio file to begin".into()),
    };
    let ratio = if playback.duration_secs > 0.0 {
        (playback.position_secs / playback.duration_secs).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let zone_label = playback
        .active_device
        .clone()
        .unwrap_or_else(|| "Zone".into());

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
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .w(px(280.0))
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(44.0))
                        .flex_shrink_0()
                        .rounded_sm()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .child(icon(IconName::Disc3, 20.0, palette.text_secondary)),
                )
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
                                .child(title),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .truncate()
                                .child(subtitle),
                        ),
                ),
        )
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
                        .child(transport_btn("pb-prev", IconName::SkipBack, false, palette, on_prev))
                        .child(transport_btn("pb-play", play_icon, true, palette, on_toggle_play))
                        .child(transport_btn("pb-next", IconName::SkipForward, false, palette, on_next)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .gap_2()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(fmt_time(playback.position_secs))
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .h(px(6.0))
                                .rounded_full()
                                .bg(palette.bg_surface)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(ratio))
                                        .bg(palette.accent_primary),
                                ),
                        )
                        .child(fmt_time(playback.duration_secs)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_1p5()
                .w(px(280.0))
                .child(
                    div()
                        .id("pb-signal-path")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .h(px(28.0))
                        .rounded_md()
                        .cursor_pointer()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| on_toggle_signal_path(w, cx))
                        .child(div().size(px(8.0)).rounded_full().bg(led_color))
                        .child(icon(IconName::AudioWaveform, 14.0, palette.text_primary)),
                )
                .child(icon_pill("pb-queue", IconName::ListMusic, palette))
                .child(icon_pill("pb-dsp", IconName::SlidersHorizontal, palette))
                .child(
                    div()
                        .id("pb-mute")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_md()
                        .cursor_pointer()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| on_toggle_mute(w, cx))
                        .child(icon(
                            vol_icon,
                            14.0,
                            if playback.muted {
                                palette.accent_primary
                            } else {
                                palette.text_primary
                            },
                        )),
                )
                .child(
                    div()
                        .id("pb-zone")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .max_w(px(124.0))
                        .px_2()
                        .h(px(28.0))
                        .rounded_md()
                        .cursor_pointer()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_xs()
                        .text_color(palette.text_primary)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| on_toggle_devices(w, cx))
                        .child(icon(IconName::Speaker, 14.0, palette.text_secondary))
                        .child(div().min_w_0().truncate().child(zone_label)),
                ),
        )
}

fn transport_btn(
    id: &'static str,
    name: IconName,
    primary: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (btn_size, icon_size, color) = if primary {
        (34.0, 16.0, rgb(0xFFFFFF))
    } else {
        (28.0, 15.0, palette.text_primary)
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(btn_size))
        .rounded_full()
        .cursor_pointer()
        .when(primary, |el| el.bg(palette.accent_primary))
        .when(!primary, |el| {
            el.bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(icon(name, icon_size, color))
}

fn icon_pill(id: &'static str, name: IconName, palette: Palette) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(28.0))
        .rounded_md()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .child(icon(name, 14.0, palette.text_secondary))
}
