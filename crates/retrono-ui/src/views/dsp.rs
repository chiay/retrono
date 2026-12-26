use crate::{icons::icon, layout::LayoutMetrics, theme::Palette, views::dsp_eq_canvas::render_eq_canvas};
use gpui_kit::{
    assets::IconName,
    component::{input::{Input, InputState}, scroll::ScrollableElement as _},
    prelude::FluentBuilder,
    *,
};
use retrono_core::{
    CrossfeedPreset, DspConfig, DspPreset, DspStageKind, OpraProfile, PeQBand, PeQChannel,
    PeQFilterType, ProceduralNode, SignalPath, SrcMode, SrcPhase, SrcSteepness,
};
use std::sync::Arc;

#[allow(clippy::too_many_arguments)]
pub fn render_dsp(
    config: &DspConfig,
    presets: &[DspPreset],
    signal_path: &SignalPath,
    live_badge: Option<AnyElement>,
    selected_stage: DspStageKind,
    selected_band: usize,
    dragging_band: Option<usize>,
    opra_search_input: &Entity<InputState>,
    opra_results: &[OpraProfile],
    opra_scroll: &UniformListScrollHandle,
    opra_total: usize,
    opra_syncing: bool,
    layout: LayoutMetrics,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
    on_select_stage: impl Fn(DspStageKind, &mut Window, &mut App) + Clone + 'static,
    on_select_band: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_drag_band: impl Fn(Option<usize>, &mut Window, &mut App) + Clone + 'static,
    on_save_preset: impl Fn(&mut Window, &mut App) + 'static,
    on_apply_preset: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
    on_sync_opra: impl Fn(&mut Window, &mut App) + 'static,
    on_apply_opra: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_pick_ir: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut preset_row = div().flex().flex_wrap().items_center().gap_1p5();
    for (i, pr) in presets.iter().enumerate() {
        let cfg = pr.config.clone();
        let cb = on_apply_preset.clone();
        preset_row = preset_row.child(chip_btn(
            ("dsp-pr", i).into(),
            pr.name.clone(),
            false,
            palette,
            move |w, cx| cb(cfg.clone(), w, cx),
        ));
    }
    preset_row = preset_row.child(
        div()
            .id("dsp-save-preset")
            .flex()
            .items_center()
            .gap_1()
            .px_2p5()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .bg(palette.bg_surface)
            .border_1()
            .border_color(palette.border_subtle)
            .text_xs()
            .text_color(palette.accent_text)
            .hover(|s| s.bg(palette.bg_hover))
            .on_click(move |_, w, cx| on_save_preset(w, cx))
            .child(icon(IconName::Plus, 12.0, palette.accent_text))
            .child("Save Preset"),
    );

    let master_cfg = config.clone();
    let master_cb = on_update.clone();

    let stacked = layout.content_w < 840.0;
    let pad = layout.page_pad();
    let mut stage_list = if stacked {
        div().flex().flex_row().flex_wrap().w_full().gap_1p5()
    } else {
        div().flex().flex_col().w(px(236.0)).flex_shrink_0().gap_1p5()
    };
    let stage_count = config.stage_order.len();
    for (idx, &kind) in config.stage_order.iter().enumerate() {
        let is_sel = kind == selected_stage;
        let is_on = config.is_stage_active(kind);
        let sel_cb = on_select_stage.clone();

        let mut tog_cfg = config.clone();
        let tog_cb = on_update.clone();
        match kind {
            DspStageKind::Headroom => tog_cfg.headroom.enabled = !tog_cfg.headroom.enabled,
            DspStageKind::SampleRateConversion => tog_cfg.src.enabled = !tog_cfg.src.enabled,
            DspStageKind::ParametricEq => {
                tog_cfg.parametric_eq.enabled = !tog_cfg.parametric_eq.enabled
            }
            DspStageKind::OpraEq => tog_cfg.opra_eq.enabled = !tog_cfg.opra_eq.enabled,
            DspStageKind::Convolution => {
                tog_cfg.convolution.enabled = !tog_cfg.convolution.enabled
            }
            DspStageKind::SpeakerSetup => {
                tog_cfg.speaker_setup.enabled = !tog_cfg.speaker_setup.enabled
            }
            DspStageKind::Crossfeed => tog_cfg.crossfeed.enabled = !tog_cfg.crossfeed.enabled,
            DspStageKind::ProceduralEq => {
                tog_cfg.procedural_eq.enabled = !tog_cfg.procedural_eq.enabled
            }
        }

        let up_cb = on_update.clone();
        let down_cb = on_update.clone();
        let up_cfg = if idx > 0 {
            let mut c = config.clone();
            c.stage_order.swap(idx, idx - 1);
            Some(c)
        } else {
            None
        };
        let down_cfg = if idx + 1 < stage_count {
            let mut c = config.clone();
            c.stage_order.swap(idx, idx + 1);
            Some(c)
        } else {
            None
        };

        stage_list = stage_list.child(
            div()
                .id(("dsp-st", idx))
                .flex()
                .items_center()
                .justify_between()
                .px_2p5()
                .py_2()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .when(is_sel, |el| {
                    el.bg(palette.bg_hover)
                        .border_1()
                        .border_color(palette.accent_primary)
                })
                .when(!is_sel, |el| {
                    el.bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .hover(|s| s.bg(palette.bg_hover))
                })
                .on_click(move |_, w, cx| sel_cb(kind, w, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .id(("dsp-tog", idx))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(22.0))
                                .rounded_sm()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .hover(|s| s.bg(palette.bg_sidebar))
                                .on_click(move |_, w, cx| {
                                    cx.stop_propagation();
                                    tog_cb(tog_cfg.clone(), w, cx);
                                })
                                .child(
                                    div()
                                        .size(px(10.0))
                                        .rounded_full()
                                        .bg(if is_on {
                                            palette.signal_color(retrono_core::SignalQuality::Enhanced)
                                        } else {
                                            palette.border_subtle
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(if is_sel {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_on {
                                    palette.text_primary
                                } else {
                                    palette.text_secondary
                                })
                                .truncate()
                                .child(kind.label()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .flex_shrink_0()
                        .when_some(up_cfg, |el, cfg| {
                            el.child(
                                div()
                                    .id(("dsp-up", idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.bg_sidebar))
                                    .on_click(move |_, w, cx| {
                                        cx.stop_propagation();
                                        up_cb(cfg.clone(), w, cx);
                                    })
                                    .child(icon(IconName::ChevronUp, 12.0, palette.text_secondary)),
                            )
                        })
                        .when_some(down_cfg, |el, cfg| {
                            el.child(
                                div()
                                    .id(("dsp-dn", idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.bg_sidebar))
                                    .on_click(move |_, w, cx| {
                                        cx.stop_propagation();
                                        down_cb(cfg.clone(), w, cx);
                                    })
                                    .child(icon(IconName::ChevronDown, 12.0, palette.text_secondary)),
                            )
                        }),
                ),
        );
    }

    let detail = match selected_stage {
        DspStageKind::Headroom => render_headroom_panel(config, palette, on_update.clone()).into_any_element(),
        DspStageKind::SampleRateConversion => render_src_panel(config, palette, on_update.clone()).into_any_element(),
        DspStageKind::ParametricEq => render_peq_panel(
            config,
            selected_band,
            dragging_band,
            palette,
            on_update.clone(),
            on_select_band,
            on_drag_band,
        )
        .into_any_element(),
        DspStageKind::OpraEq => render_opra_panel(
            config,
            opra_search_input,
            opra_results,
            opra_scroll,
            opra_total,
            opra_syncing,
            palette,
            on_update.clone(),
            on_sync_opra,
            on_apply_opra,
        )
        .into_any_element(),
        DspStageKind::Convolution => {
            render_convolution_panel(config, palette, on_update.clone(), on_pick_ir)
                .into_any_element()
        }
        DspStageKind::SpeakerSetup => {
            render_speaker_panel(config, palette, on_update.clone()).into_any_element()
        }
        DspStageKind::Crossfeed => {
            render_crossfeed_panel(config, palette, on_update.clone()).into_any_element()
        }
        DspStageKind::ProceduralEq => {
            render_procedural_panel(config, palette, on_update).into_any_element()
        }
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .gap_5()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .text_2xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child("Retrono DSP"),
                        )
                        .child(chip_btn(
                            "dsp-master-toggle".into(),
                            if config.enabled { "Enabled" } else { "Bypassed" },
                            config.enabled,
                            palette,
                            move |w, cx| {
                                let mut next = master_cfg.clone();
                                next.enabled = !next.enabled;
                                master_cb(next, w, cx);
                            },
                        )),
                )
                .child(match live_badge {
                    Some(el) => el,
                    None => div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when_some(signal_path.processing_speed, |el, speed| {
                            el.child(
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .bg(palette.bg_surface)
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(format!("Speed: {speed:.1}x")),
                            )
                        })
                        .when(signal_path.clipping, |el| {
                            el.child(
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .bg(palette.error_bg)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xFFFFFF))
                                    .child("CLIPPING"),
                            )
                        })
                        .into_any_element(),
                }),
        )
        .child(preset_row)
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .when(stacked, |el| el.flex_col().items_stretch())
                .when(!stacked, |el| el.items_start())
                .gap_5()
                .w_full()
                .min_w_0()
                .child(stage_list)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .when(!stacked, |el| el.flex_1())
                        .when(stacked, |el| el.w_full())
                        .min_w_0()
                        .p_5()
                        .rounded_lg()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .child(detail),
                ),
        )
        .overflow_y_scrollbar()
        .id("view-dsp")
}

