use crate::{icons::icon, theme::Palette, waveform::render_waveform_seekbar};
use gpui_kit::{
    assets::IconName, component::tooltip::Tooltip, prelude::FluentBuilder, *,
};
use retrono_core::{PlaybackState, RepeatMode};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

fn fmt_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn volume_icon_name(muted: bool, volume: f32) -> IconName {
    if muted || volume <= 0.001 {
        IconName::VolumeX
    } else {
        IconName::Volume2
    }
}

fn volume_tooltip_text(muted: bool, volume: f32) -> String {
    if muted {
        "Muted (Right-click to Unmute)".to_string()
    } else {
        format!(
            "Volume {}% (Right-click to Mute)",
            (volume.clamp(0.0, 1.0) * 100.0).round() as u32
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_playbar(
    playback: &PlaybackState,
    shuffle: bool,
    repeat: RepeatMode,
    palette: Palette,
    hover_ratio: Option<f32>,
    scrub_ratio: Option<f32>,
    queue_open: bool,
    vol_open: bool,
    dsp_active: bool,
    zone_group_extra: usize,
    viewport_w: f32,
    on_toggle_shuffle: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_play: impl Fn(&mut Window, &mut App) + 'static,
    on_prev: impl Fn(&mut Window, &mut App) + 'static,
    on_next: impl Fn(&mut Window, &mut App) + 'static,
    on_cycle_repeat: impl Fn(&mut Window, &mut App) + 'static,
    on_seek: impl Fn(f64, &mut Window, &mut App) + Clone + 'static,
    on_scrub: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
    on_hover_wf: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
    on_open_now_playing: impl Fn(&mut Window, &mut App) + 'static,
    on_open_display: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_queue: impl Fn(&mut Window, &mut App) + 'static,
    on_open_dsp: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_volume: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_mute: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_signal_path: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_devices: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let play_icon = if playback.playing {
        IconName::Pause
    } else {
        IconName::Play
    };
    let vol_icon = volume_icon_name(playback.muted, playback.volume);
    let vol_tooltip = volume_tooltip_text(playback.muted, playback.volume);
    let led_color = palette.signal_color(playback.signal_path.overall_quality());
    let (title, artist_subtitle, badge_opt, artwork_path, waveform) =
        match playback.current_track.as_ref() {
            Some(track) => {
                let badge = track.format.display_badge();
                let artist = track
                    .artist
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                (
                    track.title.clone(),
                    artist,
                    Some(badge),
                    track.artwork_path.as_deref(),
                    track.waveform.clone(),
                )
            }
            None => (
                "Nothing Playing".into(),
                Some("Open an audio file to begin".into()),
                None,
                None,
                Arc::from([]),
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

    let display_pos = scrub_ratio
        .filter(|_| playback.duration_secs > 0.0)
        .map(|r| r.clamp(0.0, 1.0) as f64 * playback.duration_secs)
        .unwrap_or(playback.position_secs);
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
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .min_w_0()
                                .overflow_hidden()
                                .when_some(artist_subtitle, |el, artist| {
                                    el.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                            .truncate()
                                            .child(artist),
                                    )
                                })
                                .when_some(badge_opt, |el, badge| {
                                    let badge_el = if compact || medium {
                                        crate::format_badge::render_compact_codec_pill(
                                            &badge, palette,
                                        )
                                    } else {
                                        crate::format_badge::render_split_format_badge(
                                            &badge, None, palette,
                                        )
                                    };
                                    el.child(badge_el)
                                }),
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
                .child({
                    let has_track = playback.current_track.is_some();
                    let repeat_icon = if repeat == RepeatMode::One {
                        IconName::Repeat1
                    } else {
                        IconName::Repeat
                    };
                    let repeat_tooltip = match repeat {
                        RepeatMode::Off => "Repeat: Off (Click for Repeat All)",
                        RepeatMode::All => "Repeat: All (Click for Repeat One)",
                        RepeatMode::One => "Repeat: One (Click to turn Off)",
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(if compact { 8.0 } else { 12.0 }))
                        .child(mode_transport_btn(
                            "pb-shuffle",
                            IconName::Shuffle,
                            shuffle,
                            if shuffle {
                                "Shuffle: On (Click to disable)"
                            } else {
                                "Shuffle: Off (Disables Albums & Radio)"
                            },
                            palette,
                            on_toggle_shuffle,
                        ))
                        .child(transport_btn(
                            "pb-prev",
                            IconName::SkipBack,
                            false,
                            has_track,
                            if has_track { "Previous Track" } else { "No track loaded" },
                            palette,
                            on_prev,
                        ))
                        .child(transport_btn(
                            "pb-play",
                            play_icon,
                            true,
                            has_track,
                            if !has_track {
                                "No track loaded"
                            } else if playback.playing {
                                "Pause (Space)"
                            } else {
                                "Play (Space)"
                            },
                            palette,
                            on_toggle_play,
                        ))
                        .child(transport_btn(
                            "pb-next",
                            IconName::SkipForward,
                            false,
                            has_track,
                            if has_track { "Next Track" } else { "No track loaded" },
                            palette,
                            on_next,
                        ))
                        .child(mode_transport_btn(
                            "pb-repeat",
                            repeat_icon,
                            repeat != RepeatMode::Off,
                            repeat_tooltip,
                            palette,
                            on_cycle_repeat,
                        ))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .gap_2()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(
                            div()
                                .w(px(42.0))
                                .flex_shrink_0()
                                .text_right()
                                .child(fmt_time(display_pos)),
                        )
                        .child(render_waveform_seekbar(
                            "pb-waveform",
                            waveform,
                            playback.position_secs,
                            playback.duration_secs,
                            24.0,
                            -68.0,
                            palette,
                            hover_ratio,
                            scrub_ratio,
                            on_seek,
                            on_scrub,
                            on_hover_wf,
                        ))
                        .child(
                            div()
                                .w(px(42.0))
                                .flex_shrink_0()
                                .child(fmt_time(playback.duration_secs)),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .flex_shrink_0()
                .gap_1p5()
                .when(!compact && !medium, |el| el.min_w(px(280.0)))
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
                        .tooltip(|w, cx| Tooltip::new("Signal Path").build(w, cx))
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
                        .tooltip(|w, cx| Tooltip::new("Retrono DSP").build(w, cx))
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
                                    .bg(palette.error_bg),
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
                        .tooltip(|w, cx| Tooltip::new("Play Queue").build(w, cx))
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
                .child(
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
                        .tooltip(|w, cx| Tooltip::new("Display Mode").build(w, cx))
                        .on_click(move |_, w, cx| on_open_display(w, cx))
                        .child(icon(IconName::Monitor, 14.0, palette.text_primary)),
                )
                .child(
                    div()
                        .id("pb-mute")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_md()
                        .cursor_pointer()
                        .tooltip(move |w, cx| Tooltip::new(vol_tooltip.clone()).build(w, cx))
                        .when(vol_open, |el| el.bg(palette.accent_primary))
                        .when(!vol_open, |el| {
                            el.bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .hover(|s| s.bg(palette.bg_hover))
                        })
                        .on_mouse_down(MouseButton::Right, move |_, w, cx| {
                            w.prevent_default();
                            cx.stop_propagation();
                            on_toggle_mute(w, cx);
                        })
                        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, w, cx| on_toggle_volume(w, cx))
                        .child(icon(
                            vol_icon,
                            14.0,
                            if vol_open {
                                rgb(0xFFFFFF)
                            } else if playback.muted || playback.volume <= 0.001 {
                                palette.accent_text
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
                        .overflow_hidden()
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
                        .tooltip(|w, cx| Tooltip::new("Audio Output Zone").build(w, cx))
                        .on_click(move |_, w, cx| on_toggle_devices(w, cx))
                        .child(
                            div()
                                .flex_shrink_0()
                                .child(icon(IconName::Speaker, 14.0, palette.text_secondary)),
                        )
                        .child(div().min_w_0().truncate().child(zone_label)),
                ),
        )
}

fn mode_transport_btn(
    id: &'static str,
    name: IconName,
    active: bool,
    tooltip: &'static str,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if active {
        rgb(0xFFFFFF)
    } else {
        palette.text_secondary
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.0))
        .rounded_full()
        .cursor_pointer()
        .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
        .when(active, |el| el.bg(palette.accent_primary))
        .when(!active, |el| {
            el.bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(icon(name, 13.0, fg))
}

fn transport_btn(
    id: &'static str,
    name: IconName,
    primary: bool,
    enabled: bool,
    tooltip: &'static str,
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
        .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
        .when(primary, |el| el.bg(palette.accent_primary))
        .when(!primary, |el| {
            el.bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
        })
        .when(enabled, |el| {
            el.cursor_pointer()
                .when(!primary, |el| el.hover(|s| s.bg(palette.bg_hover)))
                .on_click(move |_, window, cx| on_click(window, cx))
        })
        .when(!enabled, |el| el.opacity(0.4))
        .child(icon(name, icon_size, color))
}

fn volume_ratio_from_x(pos_x: f32, bounds: Bounds<Pixels>) -> f32 {
    let pad = 7.0f32;
    let usable = (f32::from(bounds.size.width) - pad * 2.0).max(1.0);
    ((pos_x - f32::from(bounds.origin.x) - pad) / usable).clamp(0.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
pub fn render_volume_popover(
    playback: &PlaybackState,
    dragging: bool,
    palette: Palette,
    on_set_volume: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
    on_drag_change: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
    on_toggle_mute: impl Fn(&mut Window, &mut App) + Clone + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let effective = if playback.muted {
        0.0
    } else {
        playback.volume.clamp(0.0, 1.0)
    };
    let pct_text = if playback.muted {
        "Muted".to_string()
    } else {
        format!("{}%", (playback.volume.clamp(0.0, 1.0) * 100.0).round() as u32)
    };
    let vol_icon = volume_icon_name(playback.muted, playback.volume);

    let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let b_pre = bounds_cell.clone();
    let b_down = bounds_cell;

    let accent = palette.accent_primary;
    let track_bg = palette.border_popover;
    let thumb_color = rgb(0xFFFFFF);
    let cb_down = on_set_volume.clone();
    let cb_move = on_set_volume.clone();
    let cb_wheel = on_set_volume.clone();
    let cb_step_dn = on_set_volume.clone();
    let cb_step_up = on_set_volume;
    let cb_drag_down = on_drag_change.clone();
    let cb_drag_move_end = on_drag_change.clone();
    let cb_drag_up = on_drag_change;
    let cb_hdr_mute = on_toggle_mute.clone();
    let cur_vol = playback.volume.clamp(0.0, 1.0);

    let slider_canvas = canvas(
        move |bounds, _, _| {
            b_pre.set(bounds);
        },
        move |bounds, _, window, _| {
            if dragging {
                let cb_move_win = cb_move.clone();
                let cb_drag_end_win = cb_drag_move_end.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if ev.pressed_button != Some(MouseButton::Left) {
                        cb_drag_end_win(false, window, cx);
                    } else {
                        let r = volume_ratio_from_x(f32::from(ev.position.x), bounds);
                        cb_move_win(r, window, cx);
                    }
                });
                let cb_drag_up_win = cb_drag_up.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        cb_drag_up_win(false, window, cx);
                    }
                });
            }

            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 8.0 || h <= 4.0 {
                return;
            }
            let track_h = 6.0f32;
            let track_y = f32::from(bounds.origin.y) + (h - track_h) * 0.5;
            let ox = f32::from(bounds.origin.x);
            let pad = 7.0f32;
            let usable = (w - pad * 2.0).max(1.0);
            let fill_w = usable * effective;

            window.paint_quad(
                fill(
                    Bounds::new(point(px(ox + pad), px(track_y)), size(px(usable), px(track_h))),
                    track_bg,
                )
                .corner_radii(px(track_h * 0.5)),
            );
            if fill_w > 0.5 {
                window.paint_quad(
                    fill(
                        Bounds::new(point(px(ox + pad), px(track_y)), size(px(fill_w), px(track_h))),
                        accent,
                    )
                    .corner_radii(px(track_h * 0.5)),
                );
            }
            let thumb_r = 7.0f32;
            let tx = ox + pad + fill_w - thumb_r;
            let ty = f32::from(bounds.origin.y) + h * 0.5 - thumb_r;
            window.paint_quad(
                fill(
                    Bounds::new(point(px(tx), px(ty)), size(px(thumb_r * 2.0), px(thumb_r * 2.0))),
                    thumb_color,
                )
                .corner_radii(px(thumb_r)),
            );
        },
    )
    .size_full();

    div()
        .id("vol-popover")
        .w(px(240.0))
        .occlude()
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll(move |ev, w, cx| {
            cx.stop_propagation();
            let dy = f32::from(ev.delta.pixel_delta(px(16.0)).y);
            if dy.abs() > 0.1 {
                let step = if dy > 0.0 { 0.05 } else { -0.05 };
                cb_wheel((cur_vol + step).clamp(0.0, 1.0), w, cx);
            }
        })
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
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .id("vol-hdr-mute")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(22.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(palette.bg_hover))
                                .tooltip(|w, cx| Tooltip::new("Toggle Mute").build(w, cx))
                                .on_click(move |_, w, cx| cb_hdr_mute(w, cx))
                                .child(icon(vol_icon, 14.0, palette.text_primary)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Volume"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if playback.muted {
                                    palette.accent_text
                                } else {
                                    palette.text_secondary
                                })
                                .child(pct_text),
                        )
                        .child(
                            div()
                                .id("vol-close")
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
                ),
        )
        .child(
            div()
                .id("vol-slider")
                .w_full()
                .h(px(24.0))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    let r = volume_ratio_from_x(f32::from(ev.position.x), b_down.get());
                    cb_drag_down(true, w, cx);
                    cb_down(r, w, cx);
                })
                .child(slider_canvas),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .id("vol-mute-btn")
                        .px_2p5()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .text_xs()
                        .when(playback.muted, |el| {
                            el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
                        })
                        .when(!playback.muted, |el| {
                            el.bg(palette.bg_sidebar)
                                .text_color(palette.text_primary)
                                .hover(|s| s.bg(palette.bg_hover))
                        })
                        .on_click(move |_, w, cx| on_toggle_mute(w, cx))
                        .child(if playback.muted { "Unmute" } else { "Mute" }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .id("vol-down")
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .bg(palette.bg_sidebar)
                                .text_color(palette.text_secondary)
                                .hover(|s| s.bg(palette.bg_hover))
                                .on_click(move |_, w, cx| {
                                    cb_step_dn((cur_vol - 0.05).clamp(0.0, 1.0), w, cx);
                                })
                                .child("-5%"),
                        )
                        .child(
                            div()
                                .id("vol-up")
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .bg(palette.bg_sidebar)
                                .text_color(palette.text_secondary)
                                .hover(|s| s.bg(palette.bg_hover))
                                .on_click(move |_, w, cx| {
                                    cb_step_up((cur_vol + 0.05).clamp(0.0, 1.0), w, cx);
                                })
                                .child("+5%"),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{volume_icon_name, volume_ratio_from_x, volume_tooltip_text};
    use gpui_kit::{Bounds, assets::IconName, point, px, size};

    #[test]
    fn volume_icon_unifies_muted_and_zero() {
        assert_eq!(volume_icon_name(true, 0.8), IconName::VolumeX);
        assert_eq!(volume_icon_name(false, 0.0), IconName::VolumeX);
        assert_eq!(volume_icon_name(false, 0.0005), IconName::VolumeX);
        assert_eq!(volume_icon_name(false, 0.5), IconName::Volume2);
    }

    #[test]
    fn volume_tooltip_reflects_mute_and_level() {
        assert_eq!(volume_tooltip_text(true, 0.5), "Muted (Right-click to Unmute)");
        assert_eq!(
            volume_tooltip_text(false, 0.754),
            "Volume 75% (Right-click to Mute)"
        );
        assert_eq!(
            volume_tooltip_text(false, 0.0),
            "Volume 0% (Right-click to Mute)"
        );
    }

    #[test]
    fn volume_ratio_clamps_outside_slider_bounds() {
        let bounds = Bounds::new(point(px(100.0), px(20.0)), size(px(214.0), px(24.0)));
        assert_eq!(volume_ratio_from_x(50.0, bounds), 0.0);
        assert_eq!(volume_ratio_from_x(107.0, bounds), 0.0);
        assert!((volume_ratio_from_x(207.0, bounds) - 0.5).abs() < 1e-4);
        assert_eq!(volume_ratio_from_x(307.0, bounds), 1.0);
        assert_eq!(volume_ratio_from_x(500.0, bounds), 1.0);
    }
}
