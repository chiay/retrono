use crate::{icons::icon, theme::Palette};
use gpui_kit::{
    assets::IconName,
    component::{scroll::ScrollableElement as _, tooltip::Tooltip},
    prelude::FluentBuilder,
    *,
};
use retrono_core::{DeviceInfo, DsdStrategy, NetworkEndpoint, OutputConfig, OutputMode, ZonesSnapshot};

const RESYNC_PRESETS_MS: &[u32] = &[0, 100, 500, 1000];
const ASIO_BUFFERS: &[Option<u32>] = &[None, Some(128), Some(256), Some(512), Some(1024)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceBackendFilter {
    #[default]
    All,
    Wasapi,
    Asio,
    Network,
}

#[allow(clippy::too_many_arguments)]
pub fn render_device_picker(
    devices: &[DeviceInfo],
    zones: &ZonesSnapshot,
    config: &OutputConfig,
    active_device: Option<&str>,
    output_stage_detail: Option<&str>,
    filter: DeviceBackendFilter,
    max_width: f32,
    max_height: f32,
    palette: Palette,
    on_filter: impl Fn(DeviceBackendFilter, &mut Window, &mut App) + Clone + 'static,
    on_select: impl Fn(OutputConfig, &mut Window, &mut App) + Clone + 'static,
    on_open_asio_panel: impl Fn(Option<String>, &mut Window, &mut App) + Clone + 'static,
    on_select_zone: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_group_zone: impl Fn(String, String, &mut Window, &mut App) + Clone + 'static,
    on_ungroup_zone: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_transfer_zone: impl Fn(String, String, &mut Window, &mut App) + Clone + 'static,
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
    let network_count = devices
        .iter()
        .filter(|d| {
            matches!(
                d.backend.as_str(),
                "ORAT" | "SlimProto" | "AirPlay 2" | "Chromecast" | "UPnP/DLNA"
            )
        })
        .count()
        + zones.discovered_endpoints.len();
    let multi_backend = (wasapi_count > 0 && asio_count > 0) || network_count > 0;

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
            DeviceBackendFilter::Network => matches!(
                d.backend.as_str(),
                "ORAT" | "SlimProto" | "AirPlay 2" | "Chromecast" | "UPnP/DLNA"
            ),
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

    let fallback_notice =
        exclusive_fallback_notice(config, is_asio, active_device, output_stage_detail);

    let zones_max_h = if max_height < 480.0 { 68.0 } else { 120.0 };
    let zones_h = if zones.zones.len() > 1 {
        (zones.zones.len() as f32 * 36.0 + 24.0).min(zones_max_h + 28.0)
    } else {
        0.0
    };

    // GPUI/Taffy requires a definite height on the outer card for `.flex_1().min_h_0().overflow_y_scroll()`
    // to create a real scroll viewport instead of overflowing or squishing rows.
    let shown_endpoints = visible_network_endpoints(active_filter, zones);
    let total_shown = filtered.len() + shown_endpoints.len();
    let chrome_h = 52.0
        + if multi_backend { 34.0 } else { 0.0 }
        + zones_h
        + if is_asio { 168.0 } else { 132.0 }
        + if fallback_notice.is_some() { 30.0 } else { 0.0 };
    let outer_scroll = needs_outer_scroll(chrome_h, max_height);
    let list_content_h = device_list_content_height(total_shown);
    let card_h = (chrome_h + list_content_h).min(max_height).max(260.0);

    let filter_bar = if multi_backend {
        let mut row = div().flex().flex_wrap().flex_shrink_0().items_center().gap_1p5();
        let mut tabs = vec![
            ("dp-f-all", format!("All ({})", devices.len()), DeviceBackendFilter::All),
            ("dp-f-wasapi", format!("WASAPI ({wasapi_count})"), DeviceBackendFilter::Wasapi),
            ("dp-f-asio", format!("ASIO ({asio_count})"), DeviceBackendFilter::Asio),
        ];
        if network_count > 0 {
            tabs.push((
                "dp-f-net",
                format!("Network ({network_count})"),
                DeviceBackendFilter::Network,
            ));
        }
        for (id, label, target) in tabs {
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

    let zones_section = if zones.zones.len() > 1 {
        let active_id = zones.active_zone_id.clone();
        let mut zlist = div()
            .id("dp-zones-list")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .max_h(px(zones_max_h))
            .overflow_y_scrollbar()
            .gap_1();
        for (zi, z) in zones.zones.iter().enumerate() {
            let is_active = z.id == active_id;
            let is_grouped = z.group_id.is_some();
            let zid = z.id.clone();
            let zid_grp = z.id.clone();
            let zid_ungrp = z.id.clone();
            let zid_xfer = z.id.clone();
            let master_id = active_id.clone();
            let from_id = active_id.clone();
            let cb_sel = on_select_zone.clone();
            let cb_grp = on_group_zone.clone();
            let cb_ungrp = on_ungroup_zone.clone();
            let cb_xfer = on_transfer_zone.clone();
            let badge = if z.is_group_master {
                "Master".to_string()
            } else if is_grouped {
                if let Some(d) = z.sync_drift_us {
                    format!("Sync {d}µs")
                } else {
                    "Grouped".to_string()
                }
            } else {
                z.backend.clone()
            };
            zlist = zlist.child(
                div()
                    .id(("zone-row", zi))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .h(px(32.0))
                    .px_2()
                    .gap_1p5()
                    .rounded_sm()
                    .bg(if is_active {
                        palette.bg_hover
                    } else {
                        palette.bg_sidebar
                    })
                    .child(
                        div()
                            .id(("zone-sel", zi))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .on_click(move |_, w, cx| cb_sel(zid.clone(), w, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(if is_active {
                                        palette.accent_text
                                    } else {
                                        palette.text_primary
                                    })
                                    .child(z.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(badge),
                            ),
                    )
                    .when(!is_active, |el| {
                        el.child(
                            div()
                                .id(("zone-xfer", zi))
                                .flex_shrink_0()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .bg(palette.bg_surface)
                                .text_color(palette.text_secondary)
                                .hover(|s| s.bg(palette.bg_hover))
                                .on_click(move |_, w, cx| {
                                    cb_xfer(from_id.clone(), zid_xfer.clone(), w, cx);
                                })
                                .child("Transfer"),
                        )
                        .child(if is_grouped {
                            div()
                                .id(("zone-ungrp", zi))
                                .flex_shrink_0()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .bg(palette.bg_surface)
                                .text_color(palette.accent_text)
                                .on_click(move |_, w, cx| cb_ungrp(zid_ungrp.clone(), w, cx))
                                .child("Ungroup")
                                .into_any_element()
                        } else {
                            div()
                                .id(("zone-grp", zi))
                                .flex_shrink_0()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .bg(palette.bg_surface)
                                .text_color(palette.text_secondary)
                                .hover(|s| s.bg(palette.bg_hover))
                                .on_click(move |_, w, cx| {
                                    cb_grp(master_id.clone(), zid_grp.clone(), w, cx);
                                })
                                .child("Group")
                                .into_any_element()
                        })
                    }),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap_1()
                .pb_2()
                .border_b_1()
                .border_color(palette.border_subtle)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .child("Zones & Multi-Room"),
                )
                .child(zlist),
        )
    } else {
        None
    };

    let mut list = div()
        .flex()
        .flex_col()
        .when(outer_scroll, |el| el.h(px(140.0)).flex_shrink_0())
        .when(!outer_scroll, |el| el.flex_1().min_h(px(96.0)))
        .w_full()
        .gap_1()
        .pr_1();

    if total_shown == 0 {
        list = list.child(
            div()
                .flex_shrink_0()
                .py_3()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(if active_filter == DeviceBackendFilter::Network {
                    "No network audio endpoints discovered."
                } else {
                    "No audio output devices found."
                }),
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
                                    palette.accent_text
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
                                        palette.accent_text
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
                                        palette.accent_text
                                    } else {
                                        palette.text_secondary
                                    })
                                    .child(dev.backend.clone()),
                            )
                            .when(active, |el| {
                                el.child(icon(IconName::Check, 13.0, palette.accent_text))
                            }),
                    ),
            );
        }

        for (idx, ep) in shown_endpoints.iter().enumerate() {
            let active = zones.active_zone_id == ep.id;
            let ep_id = ep.id.clone();
            let cb_ep = on_select_zone.clone();
            list = list.child(
                div()
                    .id(("net-ep", idx))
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
                    .on_click(move |_, w, cx| cb_ep(ep_id.clone(), w, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(icon(
                                IconName::Wifi,
                                14.0,
                                if active {
                                    palette.accent_text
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
                                            .truncate()
                                            .text_sm()
                                            .text_color(if active {
                                                palette.accent_text
                                            } else {
                                                palette.text_primary
                                            })
                                            .child(ep.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                            .child(format!("{}:{}", ep.host, ep.control_port)),
                                    ),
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
                                    .text_color(palette.text_secondary)
                                    .child(ep.kind.label()),
                            )
                            .when(active, |el| {
                                el.child(icon(IconName::Check, 13.0, palette.accent_text))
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
        .when_some(fallback_notice, |el, msg| {
            let msg_tip = msg.clone();
            el.child(
                div()
                    .id("dp-excl-fallback")
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .w_full()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(palette.bg_sidebar)
                    .border_1()
                    .border_color(palette.signal_low)
                    .tooltip(move |w, cx| Tooltip::new(msg_tip.clone()).build(w, cx))
                    .child(
                        div()
                            .size(px(6.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(palette.signal_low),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_primary)
                            .child(msg),
                    ),
            )
        })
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
                    .text_color(palette.accent_text)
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

    let card = div()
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
        .children(filter_bar);

    if outer_scroll {
        card.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap_2p5()
                .children(zones_section)
                .child(list.overflow_y_scrollbar().id("dp-device-list"))
                .child(footer)
                .overflow_y_scrollbar()
                .id("dp-scroll-body"),
        )
    } else {
        card.children(zones_section)
            .child(list.overflow_y_scrollbar().id("dp-device-list"))
            .child(footer)
    }
}

fn needs_outer_scroll(chrome_h: f32, max_height: f32) -> bool {
    chrome_h + 96.0 > max_height
}

fn visible_network_endpoints(
    filter: DeviceBackendFilter,
    zones: &ZonesSnapshot,
) -> &[NetworkEndpoint] {
    if filter == DeviceBackendFilter::Network {
        &zones.discovered_endpoints
    } else {
        &[]
    }
}

fn device_list_content_height(total_shown: usize) -> f32 {
    (total_shown.max(1) as f32 * 40.0 + 8.0).max(56.0)
}

fn exclusive_fallback_notice(
    config: &OutputConfig,
    is_asio: bool,
    active_device: Option<&str>,
    output_stage_detail: Option<&str>,
) -> Option<String> {
    if is_asio
        || config.mode != OutputMode::Exclusive
        || active_device != Some("WASAPI Shared")
    {
        return None;
    }
    let reason = output_stage_detail.and_then(|d| {
        d.split_once("(Exclusive fallback: ")
            .map(|(_, rest)| rest.trim_end_matches(')').trim())
            .filter(|r| !r.is_empty())
    });
    Some(match reason {
        Some(r) => format!("Active: WASAPI Shared ({r})"),
        None => "Active: WASAPI Shared (Exclusive mode unavailable)".into(),
    })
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

#[cfg(test)]
mod tests {
    use super::{
        device_list_content_height, exclusive_fallback_notice, needs_outer_scroll,
        visible_network_endpoints, DeviceBackendFilter,
    };
    use retrono_core::{
        EndpointCapabilities, EndpointKind, NetworkEndpoint, OutputConfig, OutputMode,
        ZonesSnapshot,
    };

    #[test]
    fn network_filter_shows_discovered_endpoints_and_grows_list_height() {
        let ep = NetworkEndpoint {
            id: "orat:pi".into(),
            name: "Raspberry Pi DAC".into(),
            kind: EndpointKind::Orat,
            host: "192.168.1.42".into(),
            control_port: 9400,
            audio_port: 9401,
            capabilities: EndpointCapabilities::default(),
            online: true,
        };
        let zones = ZonesSnapshot {
            active_zone_id: String::new(),
            zones: Vec::new(),
            discovered_endpoints: vec![ep],
        };

        assert_eq!(visible_network_endpoints(DeviceBackendFilter::All, &zones).len(), 0);
        assert_eq!(visible_network_endpoints(DeviceBackendFilter::Wasapi, &zones).len(), 0);
        assert_eq!(visible_network_endpoints(DeviceBackendFilter::Asio, &zones).len(), 0);
        assert_eq!(visible_network_endpoints(DeviceBackendFilter::Network, &zones).len(), 1);
        assert!(device_list_content_height(2) > device_list_content_height(1));
    }

    #[test]
    fn short_viewport_with_asio_and_zones_enables_outer_scroll() {
        // ASIO (168) + multi-backend (34) + zones (96) + header (52) = 350; 350 + 96 = 446 > 430.
        assert!(needs_outer_scroll(350.0, 430.0));
        // Standard viewport without ASIO/zones: 184 + 96 = 280 <= 520.
        assert!(!needs_outer_scroll(184.0, 520.0));
    }

    #[test]
    fn exclusive_fallback_notice_reports_only_on_wasapi_fallback() {
        let excl = OutputConfig {
            mode: OutputMode::Exclusive,
            ..Default::default()
        };
        let shared = OutputConfig {
            mode: OutputMode::Shared,
            ..Default::default()
        };

        assert_eq!(
            exclusive_fallback_notice(
                &excl,
                false,
                Some("WASAPI Shared"),
                Some("Speakers · 24-bit/48000 Hz (Exclusive fallback: device in use)"),
            ),
            Some("Active: WASAPI Shared (device in use)".into())
        );
        assert_eq!(
            exclusive_fallback_notice(&excl, false, Some("WASAPI Shared"), Some("Speakers")),
            Some("Active: WASAPI Shared (Exclusive mode unavailable)".into())
        );
        assert_eq!(
            exclusive_fallback_notice(&excl, false, Some("WASAPI Exclusive"), None),
            None
        );
        assert_eq!(
            exclusive_fallback_notice(&shared, false, Some("WASAPI Shared"), None),
            None
        );
        assert_eq!(
            exclusive_fallback_notice(&excl, true, Some("WASAPI Shared"), None),
            None
        );
    }
}