fn render_headroom_panel(
    config: &DspConfig,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let presets = [0.0, -1.0, -2.0, -3.0, -6.0, -12.0];
    let mut row = div().flex().flex_wrap().items_center().gap_1p5();
    for (i, db) in presets.into_iter().enumerate() {
        let mut next = config.clone();
        next.headroom.gain_db = db;
        next.headroom.enabled = true;
        let cb = on_update.clone();
        row = row.child(chip_btn(
            ("hr-db", i).into(),
            format!("{db:.0} dB"),
            (config.headroom.gain_db - db).abs() < 0.05,
            palette,
            move |w, cx| cb(next.clone(), w, cx),
        ));
    }
    let mut tog = config.clone();
    tog.headroom.enabled = !tog.headroom.enabled;
    let cb_tog = on_update.clone();
    let mut clip_cfg = config.clone();
    clip_cfg.headroom.clipping_indicator = !clip_cfg.headroom.clipping_indicator;
    let cb_clip = on_update.clone();
    let mut dn_cfg = config.clone();
    dn_cfg.headroom.gain_db = (dn_cfg.headroom.gain_db - 0.5).clamp(-30.0, 0.0);
    let mut up_cfg = config.clone();
    up_cfg.headroom.gain_db = (up_cfg.headroom.gain_db + 0.5).clamp(-30.0, 0.0);
    let cb_dn = on_update.clone();
    let cb_up = on_update;

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(panel_header("Headroom Management", config.headroom.enabled, palette, move |w, cx| {
            cb_tog(tog.clone(), w, cx);
        }))
        .child(row)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().text_xs().text_color(palette.text_secondary).child("Attenuation"))
                .child(chip_btn("hr-dn".into(), "-0.5 dB", false, palette, move |w, cx| {
                    cb_dn(dn_cfg.clone(), w, cx);
                }))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(format!("{:+.1} dB", config.headroom.gain_db)),
                )
                .child(chip_btn("hr-up".into(), "+0.5 dB", false, palette, move |w, cx| {
                    cb_up(up_cfg.clone(), w, cx);
                })),
        )
        .child(
            div().flex().child(chip_btn(
                "hr-clip".into(),
                if config.headroom.clipping_indicator {
                    "Clipping Indicator: On"
                } else {
                    "Clipping Indicator: Off"
                },
                config.headroom.clipping_indicator,
                palette,
                move |w, cx| cb_clip(clip_cfg.clone(), w, cx),
            )),
        )
}

