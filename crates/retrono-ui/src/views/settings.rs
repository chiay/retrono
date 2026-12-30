use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName,
    component::{
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use retrono_core::{
    BackupInfo, LibraryCleanupReport, MetadataSettings, NetworkSettings, PlayAction, Profile,
    RepeatMode, ServerStatus, ShortcutAction, ShortcutBinding, StorageRoot, UserStateSnapshot,
    VolumeLevelingConfig, VolumeLevelingMode,
};
use std::path::Path;

const CROSSFADE_PRESETS: &[f32] = &[0.0, 2.0, 5.0, 8.0];
const LEVELING_MODES: &[VolumeLevelingMode] = &[
    VolumeLevelingMode::Off,
    VolumeLevelingMode::Track,
    VolumeLevelingMode::Album,
    VolumeLevelingMode::Auto,
];
const PLAY_ACTIONS: &[PlayAction] = &[
    PlayAction::PlayNow,
    PlayAction::PlayNext,
    PlayAction::AddToQueue,
    PlayAction::Shuffle,
];

pub fn next_default_profile_name(profiles: &[Profile]) -> String {
    let mut n = profiles.len().max(1) + 1;
    loop {
        let candidate = format!("Profile {n}");
        if !profiles
            .iter()
            .any(|p| p.name.trim().eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
        n += 1;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_settings(
    roots: &[StorageRoot],
    scanning: bool,
    scanned_files: u64,
    scan_total: u64,
    analyzing: bool,
    analyzed_files: u64,
    analysis_total: u64,
    volume_leveling: &VolumeLevelingConfig,
    crossfade_secs: f32,
    shuffle: bool,
    play_across_albums: bool,
    local_radio_enabled: bool,
    repeat: RepeatMode,
    metadata_settings: &MetadataSettings,
    network_settings: &NetworkSettings,
    server_status: &ServerStatus,
    discovered_endpoints: usize,
    last_backup: Option<&BackupInfo>,
    last_restore: Option<&Path>,
    restore_confirm_path: Option<&Path>,
    cleanup_report: Option<&LibraryCleanupReport>,
    cleanup_confirm_pending: bool,
    shortcuts: &[ShortcutBinding],
    rebinding_action: Option<ShortcutAction>,
    user_state: &UserStateSnapshot,
    profile_new_input: &Entity<InputState>,
    profile_rename_input: &Entity<InputState>,
    profile_rename_id: Option<i64>,
    profile_delete_confirm_id: Option<i64>,
    layout: LayoutMetrics,
    palette: Palette,
    on_add_folder: impl Fn(&mut Window, &mut App) + 'static,
    on_remove_folder: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_rescan: impl Fn(&mut Window, &mut App) + 'static,
    on_analyze: impl Fn(&mut Window, &mut App) + 'static,
    on_set_leveling: impl Fn(VolumeLevelingMode, &mut Window, &mut App) + Clone + 'static,
    on_set_crossfade: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
    on_set_play_action: impl Fn(PlayAction, &mut Window, &mut App) + Clone + 'static,
    on_toggle_play_across_albums: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_local_radio: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_shuffle: impl Fn(&mut Window, &mut App) + 'static,
    on_cycle_repeat: impl Fn(&mut Window, &mut App) + 'static,
    on_set_metadata: impl Fn(MetadataSettings, &mut Window, &mut App) + Clone + 'static,
    on_set_network: impl Fn(NetworkSettings, &mut Window, &mut App) + Clone + 'static,
    on_refresh_network: impl Fn(&mut Window, &mut App) + 'static,
    on_backup: impl Fn(&mut Window, &mut App) + 'static,
    on_backup_to: impl Fn(&mut Window, &mut App) + 'static,
    on_pick_restore: impl Fn(&mut Window, &mut App) + 'static,
    on_request_restore_latest: impl Fn(&mut Window, &mut App) + 'static,
    on_confirm_restore: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel_restore: impl Fn(&mut Window, &mut App) + 'static,
    on_preview_cleanup: impl Fn(&mut Window, &mut App) + 'static,
    on_request_cleanup: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel_cleanup: impl Fn(&mut Window, &mut App) + 'static,
    on_execute_cleanup: impl Fn(&mut Window, &mut App) + 'static,
    on_start_rebind: impl Fn(ShortcutAction, &mut Window, &mut App) + Clone + 'static,
    on_reset_shortcuts: impl Fn(&mut Window, &mut App) + 'static,
    on_switch_profile: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_create_profile: impl Fn(&mut Window, &mut App) + 'static,
    on_start_rename_profile: impl Fn(i64, String, &mut Window, &mut App) + Clone + 'static,
    on_confirm_rename_profile: impl Fn(&mut Window, &mut App) + Clone + 'static,
    on_cancel_rename_profile: impl Fn(&mut Window, &mut App) + Clone + 'static,
    on_request_delete_profile: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_confirm_delete_profile: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_cancel_delete_profile: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let mut root_list = div().flex().flex_col().gap_2();
    if roots.is_empty() {
        root_list = root_list.child(
            div()
                .p_4()
                .rounded_md()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .text_sm()
                .text_color(palette.text_secondary)
                .child("No watched music folders configured."),
        );
    } else {
        for (idx, r) in roots.iter().enumerate() {
            let id = r.id;
            let cb = on_remove_folder.clone();
            root_list = root_list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .gap_3()
                    .rounded_md()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .flex_1()
                            .min_w_0()
                            .child(icon(IconName::Folder, 16.0, palette.accent_text))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(palette.text_primary)
                                    .child(r.path.to_string_lossy().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id(("rm-root", idx))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(px(24.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| cb(id, w, cx))
                            .child(icon(IconName::X, 14.0, palette.text_secondary)),
                    ),
            );
        }
    }

    let mut leveling_row = div().flex().flex_wrap().items_center().gap_1p5();
    for (i, &mode) in LEVELING_MODES.iter().enumerate() {
        let active = volume_leveling.mode == mode;
        let cb = on_set_leveling.clone();
        leveling_row = leveling_row.child(chip_btn(
            ("lvl-mode", i).into(),
            mode.label(),
            active,
            palette,
            move |w, cx| cb(mode, w, cx),
        ));
    }

    let mut crossfade_row = div().flex().flex_wrap().items_center().gap_1p5();
    for (i, &secs) in CROSSFADE_PRESETS.iter().enumerate() {
        let active = (crossfade_secs - secs).abs() < 0.1;
        let cb = on_set_crossfade.clone();
        let label = if secs <= 0.0 {
            "Off".into()
        } else {
            format!("{}s", secs as u32)
        };
        crossfade_row = crossfade_row.child(chip_btn(
            ("xf-preset", i).into(),
            label,
            active,
            palette,
            move |w, cx| cb(secs, w, cx),
        ));
    }

    let mut action_row = div().flex().flex_wrap().items_center().gap_1p5();
    for (i, &act) in PLAY_ACTIONS.iter().enumerate() {
        let active = user_state.play_actions.album == act;
        let cb = on_set_play_action.clone();
        action_row = action_row.child(chip_btn(
            ("pa-mode", i).into(),
            act.label(),
            active,
            palette,
            move |w, cx| cb(act, w, cx),
        ));
    }

    let can_delete_profile = user_state.profiles.len() > 1;
    let mut prof_pills = div().flex().flex_wrap().items_center().gap_2();
    for (i, p) in user_state.profiles.iter().enumerate() {
        let active = p.id == user_state.active_profile_id;
        let id = p.id;
        let name = p.name.clone();
        if profile_rename_id == Some(id) {
            let cb_ok = on_confirm_rename_profile.clone();
            let cb_cancel = on_cancel_rename_profile.clone();
            prof_pills = prof_pills.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_md()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.focus_ring)
                    .child(
                        div()
                            .w(px(160.0))
                            .child(Input::new(profile_rename_input).appearance(false)),
                    )
                    .child(
                        div()
                            .id(("prof-ren-ok", i))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.bg_hover))
                            .tooltip(|w, cx| Tooltip::new("Save name").build(w, cx))
                            .on_click(move |_, w, cx| cb_ok(w, cx))
                            .child(icon(IconName::Check, 13.0, palette.accent_text)),
                    )
                    .child(
                        div()
                            .id(("prof-ren-cancel", i))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.bg_hover))
                            .tooltip(|w, cx| Tooltip::new("Cancel").build(w, cx))
                            .on_click(move |_, w, cx| cb_cancel(w, cx))
                            .child(icon(IconName::X, 13.0, palette.text_secondary)),
                    ),
            );
        } else if profile_delete_confirm_id == Some(id) {
            let cb_confirm = on_confirm_delete_profile.clone();
            let cb_cancel = on_cancel_delete_profile.clone();
            prof_pills = prof_pills.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.error_bg)
                    .text_xs()
                    .child(
                        div()
                            .text_color(palette.text_primary)
                            .child(format!("Delete '{}'?", name)),
                    )
                    .child(
                        div()
                            .id(("prof-del-ok", i))
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(palette.error_bg)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xFFFFFF))
                            .on_click(move |_, w, cx| cb_confirm(id, w, cx))
                            .child("Delete"),
                    )
                    .child(chip_btn(
                        ("prof-del-cancel", i).into(),
                        "Cancel",
                        false,
                        palette,
                        move |w, cx| cb_cancel(w, cx),
                    )),
            );
        } else {
            let cb_sw = on_switch_profile.clone();
            let cb_ren = on_start_rename_profile.clone();
            let cb_del = on_request_delete_profile.clone();
            let ren_name = name.clone();
            let fg_icon = if active {
                rgb(0xFFFFFF)
            } else {
                palette.text_secondary
            };
            prof_pills = prof_pills.child(
                div()
                    .id(("prof-btn", i))
                    .flex()
                    .items_center()
                    .max_w(px(280.0))
                    .overflow_hidden()
                    .gap_1()
                    .pl_2p5()
                    .pr_1()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .text_xs()
                    .when(active, |el| {
                        el.bg(palette.accent_primary)
                            .border_1()
                            .border_color(palette.focus_ring)
                            .text_color(rgb(0xFFFFFF))
                    })
                    .when(!active, |el| {
                        el.bg(palette.bg_sidebar)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .text_color(palette.text_secondary)
                            .hover(|s| s.bg(palette.bg_hover))
                    })
                    .on_click(move |_, w, cx| cb_sw(id, w, cx))
                    .child(div().min_w_0().truncate().pr_1().child(name))
                    .child(
                        div()
                            .id(("prof-ren", i))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(if active {
                                    rgba(0xFFFFFF33)
                                } else {
                                    rgba(0x00000022)
                                })
                            })
                            .tooltip(|w, cx| Tooltip::new("Rename profile").build(w, cx))
                            .on_click(move |_, w, cx| {
                                cx.stop_propagation();
                                cb_ren(id, ren_name.clone(), w, cx);
                            })
                            .child(icon(IconName::PenTool, 11.0, fg_icon)),
                    )
                    .child(
                        div()
                            .id(("prof-del", i))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded_sm()
                            .when(can_delete_profile, |el| {
                                el.cursor_pointer()
                                    .hover(|s| {
                                        s.bg(if active {
                                            rgba(0xFFFFFF33)
                                        } else {
                                            rgba(0x00000022)
                                        })
                                    })
                                    .tooltip(|w, cx| Tooltip::new("Delete profile").build(w, cx))
                                    .on_click(move |_, w, cx| {
                                        cx.stop_propagation();
                                        cb_del(id, w, cx);
                                    })
                            })
                            .when(!can_delete_profile, |el| {
                                el.opacity(0.35)
                                    .cursor_default()
                                    .tooltip(|w, cx| {
                                        Tooltip::new("Cannot delete the last profile").build(w, cx)
                                    })
                            })
                            .child(icon(IconName::X, 11.0, fg_icon)),
                    ),
            );
        }
    }

    let prof_row = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("Each profile stores its own playlists, smart playlists, history, Listen Later, playback & DSP settings, keyboard shortcuts, and theme."),
        )
        .child(prof_pills)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(200.0))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .child(Input::new(profile_new_input).appearance(false)),
                )
                .child(
                    div()
                        .id("prof-new")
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
                        .on_click(move |_, w, cx| on_create_profile(w, cx))
                        .child(icon(IconName::Plus, 13.0, palette.accent_text))
                        .child("New Profile"),
                ),
        );

    let pad = layout.hero_pad();
    let content = div()
        .flex()
        .flex_shrink_0()
        .flex_col()
        .w_full()
        .max_w(px(960.0))
        .gap_6()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Settings"),
        )
        .child(
            section_card(
                "Storage",
                palette,
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id("set-add-folder")
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(palette.accent_primary)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xFFFFFF))
                                    .on_click(move |_, w, cx| on_add_folder(w, cx))
                                    .child(icon(IconName::FolderOpen, 14.0, rgb(0xFFFFFF)))
                                    .child("Add Watched Folder"),
                            )
                            .child(
                                div()
                                    .id("set-rescan")
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(palette.bg_sidebar)
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .text_xs()
                                    .text_color(palette.text_primary)
                                    .hover(|s| s.bg(palette.bg_hover))
                                    .on_click(move |_, w, cx| on_rescan(w, cx))
                                    .child(icon(IconName::Radio, 14.0, palette.text_primary))
                                    .child(if scanning {
                                        if scan_total > 0 {
                                            format!("Scanning ({scanned_files}/{scan_total})...")
                                        } else {
                                            "Scanning...".into()
                                        }
                                    } else {
                                        "Rescan Library".into()
                                    }),
                            ),
                    )
                    .child(root_list),
            ),
        )
        .child(
            section_card(
                "Playback & Audio Analysis",
                palette,
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(setting_row("Volume Leveling", leveling_row, palette))
                    .child(setting_row("Crossfade", crossfade_row, palette))
                    .child(setting_row("Default Play Action", action_row, palette))
                    .child(setting_row(
                        "Playback Mode",
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .child(chip_btn(
                                "set-mode-albums".into(),
                                "Play Across Albums",
                                play_across_albums,
                                palette,
                                on_toggle_play_across_albums,
                            ))
                            .child(chip_btn(
                                "set-mode-radio".into(),
                                "Local Radio",
                                local_radio_enabled,
                                palette,
                                on_toggle_local_radio,
                            ))
                            .child(chip_btn(
                                "set-mode-shuffle".into(),
                                "Shuffle",
                                shuffle,
                                palette,
                                on_toggle_shuffle,
                            )),
                        palette,
                    ))
                    .child(setting_row(
                        "Repeat Mode",
                        chip_btn(
                            "set-repeat-mode".into(),
                            repeat.label(),
                            repeat != RepeatMode::Off,
                            palette,
                            on_cycle_repeat,
                        ),
                        palette,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(
                                "Play Across Albums, Local Radio, and Shuffle are mutually exclusive. Play Across Albums strictly follows Albums view order (A-Z) and wraps to the first album when Repeat is set to All.",
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child("Loudness, True Peak, DR, Waveforms & 23D Vectors"),
                            )
                            .child(
                                div()
                                    .id("set-analyze")
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_1p5()
                                    .px_3()
                                    .py_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(palette.bg_sidebar)
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .text_xs()
                                    .text_color(palette.text_primary)
                                    .hover(|s| s.bg(palette.bg_hover))
                                    .on_click(move |_, w, cx| on_analyze(w, cx))
                                    .child(icon(IconName::AudioWaveform, 13.0, palette.text_primary))
                                    .child(if analyzing {
                                        if analysis_total > 0 {
                                            format!("Analyzing ({analyzed_files}/{analysis_total})...")
                                        } else {
                                            "Analyzing...".into()
                                        }
                                    } else {
                                        "Analyze Library".into()
                                    }),
                            ),
                    ),
            ),
        )
        .child(section_card(
            "Metadata Providers & Offline Mode",
            palette,
            {
                let mut row = div().flex().flex_wrap().items_center().gap_1p5();
                let toggles: [(&str, bool, usize); 7] = [
                    ("Offline Mode", metadata_settings.offline_mode, 0),
                    ("MusicBrainz", metadata_settings.musicbrainz, 1),
                    ("Cover Art Archive", metadata_settings.cover_art_archive, 2),
                    ("Wikipedia", metadata_settings.wikipedia, 3),
                    ("LRCLIB Lyrics", metadata_settings.lrclib, 4),
                    ("Radio Browser", metadata_settings.radio_browser, 5),
                    ("AcoustID", metadata_settings.acoustid, 6),
                ];
                for (label, enabled, idx) in toggles {
                    let mut next = metadata_settings.clone();
                    match idx {
                        0 => next.offline_mode = !next.offline_mode,
                        1 => next.musicbrainz = !next.musicbrainz,
                        2 => next.cover_art_archive = !next.cover_art_archive,
                        3 => next.wikipedia = !next.wikipedia,
                        4 => next.lrclib = !next.lrclib,
                        5 => next.radio_browser = !next.radio_browser,
                        _ => next.acoustid = !next.acoustid,
                    }
                    let cb = on_set_metadata.clone();
                    let chip_enabled = idx == 0 || !metadata_settings.offline_mode;
                    let tip = if !chip_enabled {
                        Some("Disabled while Offline Mode is enabled")
                    } else {
                        None
                    };
                    row = row.child(chip_btn_ext(
                        ("meta-t", idx).into(),
                        label,
                        enabled,
                        chip_enabled,
                        tip,
                        palette,
                        move |w, cx| cb(next.clone(), w, cx),
                    ));
                }
                row
            },
        ))
        .child(section_card(
            "Network, Multi-Room & Extensions",
            palette,
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(format!("Core Mode: {}", server_status.mode))
                        .child(format!(
                            "ORAT: {}",
                            server_status.orat_listening.as_deref().unwrap_or("off")
                        ))
                        .child(format!(
                            "SlimProto: {}",
                            server_status.slimproto_listening.as_deref().unwrap_or("off")
                        ))
                        .child(format!(
                            "WS JSON-RPC: {}",
                            server_status.ws_rpc_listening.as_deref().unwrap_or("off")
                        ))
                        .child(format!("Endpoints: {discovered_endpoints}"))
                        .child(format!("Remote Clients: {}", server_status.connected_clients)),
                )
                .child({
                    let mut row = div().flex().flex_wrap().items_center().gap_1p5();
                    let net_toggles: [(&str, bool, usize); 3] = [
                        ("SlimProto", network_settings.slimproto_enabled, 0),
                        ("WS JSON-RPC", network_settings.ws_rpc_enabled, 1),
                        ("mDNS Discovery", network_settings.mdns_enabled, 2),
                    ];
                    for (label, enabled, idx) in net_toggles {
                        let mut next = network_settings.clone();
                        match idx {
                            0 => next.slimproto_enabled = !next.slimproto_enabled,
                            1 => next.ws_rpc_enabled = !next.ws_rpc_enabled,
                            _ => next.mdns_enabled = !next.mdns_enabled,
                        }
                        let cb = on_set_network.clone();
                        row = row.child(chip_btn(
                            ("net-t", idx).into(),
                            label,
                            enabled,
                            palette,
                            move |w, cx| cb(next.clone(), w, cx),
                        ));
                    }
                    row.child(
                        div()
                            .id("net-refresh")
                            .px_2p5()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(palette.bg_sidebar)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .text_xs()
                            .text_color(palette.text_primary)
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| on_refresh_network(w, cx))
                            .child("Refresh Endpoints"),
                    )
                }),
        ))
        .child(section_card(
            "Database Backup, Restore & Cleanup",
            palette,
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .bg(palette.bg_sidebar)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .text_color(palette.accent_text)
                                .child(if server_status.is_portable {
                                    "Mode: Portable (Single Folder)"
                                } else {
                                    "Mode: Installed"
                                }),
                        )
                        .when(!server_status.data_dir.is_empty(), |el| {
                            el.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .child(format!("Data Dir: {}", server_status.data_dir)),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(chip_btn("db-bkp".into(), "Create Backup", true, palette, on_backup))
                        .child(chip_btn("db-bkp-to".into(), "Backup to…", false, palette, on_backup_to))
                        .child(chip_btn(
                            "db-rst-pick".into(),
                            "Restore from Backup…",
                            false,
                            palette,
                            on_pick_restore,
                        ))
                        .when(last_backup.is_some() && restore_confirm_path.is_none(), |el| {
                            el.child(chip_btn(
                                "db-rst-latest".into(),
                                "Restore Latest",
                                false,
                                palette,
                                on_request_restore_latest,
                            ))
                        })
                        .child(chip_btn("db-cln-prev".into(), "Scan Missing & Orphans", false, palette, on_preview_cleanup))
                        .when(!cleanup_confirm_pending, |el| {
                            el.child(chip_btn(
                                "db-cln-run".into(),
                                "Run Library Cleanup",
                                false,
                                palette,
                                on_request_cleanup,
                            ))
                        })
                        .when(cleanup_confirm_pending, |el| {
                            el.child(
                                div()
                                    .id("db-cln-confirm")
                                    .max_w(px(220.0))
                                    .overflow_hidden()
                                    .truncate()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .bg(palette.error_bg)
                                    .border_1()
                                    .border_color(palette.error_bg)
                                    .text_color(rgb(0xFFFFFF))
                                    .on_click(move |_, w, cx| on_execute_cleanup(w, cx))
                                    .child("Confirm Cleanup"),
                            )
                            .child(chip_btn(
                                "db-cln-cancel".into(),
                                "Cancel",
                                false,
                                palette,
                                on_cancel_cleanup,
                            ))
                        }),
                )
                .when_some(restore_confirm_path, |el, path| {
                    let fname = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    el.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(palette.bg_sidebar)
                            .border_1()
                            .border_color(palette.error_bg)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child(format!(
                                                "Replace current library & settings with {fname}?"
                                            )),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                            .child(path.display().to_string()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("db-rst-confirm")
                                            .px_2p5()
                                            .py_1()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .bg(palette.error_bg)
                                            .border_1()
                                            .border_color(palette.error_bg)
                                            .text_color(rgb(0xFFFFFF))
                                            .on_click(move |_, w, cx| on_confirm_restore(w, cx))
                                            .child("Confirm Restore"),
                                    )
                                    .child(chip_btn(
                                        "db-rst-cancel".into(),
                                        "Cancel",
                                        false,
                                        palette,
                                        on_cancel_restore,
                                    )),
                            ),
                    )
                })
                .when_some(last_backup, |el, info| {
                    el.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(format!(
                                "Last backup: {} ({:.1} KB)",
                                info.path.display(),
                                info.size_bytes as f64 / 1024.0
                            )),
                    )
                })
                .when_some(last_restore, |el, path| {
                    el.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(palette.accent_text)
                            .child(format!(
                                "Restored from: {} — If migrating to a new portable folder without copying data/artwork/, run Rescan Library to rebuild cover art.",
                                path.display()
                            )),
                    )
                })
                .when_some(cleanup_report, |el, rep| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(format!(
                                "Cleanup {}: {} missing files, {} orphan albums, {} stale artwork ({:.1} KB)",
                                if rep.executed { "completed" } else { "preview" },
                                rep.missing_files,
                                rep.orphaned_albums,
                                rep.stale_artwork_files,
                                rep.reclaimed_bytes as f64 / 1024.0
                            )),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(
                            "How to restore: Click \"Restore from Backup…\" and select any .db backup file \
                             (saved by default in <Data Dir>/backups/), then click \"Confirm Restore\". \
                             Backups from older versions are migrated automatically.",
                        )
                        .child(
                            "Upgrading or moving to another Portable folder: Either copy the entire data/ folder \
                             (keeps library.db, backups, and cached artwork) while Retrono is closed, or use \
                             \"Restore from Backup…\" to import a .db file and run \"Rescan Library\" to rebuild cover art.",
                        ),
                ),
        ))
        .child(section_card(
            "Keyboard Shortcuts",
            palette,
            {
                let mut col = div().flex().flex_col().gap_1p5();
                for (si, sb) in shortcuts.iter().enumerate() {
                    let act = sb.action;
                    let rebinding = rebinding_action == Some(act);
                    let cb = on_start_rebind.clone();
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .py_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(palette.text_primary)
                                    .child(act.label()),
                            )
                            .child(div().flex_shrink_0().child(chip_btn(
                                ("kb-btn", si).into(),
                                if rebinding {
                                    "Press keys...".to_string()
                                } else {
                                    sb.binding.display_label()
                                },
                                rebinding,
                                palette,
                                move |w, cx| cb(act, w, cx),
                            ))),
                    );
                }
                col.child(
                    div()
                        .pt_2()
                        .flex()
                        .justify_end()
                        .child(chip_btn("kb-reset".into(), "Reset Defaults", false, palette, on_reset_shortcuts)),
                )
            },
        ))
        .child(section_card("Local Profiles", palette, prof_row))
        .child(section_card(
            "About Retrono",
            palette,
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(format!("Retrono v{}", env!("CARGO_PKG_VERSION"))),
                        )
                        .child("License: Apache-2.0")
                        .child(
                            div()
                                .id("about-repo-link")
                                .text_color(palette.accent_text)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .on_click(|_, _, cx| cx.open_url("https://github.com/chiay/retrono"))
                                .child("https://github.com/chiay/retrono"),
                        )
                        .child(if server_status.is_portable {
                            "Distribution: Portable (Single Folder)"
                        } else {
                            "Distribution: Installed"
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Trademark Notice"),
                        )
                        .child(
                            "\"Retrono\" and the Retrono logo are identifiers of the open-source Retrono project. \
                             All third-party product, platform, and protocol names (including Windows, WASAPI, ASIO, \
                             macOS, CoreAudio, Linux, ALSA, PipeWire, FLAC, DSD, Squeezelite, AirPlay, Chromecast, \
                             UPnP/DLNA, MusicBrainz, Wikipedia, OPRA, and AcoustID) are trademarks of their respective \
                             owners and are referenced solely to describe technical interoperability, with no affiliation \
                             or endorsement implied. ASIO is a trademark of Steinberg Media Technologies GmbH.",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Disclaimers & Audio Safety"),
                        )
                        .child(
                            "Provided \"AS IS\", without warranty of any kind, under the Apache License 2.0. \
                             Audio Hardware & Hearing Safety: Exclusive Mode (WASAPI Exclusive, ASIO, CoreAudio Hog Mode, \
                             ALSA hw:) and Native DSD/DoP streams may bypass OS volume mixers and output at full scale \
                             (100%). Always verify your DAC or amplifier volume level before starting playback.",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Privacy & Open-Source Principles"),
                        )
                        .child(
                            "Retrono is free, local-first, and requires zero sign-in, zero subscription, and zero telemetry. \
                             All optional metadata enrichers are user-toggleable and cached locally. Built with permissive \
                             open-source libraries (Apache-2.0, MIT, BSD, ISC, Zlib, CDLA-Permissive-2.0) and weak \
                             file-level copyleft MPL-2.0 components (including symphonia), with zero GPL/AGPL dependencies. \
                             Optional OPRA headphone EQ presets and Wikipedia biographies are licensed under CC BY-SA 4.0 \
                             (see LICENSE, NOTICE, and THIRD_PARTY_LICENSES.md).",
                        ),
                ),
        ))
        .into_any_element();

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .child(content)
        .overflow_y_scrollbar()
        .id("view-settings")
}

