use crate::{icons::icon, theme::Palette, waveform::render_waveform_seekbar};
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
    hover_ratio: Option<f32>,
    queue_open: bool,
    dsp_active: bool,
    zone_group_extra: usize,
    viewport_w: f32,
    on_toggle_play: impl Fn(&mut Window, &mut App) + 'static,
    on_prev: impl Fn(&mut Window, &mut App) + 'static,
    on_next: impl Fn(&mut Window, &mut App) + 'static,
    on_seek: impl Fn(f64, &mut Window, &mut App) + 'static,
    on_hover_wf: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
    on_open_now_playing: impl Fn(&mut Window, &mut App) + 'static,
    on_open_display: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_queue: impl Fn(&mut Window, &mut App) + 'static,
    on_open_dsp: impl Fn(&mut Window, &mut App) + 'static,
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
    let (title, subtitle, artwork_path, waveform) = match playback.current_track.as_ref() {
        Some(track) => {
            let badge = track.format.display_badge();
            let sub = match track
                .artist
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(artist) => format!("{artist} · {badge}"),
                None => badge,
            };
            (
                track.title.clone(),
                sub,
                track.artwork_path.as_deref(),
                track.waveform.as_slice(),
            )
        }
        None => (
            "Nothing Playing".into(),
            "Open an audio file to begin".into(),
            None,
            &[][..],
        ),
    };
    let base_zone = playback
        .active_device
        .clone()
        .unwrap_or_else(|| "Zone".into());
    let zone_label = if zone_group_extra > 0 {
        format!("{base_zone} +{zone_group_extra}")
    } else {
        base_zone
    };

    let compact = viewport_w < 900.0;
    let medium = viewport_w >= 900.0 && viewport_w < 1160.0;
    let (pad_x, bar_gap, left_w, art_size, zone_max_w) = if compact {
        (10.0, 8.0, 164.0, 36.0, 80.0)
    } else if medium {
        (12.0, 12.0, 210.0, 42.0, 96.0)
    } else {
        (16.0, 16.0, 280.0, 44.0, 120.0)
    };

    div()
        .flex()
        .items_center()
        .justify_between()
        .w_full()
        .h(px(76.0))
        .flex_shrink_0()
        .px(px(pad_x))
        .gap(px(bar_gap))
        .bg(palette.bg_sidebar)
        .border_t_1()
        .border_color(palette.border_subtle)
        .child(
            div()
                .id("pb-now-playing")
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap_3()
                .w(px(left_w))
                .min_w_0()
                .rounded_md()
                .p_1()
                .cursor_pointer()
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, w, cx| on_open_now_playing(w, cx))
                .child(crate::views::artwork_box(artwork_path, art_size, false, palette))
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
                .min_w(px(180.0))
                .max_w(px(620.0))
                .gap_1()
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
                        .child(div().w(px(36.0)).text_right().child(fmt_time(playback.position_secs)))
                        .child(render_waveform_seekbar(
                            "pb-waveform",
                            waveform,
                            playback.position_secs,
                            playback.duration_secs,
                            24.0,
                            palette,
                            hover_ratio,
                            on_seek,
                            on_hover_wf,
                        ))
                        .child(div().w(px(36.0)).child(fmt_time(playback.duration_secs))),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .flex_shrink_0()
                .gap_1p5()
                .when(!compact && !medium, |el| el.w(px(280.0)))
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
                .child(
                    div()
                        .id("pb-dsp")
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_md()
                        .cursor_pointer()
                        .when(dsp_active, |el| el.bg(palette.accent_primary))
                        .when(!dsp_active, |el| {
                            el.bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .hover(|s| s.bg(palette.bg_hover))
                        })
                        .on_click(move |_, w, cx| on_open_dsp(w, cx))
                        .child(icon(
                            IconName::SlidersHorizontal,
                            14.0,
                            if dsp_active {
                                rgb(0xFFFFFF)
                            } else {
                                palette.text_primary
                            },
                        ))
                        .when(playback.signal_path.clipping, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(2.0))
                                    .right(px(2.0))
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(rgb(0xF04E58)),
                            )
                        }),
                )
                .child(
                    div()
                        .id("pb-queue")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_md()
                        .cursor_pointer()
                        .when(queue_open, |el| el.bg(palette.accent_primary))
                        .when(!queue_open, |el| {
                            el.bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .hover(|s| s.bg(palette.bg_hover))
                        })
                        .on_click(move |_, w, cx| on_toggle_queue(w, cx))
                        .child(icon(
                            IconName::ListMusic,
                            14.0,
                            if queue_open {
                                rgb(0xFFFFFF)
                            } else {
                                palette.text_primary
                            },
                        )),
                )
                .when(!compact, |el| {
                    el.child(
                        div()
                            .id("pb-display")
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
                            .on_click(move |_, w, cx| on_open_display(w, cx))
                            .child(icon(IconName::Monitor, 14.0, palette.text_primary)),
                    )
                })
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
                        .max_w(px(zone_max_w))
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