fn render_src_panel(
    config: &DspConfig,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let modes: &[(&str, SrcMode)] = &[
        ("Disabled", SrcMode::Disabled),
        ("Max PCM", SrcMode::MaxPcmRate),
        ("Power of 2", SrcMode::MaxPcmRatePowerOf2),
        ("48 kHz", SrcMode::Custom(48_000)),
        ("96 kHz", SrcMode::Custom(96_000)),
        ("176.4 kHz", SrcMode::Custom(176_400)),
        ("192 kHz", SrcMode::Custom(192_000)),
        ("384 kHz", SrcMode::Custom(384_000)),
    ];
    let mut mode_row = div().flex().flex_wrap().gap_1p5();
    for (i, &(label, mode)) in modes.iter().enumerate() {
        let mut next = config.clone();
        next.src.mode = mode;
        next.src.enabled = mode != SrcMode::Disabled;
        let cb = on_update.clone();
        mode_row = mode_row.child(chip_btn(
            ("src-m", i).into(),
            label,
            config.src.mode == mode,
            palette,
            move |w, cx| cb(next.clone(), w, cx),
        ));
    }

    let mut phase_row = div().flex().flex_wrap().gap_1p5();
    for (i, ph) in [SrcPhase::Linear, SrcPhase::Minimum].into_iter().enumerate() {
        let mut next = config.clone();
        next.src.filter_phase = ph;
        let cb = on_update.clone();
        phase_row = phase_row.child(chip_btn(
            ("src-ph", i).into(),
            ph.label(),
            config.src.filter_phase == ph,
            palette,
            move |w, cx| cb(next.clone(), w, cx),
        ));
    }

    let mut steep_row = div().flex().flex_wrap().gap_1p5();
    for (i, st) in [SrcSteepness::Smooth, SrcSteepness::Precise, SrcSteepness::Steep]
        .into_iter()
        .enumerate()
    {
        let mut next = config.clone();
        next.src.filter_steepness = st;
        let cb = on_update.clone();
        steep_row = steep_row.child(chip_btn(
            ("src-st", i).into(),
            st.label(),
            config.src.filter_steepness == st,
            palette,
            move |w, cx| cb(next.clone(), w, cx),
        ));
    }

    let mut tog = config.clone();
    tog.src.enabled = !tog.src.enabled;
    let cb_tog = on_update;

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(panel_header(
            "Sample Rate Conversion (rubato)",
            config.src.enabled,
            palette,
            move |w, cx| cb_tog(tog.clone(), w, cx),
        ))
        .child(labeled_row("Target Rate", mode_row, palette))
        .child(labeled_row("Filter Phase", phase_row, palette))
        .child(labeled_row("Filter Steepness", steep_row, palette))
}