fn section_card(title: &'static str, palette: Palette, body: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .p_5()
        .gap_3()
        .rounded_lg()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(body)
}

fn setting_row(label: &'static str, control: impl IntoElement, palette: Palette) -> impl IntoElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(div().text_xs().text_color(palette.text_secondary).child(label))
        .child(control)
}

fn chip_btn(
    id: ElementId,
    label: impl Into<SharedString>,
    active: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    chip_btn_ext(id, label, active, true, None, palette, on_click)
}

fn chip_btn_ext(
    id: ElementId,
    label: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    tooltip: Option<&'static str>,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .max_w(px(220.0))
        .overflow_hidden()
        .truncate()
        .px_2p5()
        .py_1()
        .rounded_md()
        .text_xs()
        .when_some(tooltip, |el, tip| {
            el.tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
        })
        .when(active, |el| {
            el.bg(palette.accent_primary)
                .border_1()
                .border_color(palette.focus_ring)
                .text_color(rgb(0xFFFFFF))
        })
        .when(!active, |el| {
            el.bg(palette.bg_sidebar)
                .border_1()
                .border_color(palette.border_subtle)
                .text_color(palette.text_secondary)
        })
        .when(enabled, |el| {
            el.cursor_pointer()
                .when(!active, |el| el.hover(|s| s.bg(palette.bg_hover)))
                .on_click(move |_, w, cx| on_click(w, cx))
        })
        .when(!enabled, |el| el.opacity(0.4))
        .child(label.into())
}

#[cfg(test)]
mod tests {
    use super::next_default_profile_name;
    use retrono_core::Profile;

    fn prof(id: i64, name: &str) -> Profile {
        Profile {
            id,
            name: name.to_string(),
            created_at: 0,
        }
    }

    #[test]
    fn next_default_profile_name_skips_existing_names() {
        assert_eq!(next_default_profile_name(&[prof(1, "Default")]), "Profile 2");
        assert_eq!(
            next_default_profile_name(&[prof(1, "Default"), prof(2, "Profile 2")]),
            "Profile 3"
        );
        assert_eq!(
            next_default_profile_name(&[prof(1, "Default"), prof(2, "profile 3")]),
            "Profile 4"
        );
    }
}
