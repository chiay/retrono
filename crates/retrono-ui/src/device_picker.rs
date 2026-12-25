use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, prelude::FluentBuilder, *};
use retrono_core::{DeviceInfo, DsdStrategy, OutputConfig, OutputMode};

const RESYNC_PRESETS_MS: &[u32] = &[0, 100, 500, 1000];
const ASIO_BUFFERS: &[Option<u32>] = &[None, Some(128), Some(256), Some(512), Some(1024)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceBackendFilter {
    #[default]
    All,
    Wasapi,
    Asio,
}

#[allow(clippy::too_many_arguments)]
pub fn render_device_picker(
    devices: &[DeviceInfo],
    config: &OutputConfig,
    filter: DeviceBackendFilter,
    max_height: f32,
    palette: Palette,
    on_filter: impl Fn(DeviceBackendFilter, &mut Window, &mut App) + Clone + 'static,
    on_select: impl Fn(OutputConfig, &mut Window, &mut App) + Clone + 'static,
    on_open_asio_panel: impl Fn(Option<String>, &mut Window, &mut App) + Clone + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let wasapi_count = devices
        .iter()
        .filter(|d| d.backend.eq_ignore_ascii_case("WASAPI"))
        .count();
    let asio_count = devices
        .iter()
        .filter(|d| d.backend.eq_ignore_ascii_case("ASIO"))
        .count();
    let multi_backend = wasapi_count > 0 && asio_count > 0;

    let active_filter = if multi_backend {
        filter
    } else {
        DeviceBackendFilter::All
    };

    let filtered: Vec<&DeviceInfo> = devices
        .iter()
        .filter(|d| match active_filter {
            DeviceBackendFilter::All => true,
            DeviceBackendFilter::Wasapi => d.backend.eq_ignore_ascii_case("WASAPI"),
            DeviceBackendFilter::Asio => d.backend.eq_ignore_ascii_case("ASIO"),
        })
        .collect();

    let active_dev = devices.iter().find(|dev| {
        config.device_id.as_deref() == Some(dev.id.as_str())
            || (config.device_id.is_none() && dev.is_default)
    });
    let is_asio = active_dev.is_some_and(|d| d.supports_control_panel)
        || config
            .device_id
            .as_deref()
            .is_some_and(|id| id.starts_with("asio:"));

    // GPUI/Taffy requires a definite height on the outer card for `.flex_1().min_h_0().overflow_y_scroll()`
    // to create a real scroll viewport instead of overflowing or squishing rows.
    let chrome_h = 52.0
        + if multi_backend { 34.0 } else { 0.0 }
        + if is_asio { 168.0 } else { 132.0 };
    let list_content_h = (filtered.len().max(1) as f32 * 40.0 + 8.0).max(56.0);
    let card_h = (chrome_h + list_content_h).min(max_height).max(260.0);

    let filter_bar = if multi_backend {
        let mut row = div().flex().flex_shrink_0().items_center().gap_1p5();
        for (id, label, target) in [
            ("dp-f-all", format!("All ({})", devices.len()), DeviceBackendFilter::All),
            ("dp-f-wasapi", format!("WASAPI ({wasapi_count})"), DeviceBackendFilter::Wasapi),
            ("dp-f-asio", format!("ASIO ({asio_count})"), DeviceBackendFilter::Asio),
        ] {
            let active = active_filter == target;
            let cb = on_filter.clone();
            row = row.child(
                div()
                    .id(id)
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .when(active, |el| {
                        el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
                    })
                    .when(!active, |el| {
                        el.bg(palette.bg_sidebar)
                            .text_color(palette.text_secondary)
                            .hover(|s| s.bg(palette.bg_hover))
                    })
                    .on_click(move |_, w, cx| cb(target, w, cx))
                    .child(label),
            );
        }
        Some(row)
    } else {
        None
    };

    let mut list = div()
        .id("dp-device-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .gap_1()
        .pr_1();

    if filtered.is_empty() {
        list = list.child(
            div()
                .flex_shrink_0()
                .py_3()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("No audio output devices found."),
        );
    } else {
        for (idx, dev) in filtered.iter().enumerate() {
            let active = config.device_id.as_deref() == Some(dev.id.as_str())
                || (config.device_id.is_none() && dev.is_default);
            let next_cfg = OutputConfig {
                device_id: Some(dev.id.clone()),
                ..config.clone()
            };
            let cb = on_select.clone();
            let dev_is_asio = dev.backend.eq_ignore_ascii_case("ASIO");
            list = list.child(
                div()
                    .id(("dev", idx))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .h(px(36.0))
                    .min_w_0()
                    .overflow_hidden()
                    .px_2()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |el| el.bg(palette.bg_hover))
                    .when(!active, |el| el.hover(|s| s.bg(palette.bg_hover)))
                    .on_click(move |_, w, cx| cb(next_cfg.clone(), w, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(icon(
                                IconName::Speaker,
                                14.0,
                                if active {
                                    palette.accent_primary
                                } else {
                                    palette.text_secondary
                                },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .truncate()
                                    .text_color(if active {
                                        palette.accent_primary
                                    } else {
                                        palette.text_primary
                                    })
                                    .child(dev.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .text_xs()
                                    .bg(palette.bg_sidebar)
                                    .text_color(if dev_is_asio {
                                        palette.accent_primary
                                    } else {
                                        palette.text_secondary
                                    })
                                    .child(dev.backend.clone()),
                            )
                            .when(active, |el| {
                                el.child(icon(IconName::Check, 13.0, palette.accent_primary))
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
                .when(active, |el| {
                    el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
                })
                .when(!active, |el| {
                    el.bg(palette.bg_sidebar)
                        .text_color(palette.text_secondary)
                        .hover(|s| s.bg(palette.bg_hover))
                })
                .on_click(move |_, w, cx| cb(next.clone(), w, cx))
                .child(format!("{ms}ms")),
        );
    }

    let footer = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .pt_2()
        .gap_2p5()
        .border_t_1()
        .border_color(palette.border_subtle)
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
                    .flex_shrink_0()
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
        );

    div()
        .w(px(380.0))
        .h(px(card_h))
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
        .gap_2p5()
        .child(
            div()
                .flex()
                .flex_shrink_0()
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
        .children(filter_bar)
        .child(list)
        .child(footer)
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
        .when(active, |el| {
            el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
        })
        .when(!active, |el| {
            el.bg(palette.bg_sidebar)
                .text_color(palette.text_secondary)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, w, cx| on_click(w, cx))
        .child(label)
}