fn render_peq_panel(
    config: &DspConfig,
    selected_band: usize,
    dragging_band: Option<usize>,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
    on_select_band: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_drag_band: impl Fn(Option<usize>, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let bands = config.parametric_eq.active_bands();
    let sel_idx = selected_band.min(bands.len().saturating_sub(1));

    let cfg_move = config.clone();
    let cb_move = on_update.clone();
    let cfg_q = config.clone();
    let cb_q = on_update.clone();
    let eq_canvas = render_eq_canvas(
        bands,
        0.0,
        sel_idx,
        dragging_band,
        palette,
        on_select_band.clone(),
        on_drag_band,
        move |idx, freq, gain, w, cx| {
            let mut next = cfg_move.clone();
            next.enabled = true;
            next.parametric_eq.enabled = true;
            if let Some(b) = next.parametric_eq.active_bands_mut().get_mut(idx) {
                b.freq_hz = freq.round();
                b.gain_db = (gain * 10.0).round() / 10.0;
            }
            cb_move(next, w, cx);
        },
        move |idx, q, w, cx| {
            let mut next = cfg_q.clone();
            if let Some(b) = next.parametric_eq.active_bands_mut().get_mut(idx) {
                b.q = (q * 100.0).round() / 100.0;
            }
            cb_q(next, w, cx);
        },
    );

    let mut tog = config.clone();
    tog.parametric_eq.enabled = !tog.parametric_eq.enabled;
    let cb_tog = on_update.clone();

    let mut slot_a = config.clone();
    slot_a.parametric_eq.ab_slot_b = false;
    let mut slot_b = config.clone();
    slot_b.parametric_eq.ab_slot_b = true;
    let cb_a = on_update.clone();
    let cb_b = on_update.clone();

    let mut add_cfg = config.clone();
    add_cfg.parametric_eq.active_bands_mut().push(PeQBand::default());
    let cb_add = on_update.clone();

    let mut band_chips = div().flex().flex_wrap().gap_1p5();
    for (i, b) in bands.iter().enumerate() {
        let cb_sel = on_select_band.clone();
        band_chips = band_chips.child(chip_btn(
            ("peq-b", i).into(),
            format!("B{} · {:.0} Hz {:+.1} dB", i + 1, b.freq_hz, b.gain_db),
            i == sel_idx,
            palette,
            move |w, cx| cb_sel(i, w, cx),
        ));
    }

    let editor = bands.get(sel_idx).map(|band| {
        let mut type_row = div().flex().flex_wrap().gap_1();
        for (ti, &ft) in PeQFilterType::ALL.iter().enumerate() {
            let mut next = config.clone();
            if let Some(b) = next.parametric_eq.active_bands_mut().get_mut(sel_idx) {
                b.filter_type = ft;
            }
            let cb = on_update.clone();
            type_row = type_row.child(chip_btn(
                ("peq-ft", ti).into(),
                ft.label(),
                band.filter_type == ft,
                palette,
                move |w, cx| cb(next.clone(), w, cx),
            ));
        }

        let mut ch_row = div().flex().gap_1();
        for (ci, ch) in [PeQChannel::Both, PeQChannel::Left, PeQChannel::Right]
            .into_iter()
            .enumerate()
        {
            let mut next = config.clone();
            if let Some(b) = next.parametric_eq.active_bands_mut().get_mut(sel_idx) {
                b.channel = ch;
            }
            let cb = on_update.clone();
            ch_row = ch_row.child(chip_btn(
                ("peq-ch", ci).into(),
                ch.label(),
                band.channel == ch,
                palette,
                move |w, cx| cb(next.clone(), w, cx),
            ));
        }

        let can_remove = config.parametric_eq.active_bands().len() > 1;
        let mut del_cfg = config.clone();
        if can_remove {
            del_cfg.parametric_eq.active_bands_mut().remove(sel_idx);
        }
        let cb_del = on_update.clone();

        let mut q_dn = config.clone();
        if let Some(b) = q_dn.parametric_eq.active_bands_mut().get_mut(sel_idx) {
            b.q = (b.q - 0.25).clamp(0.2, 12.0);
        }
        let mut q_up = config.clone();
        if let Some(b) = q_up.parametric_eq.active_bands_mut().get_mut(sel_idx) {
            b.q = (b.q + 0.25).clamp(0.2, 12.0);
        }
        let cb_qdn = on_update.clone();
        let cb_qup = on_update;

        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_md()
            .bg(palette.bg_sidebar)
            .border_1()
            .border_color(palette.border_subtle)
            .child(labeled_row("Filter Type", type_row, palette))
            .child(labeled_row("Channel", ch_row, palette))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(format!(
                                "Freq: {:.0} Hz  ·  Gain: {:+.1} dB  ·  Q: {:.2}",
                                band.freq_hz, band.gain_db, band.q
                            ))
                            .child(chip_btn("peq-qdn".into(), "Q-", false, palette, move |w, cx| {
                                cb_qdn(q_dn.clone(), w, cx);
                            }))
                            .child(chip_btn("peq-qup".into(), "Q+", false, palette, move |w, cx| {
                                cb_qup(q_up.clone(), w, cx);
                            })),
                    )
                    .child(if can_remove {
                        chip_btn("peq-del".into(), "Remove Band", false, palette, move |w, cx| {
                            cb_del(del_cfg.clone(), w, cx);
                        })
                        .into_any_element()
                    } else {
                        div()
                            .id("peq-del")
                            .flex_shrink_0()
                            .px_2p5()
                            .py_1()
                            .rounded_md()
                            .opacity(0.4)
                            .text_xs()
                            .bg(palette.bg_sidebar)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .text_color(palette.text_secondary)
                            .child("Remove Band")
                            .into_any_element()
                    }),
            )
    });

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(panel_header(
                    "Parametric EQ (drag nodes, scroll for Q)",
                    config.parametric_eq.enabled,
                    palette,
                    move |w, cx| cb_tog(tog.clone(), w, cx),
                ))
                .child(
                    div()
                        .flex()
                        .gap_1p5()
                        .child(chip_btn("peq-a".into(), "A", !config.parametric_eq.ab_slot_b, palette, move |w, cx| {
                            cb_a(slot_a.clone(), w, cx);
                        }))
                        .child(chip_btn("peq-b".into(), "B", config.parametric_eq.ab_slot_b, palette, move |w, cx| {
                            cb_b(slot_b.clone(), w, cx);
                        }))
                        .child(chip_btn("peq-add".into(), "+ Band", false, palette, move |w, cx| {
                            cb_add(add_cfg.clone(), w, cx);
                        })),
                ),
        )
        .child(eq_canvas)
        .child(band_chips)
        .children(editor)
}

