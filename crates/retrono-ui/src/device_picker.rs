use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, prelude::FluentBuilder, *};
use retrono_core::{DeviceInfo, DsdStrategy, OutputConfig, OutputMode};

const RESYNC_PRESETS_MS: &[u32] = &[0, 100, 500, 1000];
const ASIO_BUFFERS: &[Option<u32>] = &[None, Some(128), Some(256), Some(512), Some(1024)];

pub fn render_device_picker(
    devices: &[DeviceInfo],
    config: &OutputConfig,
    palette: Palette,
    on_select: impl Fn(OutputConfig, &mut Window, &mut App) + Clone + 'static,
    on_open_asio_panel: impl Fn(Option<String>, &mut Window, &mut App) + Clone + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let active_dev = devices.iter().find(|dev| {
        config.device_id.as_deref() == Some(dev.id.as_str())
            || (config.device_id.is_none() && dev.is_default)
    });
    let is_asio = active_dev.is_some_and(|d| d.supports_control_panel)
        || config
            .device_id
            .as_deref()
            .is_some_and(|id| id.starts_with("asio:"));
    let mut list = div()
        .id("dp-device-list")
        .flex()
        .flex_col()
        .w_full()
        .max_h(px(260.0))
        .overflow_y_scroll()
        .gap_1();
    if devices.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("No audio output devices found."),
        );
    } else {
        for (idx, dev) in devices.iter().enumerate() {
            let active = config.device_id.as_deref() == Some(dev.id.as_str())
                || (config.device_id.is_none() && dev.is_default);
            let next_cfg = OutputConfig {
                device_id: Some(dev.id.clone()),
                ..config.clone()
            };
            let cb = on_select.clone();
            list = list.child(
                div()
                    .id(("dev", idx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .px_2p5()
                    .py_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |el| el.bg(palette.bg_hover))
                    .when(!active, |el| el.hover(|s| s.bg(palette.bg_hover)))
                    .on_click(move |_, w, cx| cb(next_cfg.clone(), w, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .w_full()
                            .min_w_0()
                            .child(icon(
                                IconName::Speaker,
                                15.0,
                                if active {
                                    palette.accent_primary
                                } else {
                                    palette.text_secondary
                                },
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .w_full()
                                            .text_sm()
                                            .truncate()
                                            .text_color(if active {
                                                palette.accent_primary
                                            } else {
                                                palette.text_primary
                                            })
                                            .child(dev.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .text_xs()
                                            .truncate()
                                            .text_color(palette.text_secondary)
                                            .child(dev.backend.clone()),
                                    ),
                            )
                            .when(active, |el| {
                                el.child(icon(IconName::Check, 14.0, palette.accent_primary))
                            }),
                    ),
            );
        }
    }

    let excl_cfg = OutputConfig {
        mode: OutputMode::Exclusive,
        ..config.clone()
    };
    let shared_cfg = OutputConfig {
        mode: OutputMode::Shared,
        ..config.clone()
    };
    let cb_excl = on_select.clone();
    let cb_shared = on_select.clone();

    let mut delay_row = div().flex().items_center().flex_shrink_0().gap_1();
    for &ms in RESYNC_PRESETS_MS {
        let active = config.resync_delay_ms == ms;
        let next = OutputConfig {
            resync_delay_ms: ms,
            ..config.clone()
        };
        let cb = on_select.clone();
        delay_row = delay_row.child(
            div()
                .id(("delay", ms as usize))
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .when(active, |el| el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF)))
                .when(!active, |el| {
                    el.bg(palette.bg_sidebar)
                        .text_color(palette.text_secondary)
                        .hover(|s| s.bg(palette.bg_hover))
                })
                .on_click(move |_, w, cx| cb(next.clone(), w, cx))
                .child(format!("{ms}ms")),
        );
    }

    div()
        .w(px(360.0))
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
                .w_full()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Audio Output Zone"),
                )
                .child(
                    div()
                        .id("dp-close")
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
        .child(list)
        .child(
            div()
                .pt_2()
                .border_t_1()
                .border_color(palette.border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(if is_asio { "ASIO Buffer" } else { "Mode" }),
                )
                .when(!is_asio, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .gap_1()
                            .child(mode_btn(
                                "mode-excl",
                                "Exclusive",
                                config.mode == OutputMode::Exclusive,
                                palette,
                                move |w, cx| {
                                    cb_excl(excl_cfg.clone(), w, cx);
                                },
                            ))
                            .child(mode_btn(
                                "mode-shared",
                                "Shared",
                                config.mode == OutputMode::Shared,
                                palette,
                                move |w, cx| {
                                    cb_shared(shared_cfg.clone(), w, cx);
                                },
                            )),
                    )
                })
                .when(is_asio, |el| {
                    let mut buf_row = div().flex().flex_shrink_0().gap_1();
                    for (bi, &bs) in ASIO_BUFFERS.iter().enumerate() {
                        let active = config.asio_buffer_size == bs;
                        let next = OutputConfig {
                            asio_buffer_size: bs,
                            ..config.clone()
                        };
                        let cb = on_select.clone();
                        let label = match bs {
                            None => "Auto",
                            Some(128) => "128",
                            Some(256) => "256",
                            Some(512) => "512",
                            _ => "1024",
                        };
                        buf_row = buf_row.child(mode_btn(
                            match bi {
                                0 => "asio-b0",
                                1 => "asio-b1",
                                2 => "asio-b2",
                                3 => "asio-b3",
                                _ => "asio-b4",
                            },
                            label,
                            active,
                            palette,
                            move |w, cx| cb(next.clone(), w, cx),
                        ));
                    }
                    el.child(buf_row)
                }),
        )
        .when(is_asio, |el| {
            let dev_id = config.device_id.clone();
            let cb_panel = on_open_asio_panel.clone();
            el.child(
                div()
                    .id("asio-control-panel")
                    .flex()
                    .items_center()
                    .justify_center()
                    .py_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(palette.bg_sidebar)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .text_xs()
                    .text_color(palette.accent_primary)
                    .hover(|s| s.bg(palette.bg_hover))
                    .on_click(move |_, w, cx| cb_panel(dev_id.clone(), w, cx))
                    .child("Open ASIO Control Panel"),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .gap_2()
                .child(div().text_xs().text_color(palette.text_secondary).child("DSD"))
                .child({
                    let mut dsd_row = div().flex().flex_shrink_0().gap_1();
                    for (id, label, strat) in [
                        ("dsd-nat", "Native", DsdStrategy::Native),
                        ("dsd-dop", "DoP", DsdStrategy::DoP),
                        ("dsd-pcm", "PCM", DsdStrategy::ConvertToPcm),
                    ] {
                        let next = OutputConfig {
                            dsd_strategy: strat,
                            ..config.clone()
                        };
                        let cb = on_select.clone();
                        dsd_row = dsd_row.child(mode_btn(
                            id,
                            label,
                            config.dsd_strategy == strat,
                            palette,
                            move |w, cx| cb(next.clone(), w, cx),
                        ));
                    }
                    dsd_row
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .flex_shrink_0()
                        .text_color(palette.text_secondary)
                        .child("Resync Delay"),
                )
                .child(delay_row),
        )
}

fn mode_btn(
    id: &'static str,
    label: &'static str,
    active: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .text_xs()
        .when(active, |el| el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF)))
        .when(!active, |el| {
            el.bg(palette.bg_sidebar)
                .text_color(palette.text_secondary)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, w, cx| on_click(w, cx))
        .child(label)
}