#[allow(clippy::too_many_arguments)]
fn render_opra_panel(
    config: &DspConfig,
    search_input: &Entity<InputState>,
    results: &[OpraProfile],
    opra_scroll: &UniformListScrollHandle,
    total: usize,
    syncing: bool,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
    on_sync: impl Fn(&mut Window, &mut App) + 'static,
    on_apply: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let mut tog = config.clone();
    tog.opra_eq.enabled = !tog.opra_eq.enabled;

    let list_el = if results.is_empty() {
        div()
            .flex_shrink_0()
            .p_3()
            .text_xs()
            .text_color(palette.text_secondary)
            .child("No matching headphone profiles found. Try another search or click Sync Catalog.")
            .into_any_element()
    } else {
        let profiles_arc: Arc<[OpraProfile]> = Arc::from(results);
        let selected_id = config.opra_eq.selected_profile_id.clone();
        let count = profiles_arc.len();
        let list_h = ((count as f32) * 60.0).clamp(60.0, 320.0);
        let ul = uniform_list("opra-list", count, move |range, _, _| {
            range
                .map(|i| {
                    let prof = &profiles_arc[i];
                    let active = selected_id.as_deref() == Some(prof.id.as_str());
                    let id = prof.id.clone();
                    let cb = on_apply.clone();
                    div()
                        .id(("opra-item", i))
                        .flex()
                        .flex_shrink_0()
                        .w_full()
                        .h(px(60.0))
                        .pb_1p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .w_full()
                                .h_full()
                                .gap_3()
                                .px_3()
                                .rounded_md()
                                .bg(palette.bg_sidebar)
                                .border_1()
                                .border_color(if active {
                                    palette.accent_primary
                                } else {
                                    palette.border_subtle
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(palette.text_primary)
                                                .truncate()
                                                .child(prof.display_name()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(palette.text_secondary)
                                                .truncate()
                                                .child(format!(
                                                    "By {} · {} bands · {:+.1} dB",
                                                    prof.author,
                                                    prof.bands.len(),
                                                    prof.gain_db
                                                )),
                                        ),
                                )
                                .child(chip_btn(
                                    ("opra-apply", i).into(),
                                    if active { "Applied" } else { "Apply" },
                                    active,
                                    palette,
                                    move |w, cx| cb(id.clone(), w, cx),
                                )),
                        )
                })
                .collect()
        })
        .size_full()
        .track_scroll(opra_scroll);
        div()
            .relative()
            .w_full()
            .h(px(list_h))
            .child(ul)
            .vertical_scrollbar(opra_scroll)
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(panel_header(
            "OPRA Headphone EQ",
            config.opra_eq.enabled,
            palette,
            move |w, cx| on_update(tog.clone(), w, cx),
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.0))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(palette.bg_sidebar)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .child(
                            Input::new(search_input)
                                .appearance(false)
                                .cleanable(true)
                                .prefix(icon(IconName::Search, 13.0, palette.text_secondary)),
                        ),
                )
                .child(chip_btn(
                    "opra-sync".into(),
                    if syncing {
                        "Syncing...".into()
                    } else {
                        format!("Sync Catalog ({total})")
                    },
                    false,
                    palette,
                    move |w, cx| on_sync(w, cx),
                )),
        )
        .when_some(config.opra_eq.profile_name.clone(), |el, name| {
            el.child(
                div()
                    .text_xs()
                    .text_color(palette.accent_text)
                    .child(format!(
                        "Active profile: {name} ({} bands, preamp {:+.1} dB) — via OPRA (CC BY-SA 4.0)",
                        config.opra_eq.bands.len(),
                        config.opra_eq.gain_db
                    )),
            )
        })
        .child(list_el)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(palette.bg_sidebar)
                .border_1()
                .border_color(palette.border_subtle)
                .text_xs()
                .text_color(palette.text_secondary)
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(palette.accent_primary)
                        .text_color(rgb(0xFFFFFF))
                        .font_weight(FontWeight::BOLD)
                        .child("OPRA"),
                )
                .child("Open Profiles for Revealing Audio — community headphone EQ catalog licensed under")
                .child(
                    div()
                        .id("opra-license-link")
                        .text_color(palette.accent_text)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .on_click(|_, _, cx| cx.open_url(super::CC_BY_SA_4_URL))
                        .child("CC BY-SA 4.0"),
                )
                .child("·")
                .child(
                    div()
                        .id("opra-repo-link")
                        .text_color(palette.accent_text)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .on_click(|_, _, cx| cx.open_url(super::OPRA_REPO_URL))
                        .child("github.com/opra-project/OPRA"),
                ),
        )
}

fn render_convolution_panel(
    config: &DspConfig,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
    on_pick_ir: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut tog = config.clone();
    tog.convolution.enabled = !tog.convolution.enabled;
    let cb_tog = on_update.clone();

    let mut ts = config.clone();
    ts.convolution.true_stereo = !ts.convolution.true_stereo;
    let cb_ts = on_update.clone();

    let mut clr = config.clone();
    clr.convolution.ir_path = None;
    clr.convolution.enabled = false;
    let cb_clr = on_update;

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(panel_header(
            "Convolution (Partitioned FFT)",
            config.convolution.enabled,
            palette,
            move |w, cx| cb_tog(tog.clone(), w, cx),
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(chip_btn("conv-pick".into(), "Load IR (.wav / .cfg / .zip)", true, palette, move |w, cx| {
                    on_pick_ir(w, cx);
                }))
                .child(chip_btn("conv-clr".into(), "Clear", false, palette, move |w, cx| {
                    cb_clr(clr.clone(), w, cx);
                })),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(
                    config
                        .convolution
                        .ir_path
                        .as_ref()
                        .map(|p| format!("IR: {}", p.display()))
                        .unwrap_or_else(|| "No impulse response file loaded.".into()),
                ),
        )
        .child(
            div().flex().child(chip_btn(
                "conv-ts".into(),
                if config.convolution.true_stereo {
                    "True Stereo (4-ch Matrix): On"
                } else {
                    "True Stereo (4-ch Matrix): Off"
                },
                config.convolution.true_stereo,
                palette,
                move |w, cx| cb_ts(ts.clone(), w, cx),
            )),
        )
}

fn render_speaker_panel(
    config: &DspConfig,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let mut tog = config.clone();
    tog.speaker_setup.enabled = !tog.speaker_setup.enabled;
    let cb_tog = on_update.clone();

    let mut inv_l = config.clone();
    inv_l.speaker_setup.invert_left = !inv_l.speaker_setup.invert_left;
    let mut inv_r = config.clone();
    inv_r.speaker_setup.invert_right = !inv_r.speaker_setup.invert_right;
    let mut swap = config.clone();
    swap.speaker_setup.swap_lr = !swap.speaker_setup.swap_lr;
    let cb_il = on_update.clone();
    let cb_ir = on_update.clone();
    let cb_sw = on_update.clone();
    let cb_dl = on_update.clone();
    let cb_du = on_update.clone();
    let cb_dr = on_update.clone();
    let cb_dru = on_update.clone();
    let cb_gl = on_update.clone();
    let cb_glu = on_update.clone();
    let cb_gr = on_update.clone();
    let cb_gru = on_update;

    let mut l_del_dn = config.clone();
    l_del_dn.speaker_setup.enabled = true;
    l_del_dn.speaker_setup.left_delay_ms = (l_del_dn.speaker_setup.left_delay_ms - 0.1).clamp(0.0, 20.0);
    let mut l_del_up = config.clone();
    l_del_up.speaker_setup.enabled = true;
    l_del_up.speaker_setup.left_delay_ms = (l_del_up.speaker_setup.left_delay_ms + 0.1).clamp(0.0, 20.0);
    let mut r_del_dn = config.clone();
    r_del_dn.speaker_setup.enabled = true;
    r_del_dn.speaker_setup.right_delay_ms = (r_del_dn.speaker_setup.right_delay_ms - 0.1).clamp(0.0, 20.0);
    let mut r_del_up = config.clone();
    r_del_up.speaker_setup.enabled = true;
    r_del_up.speaker_setup.right_delay_ms = (r_del_up.speaker_setup.right_delay_ms + 0.1).clamp(0.0, 20.0);

    let mut l_g_dn = config.clone();
    l_g_dn.speaker_setup.enabled = true;
    l_g_dn.speaker_setup.left_gain_db = (l_g_dn.speaker_setup.left_gain_db - 0.5).clamp(-24.0, 12.0);
    let mut l_g_up = config.clone();
    l_g_up.speaker_setup.enabled = true;
    l_g_up.speaker_setup.left_gain_db = (l_g_up.speaker_setup.left_gain_db + 0.5).clamp(-24.0, 12.0);
    let mut r_g_dn = config.clone();
    r_g_dn.speaker_setup.enabled = true;
    r_g_dn.speaker_setup.right_gain_db = (r_g_dn.speaker_setup.right_gain_db - 0.5).clamp(-24.0, 12.0);
    let mut r_g_up = config.clone();
    r_g_up.speaker_setup.enabled = true;
    r_g_up.speaker_setup.right_gain_db = (r_g_up.speaker_setup.right_gain_db + 0.5).clamp(-24.0, 12.0);

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(panel_header(
            "Speaker Setup",
            config.speaker_setup.enabled,
            palette,
            move |w, cx| cb_tog(tog.clone(), w, cx),
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(chip_btn(
                    "sp-inv-l".into(),
                    "Invert Left 180°",
                    config.speaker_setup.invert_left,
                    palette,
                    move |w, cx| cb_il(inv_l.clone(), w, cx),
                ))
                .child(chip_btn(
                    "sp-inv-r".into(),
                    "Invert Right 180°",
                    config.speaker_setup.invert_right,
                    palette,
                    move |w, cx| cb_ir(inv_r.clone(), w, cx),
                ))
                .child(chip_btn(
                    "sp-swap".into(),
                    "Swap L / R",
                    config.speaker_setup.swap_lr,
                    palette,
                    move |w, cx| cb_sw(swap.clone(), w, cx),
                )),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("Delay L")
                .child(chip_btn("sp-ld-dn".into(), "-0.1", false, palette, move |w, cx| {
                    cb_dl(l_del_dn.clone(), w, cx);
                }))
                .child(
                    div()
                        .text_color(palette.text_primary)
                        .child(format!("{:.1} ms", config.speaker_setup.left_delay_ms)),
                )
                .child(chip_btn("sp-ld-up".into(), "+0.1", false, palette, move |w, cx| {
                    cb_du(l_del_up.clone(), w, cx);
                }))
                .child("Delay R")
                .child(chip_btn("sp-rd-dn".into(), "-0.1", false, palette, move |w, cx| {
                    cb_dr(r_del_dn.clone(), w, cx);
                }))
                .child(
                    div()
                        .text_color(palette.text_primary)
                        .child(format!("{:.1} ms", config.speaker_setup.right_delay_ms)),
                )
                .child(chip_btn("sp-rd-up".into(), "+0.1", false, palette, move |w, cx| {
                    cb_dru(r_del_up.clone(), w, cx);
                })),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("Gain L")
                .child(chip_btn("sp-lg-dn".into(), "-0.5", false, palette, move |w, cx| {
                    cb_gl(l_g_dn.clone(), w, cx);
                }))
                .child(
                    div()
                        .text_color(palette.text_primary)
                        .child(format!("{:+.1} dB", config.speaker_setup.left_gain_db)),
                )
                .child(chip_btn("sp-lg-up".into(), "+0.5", false, palette, move |w, cx| {
                    cb_glu(l_g_up.clone(), w, cx);
                }))
                .child("Gain R")
                .child(chip_btn("sp-rg-dn".into(), "-0.5", false, palette, move |w, cx| {
                    cb_gr(r_g_dn.clone(), w, cx);
                }))
                .child(
                    div()
                        .text_color(palette.text_primary)
                        .child(format!("{:+.1} dB", config.speaker_setup.right_gain_db)),
                )
                .child(chip_btn("sp-rg-up".into(), "+0.5", false, palette, move |w, cx| {
                    cb_gru(r_g_up.clone(), w, cx);
                })),
        )
}

fn render_crossfeed_panel(
    config: &DspConfig,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let mut tog = config.clone();
    tog.crossfeed.enabled = !tog.crossfeed.enabled;
    let cb_tog = on_update.clone();

    let mut row = div().flex().flex_wrap().gap_1p5();
    for (i, preset) in [
        CrossfeedPreset::Bs2b,
        CrossfeedPreset::ChuMoy,
        CrossfeedPreset::JanMeier,
        CrossfeedPreset::Custom,
    ]
    .into_iter()
    .enumerate()
    {
        let mut next = config.clone();
        next.crossfeed.preset = preset;
        let (fc, feed) = preset.params();
        next.crossfeed.cutoff_hz = fc;
        next.crossfeed.feed_db = feed;
        let cb = on_update.clone();
        row = row.child(chip_btn(
            ("cf-p", i).into(),
            preset.label(),
            config.crossfeed.preset == preset,
            palette,
            move |w, cx| cb(next.clone(), w, cx),
        ));
    }

    let is_custom = config.crossfeed.preset == CrossfeedPreset::Custom;
    let mut fc_dn = config.clone();
    fc_dn.crossfeed.enabled = true;
    fc_dn.crossfeed.cutoff_hz = (fc_dn.crossfeed.cutoff_hz - 50.0).clamp(200.0, 2000.0);
    let mut fc_up = config.clone();
    fc_up.crossfeed.enabled = true;
    fc_up.crossfeed.cutoff_hz = (fc_up.crossfeed.cutoff_hz + 50.0).clamp(200.0, 2000.0);
    let mut fd_dn = config.clone();
    fd_dn.crossfeed.enabled = true;
    fd_dn.crossfeed.feed_db = (fd_dn.crossfeed.feed_db - 0.5).clamp(1.0, 15.0);
    let mut fd_up = config.clone();
    fd_up.crossfeed.enabled = true;
    fd_up.crossfeed.feed_db = (fd_up.crossfeed.feed_db + 0.5).clamp(1.0, 15.0);
    let cb_fcdn = on_update.clone();
    let cb_fcup = on_update.clone();
    let cb_fddn = on_update.clone();
    let cb_fdup = on_update;

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(panel_header(
            "Crossfeed (Headphone Spatial Simulation)",
            config.crossfeed.enabled,
            palette,
            move |w, cx| cb_tog(tog.clone(), w, cx),
        ))
        .child(row)
        .child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(format!(
                    "Cutoff: {:.0} Hz · Feed Level: {:.1} dB",
                    config.crossfeed.cutoff_hz, config.crossfeed.feed_db
                )),
        )
        .when(is_custom, |el| {
            el.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child("Cutoff")
                    .child(chip_btn("cf-fc-dn".into(), "-50 Hz", false, palette, move |w, cx| {
                        cb_fcdn(fc_dn.clone(), w, cx);
                    }))
                    .child(chip_btn("cf-fc-up".into(), "+50 Hz", false, palette, move |w, cx| {
                        cb_fcup(fc_up.clone(), w, cx);
                    }))
                    .child("Feed")
                    .child(chip_btn("cf-fd-dn".into(), "-0.5 dB", false, palette, move |w, cx| {
                        cb_fddn(fd_dn.clone(), w, cx);
                    }))
                    .child(chip_btn("cf-fd-up".into(), "+0.5 dB", false, palette, move |w, cx| {
                        cb_fdup(fd_up.clone(), w, cx);
                    })),
            )
        })
}

fn render_procedural_panel(
    config: &DspConfig,
    palette: Palette,
    on_update: impl Fn(DspConfig, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let mut tog = config.clone();
    tog.procedural_eq.enabled = !tog.procedural_eq.enabled;
    let cb_tog = on_update.clone();

    let mut add_gain = config.clone();
    add_gain.procedural_eq.nodes.push(ProceduralNode::Gain {
        db: -3.0,
        channel: PeQChannel::Both,
    });
    let mut add_inv = config.clone();
    add_inv.procedural_eq.nodes.push(ProceduralNode::InvertPhase {
        channel: PeQChannel::Left,
    });
    let mut add_xover = config.clone();
    add_xover.procedural_eq.nodes.push(ProceduralNode::Crossover {
        freq_hz: 120.0,
        is_highpass: true,
        order: 4,
        channel: PeQChannel::Both,
    });
    let cb_g = on_update.clone();
    let cb_i = on_update.clone();
    let cb_x = on_update.clone();

    let mut node_list = div().flex().flex_col().gap_1p5();
    for (idx, node) in config.procedural_eq.nodes.iter().enumerate() {
        let mut rm = config.clone();
        rm.procedural_eq.nodes.remove(idx);
        let cb_rm = on_update.clone();
        node_list = node_list.child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .w_full()
                .min_w_0()
                .gap_3()
                .px_3()
                .py_1p5()
                .rounded_md()
                .bg(palette.bg_sidebar)
                .border_1()
                .border_color(palette.border_subtle)
                .text_xs()
                .text_color(palette.text_primary)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{}. {}", idx + 1, format_procedural_node(node))),
                )
                .child(chip_btn(
                    ("proc-rm", idx).into(),
                    "Remove",
                    false,
                    palette,
                    move |w, cx| cb_rm(rm.clone(), w, cx),
                )),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(panel_header(
            "Procedural EQ",
            config.procedural_eq.enabled,
            palette,
            move |w, cx| cb_tog(tog.clone(), w, cx),
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .child(chip_btn("proc-add-g".into(), "+ Gain (-3 dB)", false, palette, move |w, cx| {
                    cb_g(add_gain.clone(), w, cx);
                }))
                .child(chip_btn("proc-add-i".into(), "+ Invert L", false, palette, move |w, cx| {
                    cb_i(add_inv.clone(), w, cx);
                }))
                .child(chip_btn("proc-add-x".into(), "+ Crossover 120Hz", false, palette, move |w, cx| {
                    cb_x(add_xover.clone(), w, cx);
                })),
        )
        .child(node_list)
}

fn panel_header(
    title: &'static str,
    enabled: bool,
    palette: Palette,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .w_full()
        .min_w_0()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(chip_btn(
            ElementId::Name(format!("ph-tog-{title}").into()),
            if enabled { "On" } else { "Off" },
            enabled,
            palette,
            on_toggle,
        ))
}

fn labeled_row(label: &'static str, content: impl IntoElement, palette: Palette) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().text_color(palette.text_secondary).child(label))
        .child(content)
}

fn chip_btn(
    id: ElementId,
    label: impl Into<SharedString>,
    active: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_shrink_0()
        .px_2p5()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .text_xs()
        .when(active, |el| {
            el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
        })
        .when(!active, |el| {
            el.bg(palette.bg_sidebar)
                .border_1()
                .border_color(palette.border_subtle)
                .text_color(palette.text_secondary)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, w, cx| on_click(w, cx))
        .child(label.into())
}

fn format_procedural_node(node: &ProceduralNode) -> String {
    match node {
        ProceduralNode::Gain { db, channel } => format!("Gain {db:+.1} dB ({})", channel.label()),
        ProceduralNode::Mute { channel } => format!("Mute ({})", channel.label()),
        ProceduralNode::Delay { ms, channel } => format!("Delay {ms:.2} ms ({})", channel.label()),
        ProceduralNode::InvertPhase { channel } => format!("Invert Phase ({})", channel.label()),
        ProceduralNode::ParametricEq(band) => format!(
            "PEQ {} {:.0} Hz {:+.1} dB Q={:.2} ({})",
            band.filter_type.label(),
            band.freq_hz,
            band.gain_db,
            band.q,
            band.channel.label()
        ),
        ProceduralNode::Crossover {
            freq_hz,
            is_highpass,
            order,
            channel,
        } => format!(
            "{} {:.0} Hz {}th-order ({})",
            if *is_highpass { "High-Pass" } else { "Low-Pass" },
            freq_hz,
            order,
            channel.label()
        ),
        ProceduralNode::Mix {
            left_to_left,
            right_to_left,
            left_to_right,
            right_to_right,
        } => format!(
            "Mix L←({left_to_left:.2},{right_to_left:.2}) R←({left_to_right:.2},{right_to_right:.2})"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::format_procedural_node;
    use retrono_core::{PeQBand, PeQChannel, ProceduralNode};

    #[test]
    fn procedural_node_formatting_is_human_readable() {
        let g = format_procedural_node(&ProceduralNode::Gain {
            db: -3.0,
            channel: PeQChannel::Both,
        });
        assert_eq!(g, "Gain -3.0 dB (Both)");
        assert!(!g.contains('{'));

        let x = format_procedural_node(&ProceduralNode::Crossover {
            freq_hz: 120.0,
            is_highpass: true,
            order: 4,
            channel: PeQChannel::Both,
        });
        assert_eq!(x, "High-Pass 120 Hz 4th-order (Both)");

        let p = format_procedural_node(&ProceduralNode::ParametricEq(PeQBand::default()));
        assert!(p.starts_with("PEQ "));
        assert!(!p.contains("PeQBand"));
    }
}
