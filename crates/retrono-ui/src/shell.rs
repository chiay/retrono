use crate::{
    device_picker::{DeviceBackendFilter, render_device_picker},
    icons::icon,
    layout::LayoutMetrics,
    media_controls::OsMediaControls,
    playbar::{render_playbar, render_volume_popover},
    queue_panel::render_queue_panel,
    sidebar::render_sidebar,
    signal_path::render_signal_path_popover,
    theme::{Palette, apply_kit_theme, is_dark},
    views::{
        album_detail::{TagEditorInputs, render_album_detail},
        albums::render_albums,
        artist_detail::render_artist_detail,
        artists::render_artists,
        composers::render_composers,
        compositions::{render_compositions, render_work_detail},
        dsp::render_dsp,
        empty_state,
        focus_bar::render_focus_bar,
        folders::render_folders,
        genres::render_genres,
        history::render_history,
        home::render_home,
        listen_later::render_listen_later,
        live_radio::render_live_radio,
        now_playing::{
            NowPlayingTab, active_lyric_index, centered_lyric_offset_y, render_display_mode,
            render_now_playing,
        },
        playlists::render_playlists,
        search::render_search_results,
        settings::{next_default_profile_name, render_settings},
        tags::render_tags,
        tracks::render_tracks,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        Sizable as _,
        TitleBar,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use retrono_core::{
    AlbumDetail, AlbumIdentificationCandidate, AlbumSummary, ArtistDetail, BackupInfo,
    ComposerSummary, CoreCommand, CoreEvent, DeviceInfo, DspConfig, DspPreset, DspStageKind,
    FocusFacet, FocusLogic, FocusQuery, FocusResult, FolderEntry, GenreSummary,
    GraphStateSnapshot, HistoryEntry, KeyBinding, LibraryCleanupReport, LibrarySnapshot,
    LyricLine, NetworkSettings, NowPlayingEnrichment, OpraProfile, PlayAction, PlayActionPrefs,
    PlaybackState,
    QueueSnapshot, RadioStation, RepeatMode, Route, SearchResults, ServerStatus, ShortcutAction,
    ShortcutBinding, ThemeMode, TrackRow, TrackTagEdit, UiPrefs, UserStateSnapshot,
    VolumeLevelingConfig, WorkDetail, WorkSummary, ZonesSnapshot, default_shortcuts,
};
use retrono_server::CoreHandle;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePopover {
    None,
    SignalPath,
    Devices,
    Queue,
    Bookmarks,
    Volume,
}

const SLEEP_CYCLE_MINS: &[Option<u64>] = &[None, Some(15), Some(30), Some(60)];

struct PlaybarEntity {
    shell: WeakEntity<ShellView>,
    cmd_tx: flume::Sender<CoreCommand>,
    playback: PlaybackState,
    shuffle: bool,
    repeat: RepeatMode,
    hover_ratio: Option<f32>,
    scrub_ratio: Option<f32>,
    queue_open: bool,
    vol_open: bool,
    dsp_active: bool,
    zone_group_extra: usize,
    theme_mode: ThemeMode,
}

impl Render for PlaybarEntity {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let cmd_shuf = self.cmd_tx.clone();
        let cmd_play = self.cmd_tx.clone();
        let cmd_prev = self.cmd_tx.clone();
        let cmd_next = self.cmd_tx.clone();
        let cmd_rep = self.cmd_tx.clone();
        let cmd_seek = self.cmd_tx.clone();
        let cmd_mute = self.cmd_tx.clone();
        let self_scrub = cx.entity().downgrade();
        let self_hov = cx.entity().downgrade();
        let sh_np = self.shell.clone();
        let sh_dm = self.shell.clone();
        let sh_q = self.shell.clone();
        let sh_dsp = self.shell.clone();
        let sh_vol = self.shell.clone();
        let sh_sp = self.shell.clone();
        let sh_dev = self.shell.clone();

        let viewport_w = f32::from(window.viewport_size().width);
        render_playbar(
            &self.playback,
            self.shuffle,
            self.repeat,
            palette,
            self.hover_ratio,
            self.scrub_ratio,
            self.queue_open,
            self.vol_open,
            self.dsp_active,
            self.zone_group_extra,
            viewport_w,
            move |_, _| {
                let _ = cmd_shuf.send(CoreCommand::ToggleShuffle);
            },
            move |_, _| {
                let _ = cmd_play.send(CoreCommand::TogglePlayPause);
            },
            move |_, _| {
                let _ = cmd_prev.send(CoreCommand::PrevTrack);
            },
            move |_, _| {
                let _ = cmd_next.send(CoreCommand::NextTrack);
            },
            move |_, _| {
                let _ = cmd_rep.send(CoreCommand::CycleRepeat);
            },
            move |secs, _, _| {
                let _ = cmd_seek.send(CoreCommand::Seek(secs));
            },
            move |ratio, _, cx| {
                let _ = self_scrub.update(cx, |this, cx| {
                    if this.scrub_ratio != ratio {
                        this.scrub_ratio = ratio;
                        cx.notify();
                    }
                });
            },
            move |ratio, _, cx| {
                let _ = self_hov.update(cx, |this, cx| {
                    if this.hover_ratio != ratio {
                        this.hover_ratio = ratio;
                        cx.notify();
                    }
                });
            },
            move |_, cx| {
                let _ = sh_np.update(cx, |this, cx| this.navigate(Route::NowPlaying, cx));
            },
            move |_, cx| {
                let _ = sh_dm.update(cx, |this, cx| this.navigate(Route::DisplayMode, cx));
            },
            move |_, cx| {
                let _ = sh_q.update(cx, |this, cx| this.toggle_popover(ActivePopover::Queue, cx));
            },
            move |_, cx| {
                let _ = sh_dsp.update(cx, |this, cx| {
                    if this.route == Route::Dsp {
                        this.go_back(cx);
                    } else {
                        this.navigate(Route::Dsp, cx);
                    }
                });
            },
            move |_, cx| {
                let _ = sh_vol.update(cx, |this, cx| this.toggle_popover(ActivePopover::Volume, cx));
            },
            move |_, _| {
                let _ = cmd_mute.send(CoreCommand::ToggleMute);
            },
            move |_, cx| {
                let _ = sh_sp.update(cx, |this, cx| this.toggle_popover(ActivePopover::SignalPath, cx));
            },
            move |_, cx| {
                let _ = sh_dev.update(cx, |this, cx| {
                    this.toggle_popover(ActivePopover::Devices, cx);
                    this.send_cmd(CoreCommand::RefreshDevices);
                });
            },
        )
    }
}

struct StatusBadgeEntity {
    scanning: bool,
    scanned_files: u64,
    scan_total: u64,
    analyzing: bool,
    analyzed_files: u64,
    analysis_total: u64,
    theme_mode: ThemeMode,
}

impl Render for StatusBadgeEntity {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let compact = f32::from(window.viewport_size().width) < 960.0;
        if self.scanning {
            let label = if self.scan_total > 0 {
                if compact {
                    format!("Scan {}/{}", self.scanned_files, self.scan_total)
                } else {
                    format!("Scanning {} / {}", self.scanned_files, self.scan_total)
                }
            } else if compact {
                "Scan...".into()
            } else {
                "Scanning...".into()
            };
            return div()
                .flex_shrink_0()
                .px_2()
                .h(px(22.0))
                .flex()
                .items_center()
                .rounded_sm()
                .bg(palette.bg_surface)
                .text_xs()
                .text_color(palette.accent_text)
                .child(label)
                .into_any_element();
        }
        if self.analyzing {
            let label = if self.analysis_total > 0 {
                if compact {
                    format!("Ana {}/{}", self.analyzed_files, self.analysis_total)
                } else {
                    format!("Analyzing {} / {}", self.analyzed_files, self.analysis_total)
                }
            } else if compact {
                "Ana...".into()
            } else {
                "Analyzing...".into()
            };
            return div()
                .flex_shrink_0()
                .px_2()
                .h(px(22.0))
                .flex()
                .items_center()
                .rounded_sm()
                .bg(palette.bg_surface)
                .text_xs()
                .text_color(palette.text_secondary)
                .child(label)
                .into_any_element();
        }
        div().into_any_element()
    }
}

struct DspLiveBadgeEntity {
    processing_speed: Option<f32>,
    clipping: bool,
    theme_mode: ThemeMode,
}

impl Render for DspLiveBadgeEntity {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        div()
            .flex()
            .items_center()
            .gap_2()
            .when_some(self.processing_speed, |el, speed| {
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
            .when(self.clipping, |el| {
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
    }
}

const LYRICS_MANUAL_SCROLL_PAUSE: Duration = Duration::from_secs(4);

struct NowPlayingEntity {
    shell: WeakEntity<ShellView>,
    cmd_tx: flume::Sender<CoreCommand>,
    playback: PlaybackState,
    enrichment: Option<NowPlayingEnrichment>,
    tab: NowPlayingTab,
    hover_ratio: Option<f32>,
    scrub_ratio: Option<f32>,
    display_mode: bool,
    sidebar_override: Option<bool>,
    theme_mode: ThemeMode,
    lyrics_scroll: ScrollHandle,
    lyrics_key: Option<(PathBuf, usize)>,
    lyrics_last_active_idx: Option<usize>,
    lyrics_layout_ready: bool,
    lyrics_center_scheduled: bool,
    lyrics_expected_offset_y: Option<f32>,
    lyrics_manual_scroll_until: Option<Instant>,
}

impl NowPlayingEntity {
    fn reset_lyrics_scroll_tracking(&mut self) {
        self.lyrics_last_active_idx = None;
        self.lyrics_layout_ready = false;
        self.lyrics_center_scheduled = false;
        self.lyrics_expected_offset_y = None;
        self.lyrics_manual_scroll_until = None;
    }

    fn current_synced_lyrics(&self) -> Option<(&PathBuf, &[LyricLine])> {
        let enr = self.enrichment.as_ref()?;
        let lyr = enr.lyrics.as_ref()?;
        if lyr.synced.is_empty() {
            return None;
        }
        Some((&enr.track_path, lyr.synced.as_slice()))
    }

    fn try_center_lyric(&mut self, active_idx: usize, line_count: usize) -> bool {
        if !self.lyrics_layout_ready || self.lyrics_scroll.children_count() != line_count {
            return false;
        }
        let viewport = self.lyrics_scroll.bounds();
        if viewport.size.height <= px(0.0) {
            return false;
        }
        let Some(item) = self.lyrics_scroll.bounds_for_item(active_idx) else {
            return false;
        };
        let target_y = centered_lyric_offset_y(
            f32::from(viewport.top()),
            f32::from(viewport.size.height),
            f32::from(item.top()),
            f32::from(item.size.height),
            f32::from(self.lyrics_scroll.max_offset().y).max(0.0),
        );
        self.lyrics_scroll.set_offset(point(px(0.0), px(target_y)));
        self.lyrics_expected_offset_y = Some(target_y);
        self.lyrics_last_active_idx = Some(active_idx);
        true
    }

    fn sync_lyrics_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.display_mode || self.tab != NowPlayingTab::Lyrics {
            self.lyrics_layout_ready = false;
            return;
        }
        let Some((track_path, line_count, active_idx)) =
            self.current_synced_lyrics().and_then(|(path, synced)| {
                let idx = active_lyric_index(synced, self.playback.position_secs)?;
                Some((path.clone(), synced.len(), idx))
            })
        else {
            return;
        };

        let key = (track_path, line_count);
        if self.lyrics_key.as_ref() != Some(&key) {
            self.lyrics_key = Some(key);
            self.lyrics_scroll.set_offset(point(px(0.0), px(0.0)));
            self.reset_lyrics_scroll_tracking();
        }

        let cur_y = f32::from(self.lyrics_scroll.offset().y);
        if let Some(expected_y) = self.lyrics_expected_offset_y {
            if (cur_y - expected_y).abs() > 2.0 {
                self.lyrics_manual_scroll_until = Some(Instant::now() + LYRICS_MANUAL_SCROLL_PAUSE);
                self.lyrics_expected_offset_y = Some(cur_y);
            }
        } else if self.lyrics_layout_ready {
            self.lyrics_expected_offset_y = Some(cur_y);
        }

        if self
            .lyrics_manual_scroll_until
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        self.lyrics_manual_scroll_until = None;

        if self.lyrics_last_active_idx == Some(active_idx) {
            return;
        }

        if self.try_center_lyric(active_idx, line_count) {
            return;
        }

        self.lyrics_scroll.scroll_to_item(active_idx);
        self.lyrics_expected_offset_y = None;
        self.lyrics_last_active_idx = Some(active_idx);
        if !self.lyrics_center_scheduled {
            self.lyrics_center_scheduled = true;
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.lyrics_center_scheduled = false;
                    if this.display_mode || this.tab != NowPlayingTab::Lyrics {
                        return;
                    }
                    let Some((line_count, active_idx)) =
                        this.current_synced_lyrics().and_then(|(_, synced)| {
                            let idx = active_lyric_index(synced, this.playback.position_secs)?;
                            Some((synced.len(), idx))
                        })
                    else {
                        return;
                    };
                    this.lyrics_layout_ready = true;
                    if this
                        .lyrics_manual_scroll_until
                        .is_some_and(|until| Instant::now() < until)
                    {
                        return;
                    }
                    if this.try_center_lyric(active_idx, line_count) {
                        cx.notify();
                    }
                });
            });
        }
    }
}

impl Render for NowPlayingEntity {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let vw = f32::from(window.viewport_size().width);
        let vh = f32::from(window.viewport_size().height);
        let layout = if self.display_mode {
            LayoutMetrics::fullscreen(vw, vh)
        } else {
            LayoutMetrics::from_dims(vw, vh, self.sidebar_override)
        };

        let cmd_seek = self.cmd_tx.clone();
        let cmd_prev = self.cmd_tx.clone();
        let cmd_play = self.cmd_tx.clone();
        let cmd_next = self.cmd_tx.clone();
        let self_scrub = cx.entity().downgrade();
        let self_hov = cx.entity().downgrade();
        let sh_nav = self.shell.clone();

        if self.display_mode {
            return render_display_mode(
                &self.playback,
                self.hover_ratio,
                self.scrub_ratio,
                layout,
                palette,
                move |_, cx| {
                    let _ = sh_nav.update(cx, |this, cx| this.go_back(cx));
                },
                move |_, _| {
                    let _ = cmd_prev.send(CoreCommand::PrevTrack);
                },
                move |_, _| {
                    let _ = cmd_play.send(CoreCommand::TogglePlayPause);
                },
                move |_, _| {
                    let _ = cmd_next.send(CoreCommand::NextTrack);
                },
                move |secs, _, _| {
                    let _ = cmd_seek.send(CoreCommand::Seek(secs));
                },
                move |ratio, _, cx| {
                    let _ = self_scrub.update(cx, |this, cx| {
                        if this.scrub_ratio != ratio {
                            this.scrub_ratio = ratio;
                            cx.notify();
                        }
                    });
                },
                move |ratio, _, cx| {
                    let _ = self_hov.update(cx, |this, cx| {
                        if this.hover_ratio != ratio {
                            this.hover_ratio = ratio;
                            cx.notify();
                        }
                    });
                },
            )
            .into_any_element();
        }

        self.sync_lyrics_scroll(window, cx);
        let self_tab = cx.entity().downgrade();
        let self_seek = cx.entity().downgrade();
        let self_scroll = cx.entity().downgrade();
        render_now_playing(
            &self.playback,
            self.enrichment.as_ref(),
            self.tab,
            self.hover_ratio,
            self.scrub_ratio,
            &self.lyrics_scroll,
            layout,
            palette,
            move |tab, _, cx| {
                let _ = self_tab.update(cx, |this, cx| {
                    if this.tab != tab {
                        this.tab = tab;
                        this.reset_lyrics_scroll_tracking();
                        cx.notify();
                    }
                });
            },
            move |_, cx| {
                let _ = sh_nav.update(cx, |this, cx| this.navigate(Route::DisplayMode, cx));
            },
            move |secs, _, cx| {
                let _ = cmd_seek.send(CoreCommand::Seek(secs));
                let _ = self_seek.update(cx, |this, cx| {
                    this.lyrics_manual_scroll_until = None;
                    this.lyrics_last_active_idx = None;
                    cx.notify();
                });
            },
            move |ratio, _, cx| {
                let _ = self_scrub.update(cx, |this, cx| {
                    if this.scrub_ratio != ratio {
                        this.scrub_ratio = ratio;
                        cx.notify();
                    }
                });
            },
            move |ratio, _, cx| {
                let _ = self_hov.update(cx, |this, cx| {
                    if this.hover_ratio != ratio {
                        this.hover_ratio = ratio;
                        cx.notify();
                    }
                });
            },
            move |_, cx| {
                let _ = self_scroll.update(cx, |this, _| {
                    this.lyrics_manual_scroll_until =
                        Some(Instant::now() + LYRICS_MANUAL_SCROLL_PAUSE);
                    this.lyrics_expected_offset_y = None;
                });
            },
        )
        .into_any_element()
    }
}

struct VolumePopoverEntity {
    shell: WeakEntity<ShellView>,
    cmd_tx: flume::Sender<CoreCommand>,
    playback: PlaybackState,
    dragging: bool,
    last_sent_at: Option<Instant>,
    pending_vol: Option<f32>,
    theme_mode: ThemeMode,
}

impl Render for VolumePopoverEntity {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let self_set = cx.entity().downgrade();
        let self_drag = cx.entity().downgrade();
        let cmd_mute = self.cmd_tx.clone();
        let sh_close = self.shell.clone();

        render_volume_popover(
            &self.playback,
            self.dragging,
            palette,
            move |vol, _, cx| {
                let _ = self_set.update(cx, |this, cx| {
                    let clamped = vol.clamp(0.0, 1.0);
                    this.playback.volume = clamped;
                    if clamped > 0.0 {
                        this.playback.muted = false;
                    }
                    let should_send = !this.dragging
                        || this
                            .last_sent_at
                            .is_none_or(|t| t.elapsed() >= Duration::from_millis(33));
                    if should_send {
                        this.last_sent_at = Some(Instant::now());
                        this.pending_vol = None;
                        let _ = this.cmd_tx.send(CoreCommand::SetVolume(clamped));
                    } else {
                        this.pending_vol = Some(clamped);
                    }
                    cx.notify();
                });
            },
            move |drag, _, cx| {
                let _ = self_drag.update(cx, |this, cx| {
                    if !drag {
                        if let Some(v) = this.pending_vol.take() {
                            this.last_sent_at = Some(Instant::now());
                            let _ = this.cmd_tx.send(CoreCommand::SetVolume(v));
                        }
                    }
                    if this.dragging != drag {
                        this.dragging = drag;
                        cx.notify();
                    }
                });
            },
            move |_, _| {
                let _ = cmd_mute.send(CoreCommand::ToggleMute);
            },
            move |_, cx| {
                let _ = sh_close.update(cx, |this, cx| {
                    this.toggle_popover(ActivePopover::None, cx);
                });
            },
        )
    }
}

pub struct ShellView {
    core: CoreHandle,
    route: Route,
    back_stack: Vec<Route>,
    forward_stack: Vec<Route>,
    sidebar_override: Option<bool>,
    theme_mode: ThemeMode,
    playback: PlaybackState,
    devices: Vec<DeviceInfo>,
    zones: ZonesSnapshot,
    network_settings: NetworkSettings,
    server_status: ServerStatus,
    device_filter: DeviceBackendFilter,
    library: LibrarySnapshot,
    track_paths_arc: Arc<[PathBuf]>,
    genres_arc: Arc<[GenreSummary]>,
    composers_arc: Arc<[ComposerSummary]>,
    works_arc: Arc<[WorkSummary]>,
    history_arc: Arc<[HistoryEntry]>,
    folder_entries_arc: Arc<[FolderEntry]>,
    tagged_tracks_arc: Arc<[TrackRow]>,
    queue: QueueSnapshot,
    user_state: UserStateSnapshot,
    dsp_config: DspConfig,
    dsp_presets: Vec<DspPreset>,
    dsp_selected_stage: DspStageKind,
    dsp_selected_band: usize,
    dsp_dragging_band: Option<usize>,
    opra_search_input: Entity<InputState>,
    opra_results: Vec<OpraProfile>,
    opra_total: usize,
    opra_syncing: bool,
    graph: GraphStateSnapshot,
    focus_open: bool,
    focus_query: FocusQuery,
    focus_result: Option<FocusResult>,
    focus_albums_arc: Arc<[AlbumSummary]>,
    focus_tracks_arc: Arc<[TrackRow]>,
    focus_paths_arc: Arc<[PathBuf]>,
    work_detail: Option<WorkDetail>,
    selected_tag_id: Option<i64>,
    tagged_albums: Vec<AlbumSummary>,
    new_tag_input: Entity<InputState>,
    radio_search_input: Entity<InputState>,
    radio_directory: Vec<RadioStation>,
    album_detail: Option<AlbumDetail>,
    artist_detail: Option<ArtistDetail>,
    folder_current: Option<PathBuf>,
    search_input: Entity<InputState>,
    search_results: SearchResults,
    scanning: bool,
    scanned_files: u64,
    scan_total: u64,
    analyzing: bool,
    analyzed_files: u64,
    analysis_total: u64,
    sleep_idx: usize,
    popover: ActivePopover,
    last_error: Option<String>,
    shortcuts: Vec<ShortcutBinding>,
    rebinding_action: Option<ShortcutAction>,
    last_backup: Option<BackupInfo>,
    last_restore: Option<PathBuf>,
    restore_confirm_path: Option<PathBuf>,
    cleanup_report: Option<LibraryCleanupReport>,
    cleanup_confirm_pending: bool,
    profile_new_input: Entity<InputState>,
    profile_rename_input: Entity<InputState>,
    profile_rename_id: Option<i64>,
    profile_delete_confirm_id: Option<i64>,
    album_id_candidates: Vec<AlbumIdentificationCandidate>,
    editing_track_id: Option<i64>,
    tag_title_input: Entity<InputState>,
    tag_artist_input: Entity<InputState>,
    tag_album_input: Entity<InputState>,
    tag_year_input: Entity<InputState>,
    tag_genre_input: Entity<InputState>,
    playbar_entity: Entity<PlaybarEntity>,
    status_entity: Entity<StatusBadgeEntity>,
    dsp_badge_entity: Entity<DspLiveBadgeEntity>,
    now_playing_entity: Entity<NowPlayingEntity>,
    volume_entity: Entity<VolumePopoverEntity>,
    focus_handle: FocusHandle,
    albums_scroll: UniformListScrollHandle,
    artists_scroll: UniformListScrollHandle,
    tracks_scroll: UniformListScrollHandle,
    compositions_scroll: UniformListScrollHandle,
    composers_scroll: UniformListScrollHandle,
    genres_scroll: UniformListScrollHandle,
    folders_scroll: UniformListScrollHandle,
    playlists_scroll: UniformListScrollHandle,
    history_scroll: UniformListScrollHandle,
    queue_upcoming_scroll: UniformListScrollHandle,
    opra_scroll: UniformListScrollHandle,
    album_detail_scroll: ScrollHandle,
    media_controls: OsMediaControls,
    _event_task: Task<()>,
    _appearance_sub: Subscription,
    _search_sub: Subscription,
    _opra_sub: Subscription,
    _radio_sub: Subscription,
    _tag_sub: Subscription,
    _profile_new_sub: Subscription,
    _profile_rename_sub: Subscription,
    _search_debounce: Option<Task<()>>,
    _opra_debounce: Option<Task<()>>,
}

impl ShellView {
    pub fn new(core: CoreHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme_mode = core.initial_ui_prefs.theme_mode;
        let sidebar_override = core.initial_ui_prefs.sidebar_collapsed;
        apply_kit_theme(theme_mode, window, cx);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let albums_scroll = UniformListScrollHandle::new();
        let artists_scroll = UniformListScrollHandle::new();
        let tracks_scroll = UniformListScrollHandle::new();
        let compositions_scroll = UniformListScrollHandle::new();
        let composers_scroll = UniformListScrollHandle::new();
        let genres_scroll = UniformListScrollHandle::new();
        let folders_scroll = UniformListScrollHandle::new();
        let playlists_scroll = UniformListScrollHandle::new();
        let history_scroll = UniformListScrollHandle::new();
        let queue_upcoming_scroll = UniformListScrollHandle::new();
        let opra_scroll = UniformListScrollHandle::new();
        let album_detail_scroll = ScrollHandle::new();

        let shell_weak = cx.entity().downgrade();
        let playbar_entity = cx.new(|_| PlaybarEntity {
            shell: shell_weak.clone(),
            cmd_tx: core.cmd_tx.clone(),
            playback: PlaybackState::default(),
            shuffle: false,
            repeat: RepeatMode::Off,
            hover_ratio: None,
            scrub_ratio: None,
            queue_open: false,
            vol_open: false,
            dsp_active: false,
            zone_group_extra: 0,
            theme_mode,
        });
        let status_entity = cx.new(|_| StatusBadgeEntity {
            scanning: false,
            scanned_files: 0,
            scan_total: 0,
            analyzing: false,
            analyzed_files: 0,
            analysis_total: 0,
            theme_mode,
        });
        let dsp_badge_entity = cx.new(|_| DspLiveBadgeEntity {
            processing_speed: None,
            clipping: false,
            theme_mode,
        });
        let now_playing_entity = cx.new(|_| NowPlayingEntity {
            shell: shell_weak.clone(),
            cmd_tx: core.cmd_tx.clone(),
            playback: PlaybackState::default(),
            enrichment: None,
            tab: NowPlayingTab::AlbumArt,
            hover_ratio: None,
            scrub_ratio: None,
            display_mode: false,
            sidebar_override,
            theme_mode,
            lyrics_scroll: ScrollHandle::new(),
            lyrics_key: None,
            lyrics_last_active_idx: None,
            lyrics_layout_ready: false,
            lyrics_center_scheduled: false,
            lyrics_expected_offset_y: None,
            lyrics_manual_scroll_until: None,
        });
        let volume_entity = cx.new(|_| VolumePopoverEntity {
            shell: shell_weak,
            cmd_tx: core.cmd_tx.clone(),
            playback: PlaybackState::default(),
            dragging: false,
            last_sent_at: None,
            pending_vol: None,
            theme_mode,
        });

        let media_controls = OsMediaControls::new(window, core.cmd_tx.clone());
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search library..."));
        let cmd_search = core.cmd_tx.clone();
        let search_sub = cx.subscribe_in(&search_input, window, move |this, state, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    let q = state.read(cx).value().to_string();
                    let tx = cmd_search.clone();
                    this._search_debounce = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(120)).await;
                        let _ = tx.send(CoreCommand::SearchLibrary(q.clone()));
                        let _ = this.update(cx, |view, cx| {
                            if !q.trim().is_empty() {
                                if view.route != Route::Search {
                                    view.navigate(Route::Search, cx);
                                }
                            } else if view.route == Route::Search && !view.back_stack.is_empty() {
                                view.go_back(cx);
                            }
                        });
                    }));
                }
                InputEvent::PressEnter { .. } => {
                    this._search_debounce = None;
                    let q = state.read(cx).value().to_string();
                    let _ = cmd_search.send(CoreCommand::SearchLibrary(q.clone()));
                    if !q.trim().is_empty() {
                        this.navigate(Route::Search, cx);
                    }
                    this.focus_handle.focus(window, cx);
                }
                _ => {}
            }
        });

        let opra_search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search headphones..."));
        let new_tag_input = cx.new(|cx| InputState::new(window, cx).placeholder("New tag name..."));
        let radio_search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search radio..."));
        let tag_title_input = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        let tag_artist_input = cx.new(|cx| InputState::new(window, cx).placeholder("Artist"));
        let tag_album_input = cx.new(|cx| InputState::new(window, cx).placeholder("Album"));
        let tag_year_input = cx.new(|cx| InputState::new(window, cx).placeholder("Year"));
        let tag_genre_input = cx.new(|cx| InputState::new(window, cx).placeholder("Genre"));
        let profile_new_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Profile name..."));
        let profile_rename_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Rename profile..."));
        let cmd_opra = core.cmd_tx.clone();
        let opra_sub = cx.subscribe(&opra_search_input, move |this, state, event: &InputEvent, cx| {
            match event {
                InputEvent::Change => {
                    let q = state.read(cx).value().to_string();
                    let tx = cmd_opra.clone();
                    this._opra_debounce = Some(cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(Duration::from_millis(120)).await;
                        let _ = tx.send(CoreCommand::SearchOpra(q));
                    }));
                }
                InputEvent::PressEnter { .. } => {
                    this._opra_debounce = None;
                    let q = state.read(cx).value().to_string();
                    let _ = cmd_opra.send(CoreCommand::SearchOpra(q));
                }
                _ => {}
            }
        });
        let cmd_radio = core.cmd_tx.clone();
        let radio_sub = cx.subscribe(&radio_search_input, move |_, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let q = state.read(cx).value().to_string();
                let _ = cmd_radio.send(CoreCommand::SearchRadio(q));
            }
        });
        let cmd_tag = core.cmd_tx.clone();
        let tag_sub = cx.subscribe_in(&new_tag_input, window, move |_, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let name = state.read(cx).value().trim().to_string();
                if !name.is_empty() {
                    let _ = cmd_tag.send(CoreCommand::CreateTag(name));
                    state.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                }
            }
        });
        let cmd_prof_new = core.cmd_tx.clone();
        let profile_new_sub = cx.subscribe_in(
            &profile_new_input,
            window,
            move |_, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let name = state.read(cx).value().trim().to_string();
                    if !name.is_empty() {
                        let _ = cmd_prof_new.send(CoreCommand::CreateProfile(name));
                        state.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    }
                }
            },
        );
        let cmd_prof_ren = core.cmd_tx.clone();
        let profile_rename_sub = cx.subscribe_in(
            &profile_rename_input,
            window,
            move |this, state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    if let Some(id) = this.profile_rename_id {
                        let name = state.read(cx).value().trim().to_string();
                        if !name.is_empty() {
                            let _ = cmd_prof_ren.send(CoreCommand::RenameProfile { id, name });
                            this.profile_rename_id = None;
                            cx.notify();
                        }
                    }
                }
            },
        );

        let view_app = cx.entity().downgrade();
        let appearance_sub = window.observe_window_appearance(move |window, cx| {
            let _ = view_app.update(cx, |this, cx| {
                if this.theme_mode == ThemeMode::System {
                    apply_kit_theme(this.theme_mode, window, cx);
                    this.apply_theme_to_entities(this.theme_mode, cx);
                    cx.notify();
                }
            });
        });

        let evt_rx = core.evt_rx.clone();
        let view_evt = cx.entity().downgrade();
        let event_task = window.spawn(cx, async move |cx| {
            while let Ok(event) = evt_rx.recv_async().await {
                let alive = cx
                    .update(|window, cx| {
                        view_evt
                            .update(cx, |view, cx| {
                                let mut notify_shell = true;
                                match event {
                            CoreEvent::PlaybackUpdated(state) => {
                                view.media_controls.sync(&state);
                                let spd = state.signal_path.processing_speed;
                                let clip = state.signal_path.clipping;
                                let track_changed = state
                                    .current_track
                                    .as_ref()
                                    .map(|t| &t.path)
                                    != view
                                        .playback
                                        .current_track
                                        .as_ref()
                                        .map(|t| &t.path)
                                    || state.current_track.is_none();
                                view.playbar_entity.update(cx, |pb, cx| {
                                    if track_changed {
                                        pb.scrub_ratio = None;
                                    }
                                    pb.playback = state.clone();
                                    cx.notify();
                                });
                                view.dsp_badge_entity.update(cx, |b, cx| {
                                    if b.processing_speed != spd || b.clipping != clip {
                                        b.processing_speed = spd;
                                        b.clipping = clip;
                                        cx.notify();
                                    }
                                });
                                if matches!(view.route, Route::NowPlaying | Route::DisplayMode) {
                                    view.now_playing_entity.update(cx, |np, cx| {
                                        if track_changed {
                                            np.scrub_ratio = None;
                                            np.lyrics_key = None;
                                            np.lyrics_scroll.set_offset(point(px(0.0), px(0.0)));
                                            np.reset_lyrics_scroll_tracking();
                                        }
                                        np.playback = state.clone();
                                        np.display_mode = view.route == Route::DisplayMode;
                                        cx.notify();
                                    });
                                } else {
                                    view.now_playing_entity.update(cx, |np, _| {
                                        if track_changed {
                                            np.scrub_ratio = None;
                                            np.lyrics_key = None;
                                            np.lyrics_scroll.set_offset(point(px(0.0), px(0.0)));
                                            np.reset_lyrics_scroll_tracking();
                                        }
                                        np.playback = state.clone();
                                    });
                                }
                                if view.popover == ActivePopover::Volume {
                                    view.volume_entity.update(cx, |vp, cx| {
                                        if !vp.dragging {
                                            vp.playback = state.clone();
                                            cx.notify();
                                        }
                                    });
                                } else {
                                    view.volume_entity.update(cx, |vp, _| {
                                        vp.playback = state.clone();
                                    });
                                }
                                view.playback = state;
                                // Re-render the shell on playback updates only while SignalPath or Devices popover is open.
                                notify_shell = matches!(
                                    view.popover,
                                    ActivePopover::SignalPath | ActivePopover::Devices
                                );
                            }
                            CoreEvent::PlaybackPositionUpdated {
                                position_secs,
                                processing_speed,
                                clipping,
                            } => {
                                let prev_spd = view.playback.signal_path.processing_speed;
                                let prev_clip = view.playback.signal_path.clipping;
                                view.playback.position_secs = position_secs;
                                view.playback.signal_path.processing_speed = processing_speed;
                                view.playback.signal_path.clipping = clipping;
                                view.playbar_entity.update(cx, |pb, cx| {
                                    pb.playback.position_secs = position_secs;
                                    pb.playback.signal_path.processing_speed = processing_speed;
                                    pb.playback.signal_path.clipping = clipping;
                                    cx.notify();
                                });
                                if view.route == Route::Dsp {
                                    view.dsp_badge_entity.update(cx, |b, cx| {
                                        if b.processing_speed != processing_speed || b.clipping != clipping {
                                            b.processing_speed = processing_speed;
                                            b.clipping = clipping;
                                            cx.notify();
                                        }
                                    });
                                }
                                if matches!(view.route, Route::NowPlaying | Route::DisplayMode) {
                                    view.now_playing_entity.update(cx, |np, cx| {
                                        np.playback.position_secs = position_secs;
                                        np.playback.signal_path.processing_speed = processing_speed;
                                        np.playback.signal_path.clipping = clipping;
                                        cx.notify();
                                    });
                                }
                                notify_shell = view.popover == ActivePopover::SignalPath
                                    && (prev_spd != processing_speed || prev_clip != clipping);
                            }
                            CoreEvent::StatsUpdated(stats) => {
                                view.library.stats = stats;
                                notify_shell = matches!(view.route, Route::Home | Route::Settings);
                            }
                            CoreEvent::TrackUpdated(row) => {
                                let tid = row.id;
                                if let Some(pos) = view.library.tracks.iter().position(|t| t.id == tid) {
                                    let mut next = view.library.tracks.to_vec();
                                    next[pos] = row.clone();
                                    view.library.tracks = Arc::from(next);
                                }
                                if let Some(pos) = view.focus_tracks_arc.iter().position(|t| t.id == tid) {
                                    let mut next = view.focus_tracks_arc.to_vec();
                                    next[pos] = row.clone();
                                    view.focus_tracks_arc = Arc::from(next);
                                }
                                if let Some(ref mut ad) = view.album_detail {
                                    if let Some(t) = ad.tracks.iter_mut().find(|t| t.id == tid) {
                                        *t = row.clone();
                                    }
                                }
                                if let Some(ref mut art) = view.artist_detail {
                                    if let Some(t) = art.tracks.iter_mut().find(|t| t.id == tid) {
                                        *t = row;
                                    }
                                }
                                notify_shell = matches!(
                                    view.route,
                                    Route::Tracks | Route::AlbumDetail(_) | Route::ArtistDetail(_)
                                );
                            }
                            CoreEvent::AlbumSummaryUpdated(summary) => {
                                let aid = summary.id;
                                if let Some(pos) = view.library.albums.iter().position(|a| a.id == aid) {
                                    let mut next = view.library.albums.to_vec();
                                    next[pos] = summary.clone();
                                    view.library.albums = Arc::from(next);
                                }
                                if let Some(a) = view.library.recent_albums.iter_mut().find(|a| a.id == aid) {
                                    *a = summary.clone();
                                }
                                if let Some(pos) = view.focus_albums_arc.iter().position(|a| a.id == aid) {
                                    let mut next = view.focus_albums_arc.to_vec();
                                    next[pos] = summary.clone();
                                    view.focus_albums_arc = Arc::from(next);
                                }
                                if let Some(ref mut ad) = view.album_detail {
                                    if ad.summary.id == aid {
                                        ad.summary = summary;
                                    }
                                }
                                notify_shell = matches!(
                                    view.route,
                                    Route::Home | Route::Albums | Route::AlbumDetail(_)
                                );
                            }
                            CoreEvent::DspConfigUpdated { config, presets } => {
                                let dsp_on = config.is_effectively_active();
                                view.playbar_entity.update(cx, |pb, cx| {
                                    pb.dsp_active = dsp_on;
                                    cx.notify();
                                });
                                view.dsp_config = config;
                                view.dsp_presets = presets;
                                notify_shell = view.route == Route::Dsp;
                            }
                            CoreEvent::OpraCatalogUpdated {
                                syncing,
                                total,
                                results,
                            } => {
                                view.opra_syncing = syncing;
                                view.opra_total = total;
                                view.opra_results = results;
                                notify_shell = view.route == Route::Dsp;
                            }
                            CoreEvent::GraphStateUpdated(graph) => {
                                if view
                                    .selected_tag_id
                                    .is_some_and(|tid| !graph.tags.iter().any(|t| t.id == tid))
                                {
                                    view.selected_tag_id = None;
                                    view.tagged_albums.clear();
                                    view.tagged_tracks_arc = Arc::from([]);
                                }
                                view.composers_arc = Arc::from(graph.composers.as_slice());
                                view.works_arc = Arc::from(graph.works.as_slice());
                                view.graph = graph;
                                notify_shell = matches!(
                                    view.route,
                                    Route::Home
                                        | Route::Albums
                                        | Route::Tracks
                                        | Route::Compositions
                                        | Route::Composers
                                        | Route::Tags
                                        | Route::LiveRadio
                                        | Route::Playlists
                                        | Route::Settings
                                ) || matches!(
                                    view.popover,
                                    ActivePopover::Bookmarks | ActivePopover::Queue
                                );
                            }
                            CoreEvent::FocusResultsLoaded(res) => {
                                view.focus_albums_arc = Arc::from(res.albums.as_slice());
                                view.focus_tracks_arc = Arc::from(res.tracks.as_slice());
                                view.focus_paths_arc = Arc::from(
                                    res.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
                                );
                                view.focus_result = Some(res);
                            }
                            CoreEvent::WorkDetailLoaded(detail) => {
                                view.work_detail = Some(detail);
                            }
                            CoreEvent::TagItemsLoaded {
                                tag_id,
                                albums,
                                tracks,
                            } => {
                                view.selected_tag_id = Some(tag_id);
                                view.tagged_albums = albums;
                                view.tagged_tracks_arc = Arc::from(tracks);
                            }
                            CoreEvent::RadioDirectoryLoaded(stations) => {
                                view.radio_directory = stations;
                                notify_shell = view.route == Route::LiveRadio;
                            }
                            CoreEvent::NowPlayingEnriched(enr) => {
                                view.now_playing_entity.update(cx, |np, cx| {
                                    if np
                                        .lyrics_key
                                        .as_ref()
                                        .is_some_and(|(p, _)| p != &enr.track_path)
                                    {
                                        np.lyrics_scroll.set_offset(point(px(0.0), px(0.0)));
                                    }
                                    np.reset_lyrics_scroll_tracking();
                                    np.enrichment = Some(enr);
                                    if view.route == Route::NowPlaying {
                                        cx.notify();
                                    }
                                });
                                notify_shell = false;
                            }
                            CoreEvent::DevicesUpdated(devices) => {
                                view.devices = devices;
                                notify_shell = view.route == Route::Settings
                                    || view.popover == ActivePopover::Devices;
                            }
                            CoreEvent::ZonesUpdated(zones) => {
                                let extra = zones
                                    .zones
                                    .iter()
                                    .find(|z| z.id == zones.active_zone_id)
                                    .and_then(|z| z.group_id.as_ref())
                                    .map(|gid| {
                                        zones
                                            .zones
                                            .iter()
                                            .filter(|z| z.group_id.as_ref() == Some(gid))
                                            .count()
                                            .saturating_sub(1)
                                    })
                                    .unwrap_or(0);
                                view.playbar_entity.update(cx, |pb, cx| {
                                    pb.zone_group_extra = extra;
                                    cx.notify();
                                });
                                view.zones = zones;
                                notify_shell = view.route == Route::Settings
                                    || view.popover == ActivePopover::Devices;
                            }
                            CoreEvent::NetworkStatusUpdated { settings, status } => {
                                view.network_settings = settings;
                                view.server_status = status;
                                notify_shell = view.route == Route::Settings;
                            }
                            CoreEvent::LibraryUpdated(snapshot) => {
                                view.track_paths_arc = Arc::from(
                                    snapshot.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
                                );
                                view.genres_arc = Arc::from(snapshot.genres.as_slice());
                                view.library = snapshot;
                            }
                            CoreEvent::QueueUpdated(queue) => {
                                let shuffle = queue.shuffle;
                                let repeat = queue.repeat;
                                view.queue = queue;
                                view.playbar_entity.update(cx, |pb, cx| {
                                    if pb.shuffle != shuffle || pb.repeat != repeat {
                                        pb.shuffle = shuffle;
                                        pb.repeat = repeat;
                                        cx.notify();
                                    }
                                });
                                notify_shell = view.popover == ActivePopover::Queue
                                    || matches!(
                                        view.route,
                                        Route::Home
                                            | Route::Albums
                                            | Route::NowPlaying
                                            | Route::Settings
                                    );
                            }
                            CoreEvent::UserStateUpdated(us) => {
                                if view
                                    .profile_rename_id
                                    .is_some_and(|id| !us.profiles.iter().any(|p| p.id == id))
                                {
                                    view.profile_rename_id = None;
                                }
                                if view
                                    .profile_delete_confirm_id
                                    .is_some_and(|id| !us.profiles.iter().any(|p| p.id == id))
                                {
                                    view.profile_delete_confirm_id = None;
                                }
                                view.history_arc = Arc::from(us.history.as_slice());
                                view.user_state = us;
                            }
                            CoreEvent::AlbumDetailLoaded(detail) => {
                                view.album_detail = Some(detail);
                            }
                            CoreEvent::ArtistDetailLoaded(detail) => {
                                view.artist_detail = Some(detail);
                            }
                            CoreEvent::FolderLoaded { current, entries } => {
                                view.folder_current = current;
                                view.folder_entries_arc = Arc::from(entries);
                            }
                            CoreEvent::SearchResultsLoaded(results) => {
                                view.search_results = results;
                            }
                            CoreEvent::ScanProgress {
                                scanning,
                                scanned_files,
                                total_files,
                            } => {
                                view.scanning = scanning;
                                view.scanned_files = scanned_files;
                                view.scan_total = total_files;
                                view.status_entity.update(cx, |st, cx| {
                                    st.scanning = scanning;
                                    st.scanned_files = scanned_files;
                                    st.scan_total = total_files;
                                    cx.notify();
                                });
                                notify_shell = view.route == Route::Settings;
                            }
                            CoreEvent::AnalysisProgress {
                                analyzing,
                                analyzed,
                                total,
                            } => {
                                view.analyzing = analyzing;
                                view.analyzed_files = analyzed;
                                view.analysis_total = total;
                                view.status_entity.update(cx, |st, cx| {
                                    st.analyzing = analyzing;
                                    st.analyzed_files = analyzed;
                                    st.analysis_total = total;
                                    cx.notify();
                                });
                                notify_shell = view.route == Route::Settings;
                            }
                            CoreEvent::BackupCompleted(info) => {
                                view.last_backup = Some(info);
                                notify_shell = view.route == Route::Settings;
                            }
                            CoreEvent::RestoreCompleted(path) => {
                                view.last_restore = Some(path);
                                view.restore_confirm_path = None;
                                view.last_error = None;
                                notify_shell = true;
                            }
                            CoreEvent::CleanupReportLoaded(rep) => {
                                view.cleanup_report = Some(rep);
                                notify_shell = view.route == Route::Settings;
                            }
                            CoreEvent::AlbumIdentified { candidates, .. } => {
                                view.album_id_candidates = candidates;
                                notify_shell = true;
                            }
                            CoreEvent::ShortcutsUpdated(bindings) => {
                                view.shortcuts = bindings;
                                notify_shell = view.route == Route::Settings;
                            }
                            CoreEvent::UiPrefsUpdated(prefs) => {
                                let mut changed = false;
                                if view.theme_mode != prefs.theme_mode {
                                    apply_kit_theme(prefs.theme_mode, window, cx);
                                    view.apply_theme_to_entities(prefs.theme_mode, cx);
                                    changed = true;
                                }
                                if view.sidebar_override != prefs.sidebar_collapsed {
                                    view.sidebar_override = prefs.sidebar_collapsed;
                                    view.now_playing_entity.update(cx, |np, cx| {
                                        np.sidebar_override = prefs.sidebar_collapsed;
                                        cx.notify();
                                    });
                                    changed = true;
                                }
                                notify_shell = changed;
                            }
                            CoreEvent::Error(err) => view.last_error = Some(err),
                        }
                        if notify_shell {
                            cx.notify();
                        }
                        })
                        .is_ok()
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        });

        Self {
            core,
            route: Route::Home,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            sidebar_override,
            theme_mode,
            playback: PlaybackState::default(),
            devices: Vec::new(),
            zones: ZonesSnapshot::default(),
            network_settings: NetworkSettings::default(),
            server_status: ServerStatus::default(),
            device_filter: DeviceBackendFilter::All,
            library: LibrarySnapshot::default(),
            track_paths_arc: Arc::from([]),
            genres_arc: Arc::from([]),
            composers_arc: Arc::from([]),
            works_arc: Arc::from([]),
            history_arc: Arc::from([]),
            folder_entries_arc: Arc::from([]),
            tagged_tracks_arc: Arc::from([]),
            queue: QueueSnapshot::default(),
            user_state: UserStateSnapshot::default(),
            dsp_config: DspConfig::default(),
            dsp_presets: Vec::new(),
            dsp_selected_stage: DspStageKind::ParametricEq,
            dsp_selected_band: 0,
            dsp_dragging_band: None,
            opra_search_input,
            opra_results: Vec::new(),
            opra_total: 0,
            opra_syncing: false,
            graph: GraphStateSnapshot::default(),
            focus_open: false,
            focus_query: FocusQuery::default(),
            focus_result: None,
            focus_albums_arc: Arc::from([]),
            focus_tracks_arc: Arc::from([]),
            focus_paths_arc: Arc::from([]),
            work_detail: None,
            selected_tag_id: None,
            tagged_albums: Vec::new(),
            new_tag_input,
            radio_search_input,
            radio_directory: Vec::new(),
            album_detail: None,
            artist_detail: None,
            folder_current: None,
            search_input,
            search_results: SearchResults::default(),
            scanning: false,
            scanned_files: 0,
            scan_total: 0,
            analyzing: false,
            analyzed_files: 0,
            analysis_total: 0,
            sleep_idx: 0,
            popover: ActivePopover::None,
            last_error: None,
            shortcuts: default_shortcuts(),
            rebinding_action: None,
            last_backup: None,
            last_restore: None,
            restore_confirm_path: None,
            cleanup_report: None,
            cleanup_confirm_pending: false,
            profile_new_input,
            profile_rename_input,
            profile_rename_id: None,
            profile_delete_confirm_id: None,
            album_id_candidates: Vec::new(),
            editing_track_id: None,
            tag_title_input,
            tag_artist_input,
            tag_album_input,
            tag_year_input,
            tag_genre_input,
            playbar_entity,
            status_entity,
            dsp_badge_entity,
            now_playing_entity,
            volume_entity,
            focus_handle,
            albums_scroll,
            artists_scroll,
            tracks_scroll,
            compositions_scroll,
            composers_scroll,
            genres_scroll,
            folders_scroll,
            playlists_scroll,
            history_scroll,
            queue_upcoming_scroll,
            opra_scroll,
            album_detail_scroll,
            media_controls,
            _event_task: event_task,
            _appearance_sub: appearance_sub,
            _search_sub: search_sub,
            _opra_sub: opra_sub,
            _radio_sub: radio_sub,
            _tag_sub: tag_sub,
            _profile_new_sub: profile_new_sub,
            _profile_rename_sub: profile_rename_sub,
            _search_debounce: None,
            _opra_debounce: None,
        }
    }

    fn toggle_popover(&mut self, target: ActivePopover, cx: &mut Context<Self>) {
        self.popover = if self.popover == target {
            ActivePopover::None
        } else {
            target
        };
        if self.popover != ActivePopover::Volume {
            self.volume_entity.update(cx, |vp, _| {
                if let Some(v) = vp.pending_vol.take() {
                    let _ = vp.cmd_tx.send(CoreCommand::SetVolume(v));
                }
                vp.dragging = false;
            });
        } else {
            let snap = self.playback.clone();
            self.volume_entity.update(cx, |vp, cx| {
                vp.playback = snap;
                cx.notify();
            });
        }
        let q_open = self.popover == ActivePopover::Queue;
        let v_open = self.popover == ActivePopover::Volume;
        self.playbar_entity.update(cx, |pb, cx| {
            pb.queue_open = q_open;
            pb.vol_open = v_open;
            cx.notify();
        });
        cx.notify();
    }

    fn load_route_data(&mut self, route: Route) {
        self.editing_track_id = None;
        self.album_id_candidates.clear();
        match route {
            Route::Folders => self.send_cmd(CoreCommand::LoadFolder(self.folder_current.clone())),
            Route::AlbumDetail(id) => {
                if self.album_detail.as_ref().is_some_and(|d| d.summary.id != id) {
                    self.album_detail = None;
                    self.album_detail_scroll.set_offset(point(px(0.), px(0.)));
                }
                self.send_cmd(CoreCommand::LoadAlbumDetail {
                    album_id: id,
                    version_id: None,
                });
            }
            Route::ArtistDetail(id) => {
                if self.artist_detail.as_ref().is_some_and(|d| d.summary.id != id) {
                    self.artist_detail = None;
                }
                self.send_cmd(CoreCommand::LoadArtistDetail(id));
            }
            Route::CompositionDetail(id) => {
                if self.work_detail.as_ref().is_some_and(|d| d.summary.id != id) {
                    self.work_detail = None;
                }
                self.send_cmd(CoreCommand::LoadWorkDetail(id));
            }
            _ => {}
        }
    }

    fn navigate(&mut self, next: Route, cx: &mut Context<Self>) {
        if next == self.route {
            return;
        }
        if next == Route::DisplayMode && self.popover != ActivePopover::None {
            self.toggle_popover(ActivePopover::None, cx);
        }
        if next != Route::Settings {
            self.cleanup_confirm_pending = false;
            self.restore_confirm_path = None;
            self.profile_rename_id = None;
            self.profile_delete_confirm_id = None;
        }
        if matches!(next, Route::AlbumDetail(_)) {
            self.album_detail_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.back_stack.push(self.route);
        self.forward_stack.clear();
        self.route = next;
        let pos_secs = self.playback.position_secs;
        self.now_playing_entity.update(cx, |np, cx| {
            let dm = next == Route::DisplayMode;
            let mut changed = false;
            if np.display_mode != dm {
                np.display_mode = dm;
                changed = true;
            }
            if next == Route::NowPlaying {
                np.playback.position_secs = pos_secs;
                np.reset_lyrics_scroll_tracking();
                changed = true;
            }
            if changed {
                cx.notify();
            }
        });
        self.load_route_data(next);
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.back_stack.pop() {
            if prev == Route::DisplayMode && self.popover != ActivePopover::None {
                self.toggle_popover(ActivePopover::None, cx);
            }
            if prev != Route::Settings {
                self.cleanup_confirm_pending = false;
                self.restore_confirm_path = None;
                self.profile_rename_id = None;
                self.profile_delete_confirm_id = None;
            }
            self.forward_stack.push(self.route);
            self.route = prev;
            let pos_secs = self.playback.position_secs;
            self.now_playing_entity.update(cx, |np, cx| {
                let dm = prev == Route::DisplayMode;
                let mut changed = false;
                if np.display_mode != dm {
                    np.display_mode = dm;
                    changed = true;
                }
                if prev == Route::NowPlaying {
                    np.playback.position_secs = pos_secs;
                    np.reset_lyrics_scroll_tracking();
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            });
            self.load_route_data(prev);
            cx.notify();
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.forward_stack.pop() {
            if next == Route::DisplayMode && self.popover != ActivePopover::None {
                self.toggle_popover(ActivePopover::None, cx);
            }
            if next != Route::Settings {
                self.cleanup_confirm_pending = false;
                self.restore_confirm_path = None;
                self.profile_rename_id = None;
                self.profile_delete_confirm_id = None;
            }
            self.back_stack.push(self.route);
            self.route = next;
            let pos_secs = self.playback.position_secs;
            self.now_playing_entity.update(cx, |np, cx| {
                let dm = next == Route::DisplayMode;
                let mut changed = false;
                if np.display_mode != dm {
                    np.display_mode = dm;
                    changed = true;
                }
                if next == Route::NowPlaying {
                    np.playback.position_secs = pos_secs;
                    np.reset_lyrics_scroll_tracking();
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            });
            self.load_route_data(next);
            cx.notify();
        }
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let has_mod = ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform;
        if ks.key.eq_ignore_ascii_case("escape") && !has_mod && !ks.modifiers.shift {
            if self.rebinding_action.take().is_some() {
                cx.notify();
            } else if self.popover != ActivePopover::None {
                self.toggle_popover(ActivePopover::None, cx);
            } else if self.route == Route::DisplayMode {
                self.go_back(cx);
            } else if self.editing_track_id.take().is_some() {
                cx.notify();
            } else if self.profile_rename_id.take().is_some()
                || self.profile_delete_confirm_id.take().is_some()
            {
                cx.notify();
            } else if self.cleanup_confirm_pending || self.restore_confirm_path.is_some() {
                self.cleanup_confirm_pending = false;
                self.restore_confirm_path = None;
                cx.notify();
            }
            self.focus_handle.focus(window, cx);
            return;
        }
        if let Some(act) = self.rebinding_action {
            let key_lower = ks.key.to_ascii_lowercase();
            if matches!(
                key_lower.as_str(),
                "shift" | "control" | "alt" | "super" | "meta"
            ) {
                return;
            }
            self.rebinding_action = None;
            let next_binding = KeyBinding::new(
                &ks.key,
                ks.modifiers.control,
                ks.modifiers.alt,
                ks.modifiers.shift,
                ks.modifiers.platform,
            );
            if let Some(conflict) = self.shortcuts.iter().find(|s| {
                s.action != act
                    && s.binding.key.eq_ignore_ascii_case(&next_binding.key)
                    && s.binding.ctrl == next_binding.ctrl
                    && s.binding.alt == next_binding.alt
                    && s.binding.shift == next_binding.shift
                    && s.binding.meta == next_binding.meta
            }) {
                self.last_error = Some(format!(
                    "Shortcut '{}' is already assigned to {}",
                    next_binding.display_label(),
                    conflict.action.label()
                ));
                cx.notify();
                return;
            }
            if let Some(slot) = self.shortcuts.iter_mut().find(|s| s.action == act) {
                slot.binding = next_binding;
            }
            if self
                .last_error
                .as_deref()
                .is_some_and(|e| e.starts_with("Shortcut '"))
            {
                self.last_error = None;
            }
            self.send_cmd(CoreCommand::SetShortcuts(self.shortcuts.clone()));
            cx.notify();
            return;
        }
        let other_focused = window.focused(cx).is_some_and(|h| h != self.focus_handle);
        let Some(matched) = self
            .shortcuts
            .iter()
            .find(|s| {
                s.binding.key.eq_ignore_ascii_case(&ks.key)
                    && s.binding.ctrl == ks.modifiers.control
                    && s.binding.alt == ks.modifiers.alt
                    && s.binding.shift == ks.modifiers.shift
                    && s.binding.meta == ks.modifiers.platform
            })
            .map(|s| s.action)
        else {
            return;
        };
        if other_focused && matched != ShortcutAction::GlobalSearch {
            return;
        }
        match matched {
            ShortcutAction::PlayPause => self.send_cmd(CoreCommand::TogglePlayPause),
            ShortcutAction::NextTrack => self.send_cmd(CoreCommand::NextTrack),
            ShortcutAction::PrevTrack => self.send_cmd(CoreCommand::PrevTrack),
            ShortcutAction::GlobalSearch => {
                let inp = self.search_input.clone();
                inp.update(cx, |s, cx| s.focus(window, cx));
            }
            ShortcutAction::FilterView => {
                if matches!(self.route, Route::Albums | Route::Tracks) {
                    self.focus_open = !self.focus_open;
                    cx.notify();
                } else {
                    self.focus_open = true;
                    self.navigate(Route::Albums, cx);
                }
            }
            ShortcutAction::ToggleQueue => self.toggle_popover(ActivePopover::Queue, cx),
            ShortcutAction::ToggleNowPlaying => {
                if self.route == Route::NowPlaying {
                    if !self.back_stack.is_empty() {
                        self.go_back(cx);
                    } else {
                        self.navigate(Route::Home, cx);
                    }
                } else {
                    self.navigate(Route::NowPlaying, cx);
                }
            }
            ShortcutAction::NavBack => self.go_back(cx),
            ShortcutAction::NavForward => self.go_forward(cx),
            ShortcutAction::VolumeUp => {
                let v = (self.playback.volume + 0.05).min(1.0);
                self.send_cmd(CoreCommand::SetVolume(v));
            }
            ShortcutAction::VolumeDown => {
                let v = (self.playback.volume - 0.05).max(0.0);
                self.send_cmd(CoreCommand::SetVolume(v));
            }
            ShortcutAction::ToggleMute => self.send_cmd(CoreCommand::ToggleMute),
            ShortcutAction::ToggleSidebar => self.toggle_sidebar(window, cx),
            ShortcutAction::ToggleSignalPath => {
                self.toggle_popover(ActivePopover::SignalPath, cx);
            }
            ShortcutAction::OpenSettings => self.navigate(Route::Settings, cx),
        }
    }

    fn apply_theme_to_entities(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_mode = mode;
        self.playbar_entity.update(cx, |pb, cx| {
            pb.theme_mode = mode;
            cx.notify();
        });
        self.status_entity.update(cx, |st, cx| {
            st.theme_mode = mode;
            cx.notify();
        });
        self.dsp_badge_entity.update(cx, |b, cx| {
            b.theme_mode = mode;
            cx.notify();
        });
        self.now_playing_entity.update(cx, |np, cx| {
            np.theme_mode = mode;
            cx.notify();
        });
        self.volume_entity.update(cx, |vp, cx| {
            vp.theme_mode = mode;
            cx.notify();
        });
    }

    fn persist_ui_prefs(&self) {
        self.send_cmd(CoreCommand::SetUiPrefs(UiPrefs {
            theme_mode: self.theme_mode,
            sidebar_collapsed: self.sidebar_override,
        }));
    }

    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = LayoutMetrics::from_viewport(
            window.viewport_size(),
            self.sidebar_override,
        )
        .sidebar_collapsed;
        self.sidebar_override = Some(!current);
        let override_val = self.sidebar_override;
        self.now_playing_entity.update(cx, |np, cx| {
            np.sidebar_override = override_val;
            cx.notify();
        });
        self.persist_ui_prefs();
        cx.notify();
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if is_dark(self.theme_mode, window.appearance()) {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        apply_kit_theme(mode, window, cx);
        self.apply_theme_to_entities(mode, cx);
        self.persist_ui_prefs();
        cx.notify();
    }

    fn prompt_open_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open Audio Files".into()),
        });
        let cmd_tx = self.core.cmd_tx.clone();
        cx.spawn(async move |_, _| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = cmd_tx.send(CoreCommand::OpenFiles(paths));
            }
        })
        .detach();
    }

    fn prompt_add_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Select Music Folders".into()),
        });
        let cmd_tx = self.core.cmd_tx.clone();
        cx.spawn(async move |_, _| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if !paths.is_empty() {
                    let _ = cmd_tx.send(CoreCommand::AddWatchedFolders(paths));
                }
            }
        })
        .detach();
    }

    fn prompt_pick_ir(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select Convolution IR (.wav / .cfg / .zip)".into()),
        });
        let mut cfg = self.dsp_config.clone();
        let cmd_tx = self.core.cmd_tx.clone();
        cx.spawn(async move |_, _| {
            if let Ok(Ok(Some(mut paths))) = rx.await {
                if let Some(p) = paths.pop() {
                    cfg.enabled = true;
                    cfg.convolution.enabled = true;
                    cfg.convolution.ir_path = Some(p);
                    let _ = cmd_tx.send(CoreCommand::SetDspConfig(cfg));
                }
            }
        })
        .detach();
    }

    fn prompt_backup_to(&mut self, cx: &mut Context<Self>) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let suggested = format!("retrono-backup-{ts}.db");
        let data_dir = PathBuf::from(&self.server_status.data_dir);
        let backups_dir = data_dir.join("backups");
        let initial_dir = if !self.server_status.data_dir.is_empty() && backups_dir.is_dir() {
            backups_dir
        } else if !self.server_status.data_dir.is_empty() && data_dir.is_dir() {
            data_dir
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };
        let rx = cx.prompt_for_new_path(&initial_dir, Some(&suggested));
        let cmd_tx = self.core.cmd_tx.clone();
        cx.spawn(async move |_, _| {
            if let Ok(Ok(Some(mut path))) = rx.await {
                if path.extension().is_none() {
                    path.set_extension("db");
                }
                let _ = cmd_tx.send(CoreCommand::BackupDatabase(Some(path)));
            }
        })
        .detach();
    }

    fn prompt_restore_backup(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select Retrono Backup (.db)".into()),
        });
        let view = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(mut paths))) = rx.await {
                if let Some(path) = paths.pop() {
                    let _ = view.update(cx, |this, cx| {
                        this.restore_confirm_path = Some(path);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn send_cmd(&self, cmd: CoreCommand) {
        let _ = self.core.cmd_tx.send(cmd);
    }

    fn play_album_with_default_action(&self, paths: Arc<[PathBuf]>) {
        match self.user_state.play_actions.album {
            PlayAction::PlayNow => self.send_cmd(CoreCommand::PlayTracks {
                paths,
                start_index: 0,
            }),
            PlayAction::PlayNext => self.send_cmd(CoreCommand::QueuePlayNext(paths.to_vec())),
            PlayAction::AddToQueue => self.send_cmd(CoreCommand::QueueAddEnd(paths.to_vec())),
            PlayAction::Shuffle => {
                if self.queue.play_across_albums {
                    self.send_cmd(CoreCommand::PlayTracks {
                        paths,
                        start_index: 0,
                    });
                } else {
                    self.send_cmd(CoreCommand::PlayShuffled {
                        paths,
                        start_index: None,
                    });
                }
            }
        }
    }

    fn play_track_with_default_action(&self, paths: Arc<[PathBuf]>, start_index: usize) {
        match self.user_state.play_actions.track {
            PlayAction::PlayNow => self.send_cmd(CoreCommand::PlayTracks { paths, start_index }),
            PlayAction::PlayNext => {
                if let Some(p) = paths.get(start_index) {
                    self.send_cmd(CoreCommand::QueuePlayNext(vec![p.clone()]));
                }
            }
            PlayAction::AddToQueue => {
                if let Some(p) = paths.get(start_index) {
                    self.send_cmd(CoreCommand::QueueAddEnd(vec![p.clone()]));
                }
            }
            PlayAction::Shuffle => {
                if self.queue.play_across_albums {
                    self.send_cmd(CoreCommand::PlayTracks { paths, start_index });
                } else {
                    self.send_cmd(CoreCommand::PlayShuffled {
                        paths,
                        start_index: Some(start_index),
                    });
                }
            }
        }
    }

    fn render_focus_header(&self, layout: LayoutMetrics, palette: Palette, view: WeakEntity<Self>) -> AnyElement {
        let decades = self
            .focus_result
            .as_ref()
            .filter(|_| !self.focus_query.is_empty())
            .map(|r| r.decades.as_slice())
            .unwrap_or(&self.graph.facets.decades);
        let v_tog = view.clone();
        let v_fac = view.clone();
        let v_log = view.clone();
        let v_clr = view.clone();
        let v_bm = view.clone();
        let v_sp = view;
        render_focus_bar(
            self.focus_open,
            &self.focus_query,
            &self.graph.facets,
            decades,
            layout,
            palette,
            move |_, cx| {
                let _ = v_tog.update(cx, |this, cx| {
                    this.focus_open = !this.focus_open;
                    cx.notify();
                });
            },
            move |facet, _, cx| {
                let _ = v_fac.update(cx, |this, cx| {
                    this.focus_query.cycle_facet(facet);
                    if this.focus_query.is_empty() {
                        this.focus_result = None;
                        this.focus_albums_arc = Arc::from([]);
                        this.focus_tracks_arc = Arc::from([]);
                        this.focus_paths_arc = Arc::from([]);
                    } else {
                        this.send_cmd(CoreCommand::ApplyFocus(this.focus_query.clone()));
                    }
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = v_log.update(cx, |this, cx| {
                    this.focus_query.logic = match this.focus_query.logic {
                        FocusLogic::And => FocusLogic::Or,
                        FocusLogic::Or => FocusLogic::And,
                    };
                    if !this.focus_query.is_empty() {
                        this.send_cmd(CoreCommand::ApplyFocus(this.focus_query.clone()));
                    }
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = v_clr.update(cx, |this, cx| {
                    this.focus_query = FocusQuery::default();
                    this.focus_result = None;
                    this.focus_albums_arc = Arc::from([]);
                    this.focus_tracks_arc = Arc::from([]);
                    this.focus_paths_arc = Arc::from([]);
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = v_bm.update(cx, |this, _| {
                    let count = this.graph.bookmarks.len() + 1;
                    this.send_cmd(CoreCommand::SaveBookmark {
                        name: format!("Bookmark {count}"),
                        route: this.route,
                        focus: this.focus_query.clone(),
                    });
                });
            },
            move |_, cx| {
                let _ = v_sp.update(cx, |this, _| {
                    let count = this.graph.smart_playlists.len() + 1;
                    this.send_cmd(CoreCommand::SaveSmartPlaylist {
                        name: format!("Smart Playlist {count}"),
                        focus: this.focus_query.clone(),
                    });
                });
            },
        )
        .into_any_element()
    }

    fn render_content(&self, layout: LayoutMetrics, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        match self.route {
            Route::Home => {
                let v_add = view.clone();
                let v_scan = view.clone();
                let v_alb = view.clone();
                let v_mix = view;
                render_home(
                    &self.library,
                    &self.graph.daily_mixes,
                    layout,
                    palette,
                    move |_, cx| {
                        let _ = v_add.update(cx, |this, cx| this.prompt_add_folder(cx));
                    },
                    move |_, cx| {
                        let _ = v_scan.update(cx, |this, _| this.send_cmd(CoreCommand::RescanLibrary));
                    },
                    move |album_id, _, cx| {
                        let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                    },
                    move |mix_id, _, cx| {
                        let _ = v_mix.update(cx, |this, _| this.send_cmd(CoreCommand::PlayDailyMix(mix_id)));
                    },
                )
                .into_any_element()
            }
            Route::Albums => {
                let focus_el = self.render_focus_header(layout, palette, view.clone());
                let albums_src: Arc<[AlbumSummary]> = match self.focus_result.as_ref() {
                    Some(_) if !self.focus_query.is_empty() => self.focus_albums_arc.clone(),
                    _ => self.library.albums.clone(),
                };
                let v_alb = view.clone();
                let v_paa = view;
                let pad = layout.page_pad();
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(div().px(px(pad)).pt_4().child(focus_el))
                    .child(render_albums(
                        albums_src,
                        self.queue.play_across_albums,
                        &self.albums_scroll,
                        layout,
                        palette,
                        move |_, cx| {
                            let _ = v_paa.update(cx, |this, _| {
                                this.send_cmd(CoreCommand::TogglePlayAcrossAlbums);
                            });
                        },
                        move |album_id, _, cx| {
                            let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                        },
                    ))
                    .into_any_element()
            }
            Route::Tracks => {
                let focus_el = self.render_focus_header(layout, palette, view.clone());
                let (tracks_src, paths_src): (Arc<[TrackRow]>, Arc<[PathBuf]>) =
                    match self.focus_result.as_ref() {
                        Some(_) if !self.focus_query.is_empty() => (
                            self.focus_tracks_arc.clone(),
                            self.focus_paths_arc.clone(),
                        ),
                        _ => (self.library.tracks.clone(), self.track_paths_arc.clone()),
                    };
                let v_play = view;
                let pad = layout.page_pad();
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(div().px(px(pad)).pt_4().child(focus_el))
                    .child(render_tracks(
                        tracks_src,
                        paths_src,
                        &self.tracks_scroll,
                        layout,
                        palette,
                        move |paths, idx, _, cx| {
                            let _ = v_play.update(cx, |this, _| {
                                this.play_track_with_default_action(paths, idx);
                            });
                        },
                    ))
                    .into_any_element()
            }
            Route::Artists => {
                let v_art = view;
                render_artists(
                    self.library.artists.clone(),
                    &self.artists_scroll,
                    layout,
                    palette,
                    move |artist_id, _, cx| {
                        let _ = v_art.update(cx, |this, cx| this.navigate(Route::ArtistDetail(artist_id), cx));
                    },
                )
                .into_any_element()
            }
            Route::Composers => {
                let v_art = view;
                render_composers(
                    self.composers_arc.clone(),
                    &self.composers_scroll,
                    layout,
                    palette,
                    move |pid, _, cx| {
                        let _ = v_art.update(cx, |this, cx| this.navigate(Route::ArtistDetail(pid), cx));
                    },
                )
                .into_any_element()
            }
            Route::Compositions => {
                let v_wk = view;
                render_compositions(
                    self.works_arc.clone(),
                    &self.compositions_scroll,
                    layout,
                    palette,
                    move |wid, _, cx| {
                        let _ = v_wk.update(cx, |this, cx| this.navigate(Route::CompositionDetail(wid), cx));
                    },
                )
                .into_any_element()
            }
            Route::CompositionDetail(_) => {
                let Some(detail) = self.work_detail.as_ref() else {
                    return empty_state("Loading Composition...", "", palette).into_any_element();
                };
                let v_alb = view.clone();
                let v_play = view;
                render_work_detail(
                    detail,
                    layout,
                    palette,
                    move |aid, _, cx| {
                        let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(aid), cx));
                    },
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.play_track_with_default_action(paths, idx);
                        });
                    },
                )
                .into_any_element()
            }
            Route::Tags => {
                let v_cr = view.clone();
                let v_sel = view.clone();
                let v_del = view.clone();
                let v_alb = view.clone();
                let v_play = view;
                render_tags(
                    &self.graph.tags,
                    self.selected_tag_id,
                    &self.tagged_albums,
                    self.tagged_tracks_arc.clone(),
                    &self.new_tag_input,
                    layout,
                    palette,
                    move |window, cx| {
                        let _ = v_cr.update(cx, |this, cx| {
                            let name = this.new_tag_input.read(cx).value().trim().to_string();
                            if !name.is_empty() {
                                this.send_cmd(CoreCommand::CreateTag(name));
                                this.new_tag_input
                                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                            }
                        });
                    },
                    move |tid, _, cx| {
                        let _ = v_sel.update(cx, |this, _| this.send_cmd(CoreCommand::LoadTagItems(tid)));
                    },
                    move |tid, _, cx| {
                        let _ = v_del.update(cx, |this, _| this.send_cmd(CoreCommand::DeleteTag(tid)));
                    },
                    move |aid, _, cx| {
                        let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(aid), cx));
                    },
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.play_track_with_default_action(paths, idx);
                        });
                    },
                )
                .into_any_element()
            }
            Route::LiveRadio => {
                let v_srch = view.clone();
                let v_play = view.clone();
                let v_fav = view.clone();
                let v_add = view;
                render_live_radio(
                    &self.graph.radio_stations,
                    &self.radio_directory,
                    &self.radio_search_input,
                    layout,
                    palette,
                    move |_, cx| {
                        let _ = v_srch.update(cx, |this, cx| {
                            let q = this.radio_search_input.read(cx).value().to_string();
                            this.send_cmd(CoreCommand::SearchRadio(q));
                        });
                    },
                    move |st, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::PlayRadioStation(st));
                        });
                    },
                    move |id, _, cx| {
                        let _ = v_fav.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::ToggleRadioFavorite(id));
                        });
                    },
                    move |name, stream_url, _, cx| {
                        let _ = v_add.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::AddCustomRadio { name, stream_url });
                        });
                    },
                )
                .into_any_element()
            }
            Route::Genres => {
                let v_gn = view;
                render_genres(
                    self.genres_arc.clone(),
                    &self.genres_scroll,
                    layout,
                    palette,
                    move |genre, _, cx| {
                    let _ = v_gn.update(cx, |this, cx| {
                        this.focus_query = FocusQuery::default();
                        this.focus_query.cycle_facet(FocusFacet::Genre(genre));
                        this.focus_open = true;
                        this.send_cmd(CoreCommand::ApplyFocus(this.focus_query.clone()));
                        this.navigate(Route::Albums, cx);
                    });
                })
                .into_any_element()
            }
            Route::Folders => {
                let v_dir = view.clone();
                let v_file = view;
                render_folders(
                    self.folder_current.as_ref(),
                    self.folder_entries_arc.clone(),
                    &self.folders_scroll,
                    layout,
                    palette,
                    move |dir, _, cx| {
                        let _ = v_dir.update(cx, |this, _| this.send_cmd(CoreCommand::LoadFolder(dir)));
                    },
                    move |path, _, cx| {
                        let _ = v_file.update(cx, |this, _| {
                            this.play_track_with_default_action(Arc::from([path]), 0);
                        });
                    },
                )
                .into_any_element()
            }
            Route::Playlists => {
                let v_pl = view.clone();
                let v_sp = view.clone();
                let v_spd = view;
                render_playlists(
                    &self.user_state.playlists,
                    &self.graph.smart_playlists,
                    &self.playlists_scroll,
                    layout,
                    palette,
                    move |id, _, cx| {
                        let _ = v_pl.update(cx, |this, _| this.send_cmd(CoreCommand::PlayPlaylist(id)));
                    },
                    move |id, _, cx| {
                        let _ = v_sp.update(cx, |this, _| this.send_cmd(CoreCommand::PlaySmartPlaylist(id)));
                    },
                    move |id, _, cx| {
                        let _ = v_spd.update(cx, |this, _| this.send_cmd(CoreCommand::DeleteSmartPlaylist(id)));
                    },
                )
                .into_any_element()
            }
            Route::ListenLater => {
                let v_open = view.clone();
                let v_rm = view;
                render_listen_later(
                    &self.user_state.listen_later,
                    layout,
                    palette,
                    move |album_id, _, cx| {
                        let _ = v_open.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                    },
                    move |id, _, cx| {
                        let _ = v_rm.update(cx, |this, _| this.send_cmd(CoreCommand::RemoveListenLater(id)));
                    },
                )
                .into_any_element()
            }
            Route::History => {
                let v_play = view.clone();
                let v_clr = view;
                render_history(
                    self.history_arc.clone(),
                    &self.history_scroll,
                    layout,
                    palette,
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.play_track_with_default_action(paths, idx);
                        });
                    },
                    move |_, cx| {
                        let _ = v_clr.update(cx, |this, _| this.send_cmd(CoreCommand::ClearHistory));
                    },
                )
                .into_any_element()
            }
            Route::NowPlaying => self.now_playing_entity.clone().into_any_element(),
            Route::AlbumDetail(_) => {
                let Some(detail) = self.album_detail.as_ref() else {
                    return empty_state("Loading Album...", "", palette).into_any_element();
                };
                let v_play_def = view.clone();
                let v_play_now = view.clone();
                let v_play = view.clone();
                let v_next = view.clone();
                let v_add = view.clone();
                let v_ll = view.clone();
                let v_art = view.clone();
                let v_wk = view.clone();
                let v_tg = view.clone();
                let v_ver = view.clone();
                let v_prim = view.clone();
                let v_ident = view.clone();
                let v_apply_id = view.clone();
                let v_edit = view.clone();
                let v_save = view.clone();
                let v_top = view;
                render_album_detail(
                    detail,
                    &self.graph.tags,
                    &self.album_id_candidates,
                    TagEditorInputs {
                        editing_track_id: self.editing_track_id,
                        title: &self.tag_title_input,
                        artist: &self.tag_artist_input,
                        album: &self.tag_album_input,
                        year: &self.tag_year_input,
                        genre: &self.tag_genre_input,
                    },
                    &self.album_detail_scroll,
                    layout,
                    palette,
                    self.user_state.play_actions.album,
                    move |paths, _, cx| {
                        let _ = v_play_def.update(cx, |this, _| {
                            this.play_album_with_default_action(paths);
                        });
                    },
                    move |paths, _, cx| {
                        let _ = v_play_now.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::PlayTracks {
                                paths,
                                start_index: 0,
                            });
                        });
                    },
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.play_track_with_default_action(paths, idx);
                        });
                    },
                    move |paths, _, cx| {
                        let _ = v_next.update(cx, |this, _| this.send_cmd(CoreCommand::QueuePlayNext(paths)));
                    },
                    move |paths, _, cx| {
                        let _ = v_add.update(cx, |this, _| this.send_cmd(CoreCommand::QueueAddEnd(paths)));
                    },
                    move |album_id, _, cx| {
                        let _ = v_ll.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::AddListenLater {
                                entity_type: "album".into(),
                                entity_id: album_id,
                            });
                        });
                    },
                    move |album_id, _, cx| {
                        let _ = v_ident.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::IdentifyAlbum(album_id));
                        });
                    },
                    move |album_id, cand, _, cx| {
                        let _ = v_apply_id.update(cx, |this, cx| {
                            this.send_cmd(CoreCommand::ApplyAlbumIdentification {
                                album_id,
                                title: cand.title,
                                artist: cand.artist,
                                year: cand.year,
                                label: cand.label,
                            });
                            this.album_id_candidates.clear();
                            cx.notify();
                        });
                    },
                    move |seed, window, cx| {
                        let _ = v_edit.update(cx, |this, cx| {
                            if let Some((tid, edit)) = seed {
                                this.editing_track_id = Some(tid);
                                this.tag_title_input.update(cx, |s, cx| s.set_value(edit.title, window, cx));
                                this.tag_artist_input.update(cx, |s, cx| s.set_value(edit.artist, window, cx));
                                this.tag_album_input.update(cx, |s, cx| s.set_value(edit.album, window, cx));
                                this.tag_year_input.update(cx, |s, cx| {
                                    s.set_value(edit.year.map(|y| y.to_string()).unwrap_or_default(), window, cx)
                                });
                                this.tag_genre_input.update(cx, |s, cx| {
                                    s.set_value(edit.genre.unwrap_or_default(), window, cx)
                                });
                            } else {
                                this.editing_track_id = None;
                            }
                            cx.notify();
                        });
                    },
                    move |track_id, path, album_artist, label, _, cx| {
                        let _ = v_save.update(cx, |this, cx| {
                            let title = this.tag_title_input.read(cx).value().to_string();
                            let artist = this.tag_artist_input.read(cx).value().to_string();
                            let album = this.tag_album_input.read(cx).value().to_string();
                            let year = this.tag_year_input.read(cx).value().trim().parse::<i32>().ok();
                            let genre_raw = this.tag_genre_input.read(cx).value().to_string();
                            let genre = if genre_raw.trim().is_empty() {
                                None
                            } else {
                                Some(genre_raw)
                            };
                            this.send_cmd(CoreCommand::SaveTrackTags(TrackTagEdit {
                                track_id,
                                path,
                                title,
                                artist,
                                album_artist,
                                album,
                                genre,
                                year,
                                track_no: None,
                                disc_no: None,
                                composer: None,
                                label: if label.trim().is_empty() { None } else { Some(label) },
                                write_to_file: true,
                            }));
                            this.editing_track_id = None;
                            cx.notify();
                        });
                    },
                    move |aid, _, cx| {
                        let _ = v_art.update(cx, |this, cx| this.navigate(Route::ArtistDetail(aid), cx));
                    },
                    move |wid, _, cx| {
                        let _ = v_wk.update(cx, |this, cx| this.navigate(Route::CompositionDetail(wid), cx));
                    },
                    move |aid, tid, _, cx| {
                        let _ = v_tg.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::ToggleEntityTag {
                                entity_type: "album".into(),
                                entity_id: aid,
                                tag_id: tid,
                            });
                        });
                    },
                    move |album_id, ver_id, _, cx| {
                        let _ = v_ver.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::LoadAlbumDetail {
                                album_id,
                                version_id: Some(ver_id),
                            });
                        });
                    },
                    move |album_id, ver_id, _, cx| {
                        let _ = v_prim.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SetPrimaryVersion {
                                album_id,
                                version_id: ver_id,
                            });
                        });
                    },
                    move |_, cx| {
                        let _ = v_top.update(cx, |this, cx| {
                            this.album_detail_scroll.set_offset(point(px(0.), px(0.)));
                            cx.notify();
                        });
                    },
                )
                .into_any_element()
            }
            Route::ArtistDetail(_) => {
                let Some(detail) = self.artist_detail.as_ref() else {
                    return empty_state("Loading Artist...", "", palette).into_any_element();
                };
                let v_alb = view.clone();
                let v_wk = view.clone();
                let v_play = view;
                render_artist_detail(
                    detail,
                    layout,
                    palette,
                    move |album_id, _, cx| {
                        let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                    },
                    move |wid, _, cx| {
                        let _ = v_wk.update(cx, |this, cx| this.navigate(Route::CompositionDetail(wid), cx));
                    },
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.play_track_with_default_action(paths, idx);
                        });
                    },
                )
                .into_any_element()
            }
            Route::Search => {
                let v_alb = view.clone();
                let v_art = view.clone();
                let v_play = view;
                render_search_results(
                    &self.search_results,
                    layout,
                    palette,
                    move |album_id, _, cx| {
                        let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                    },
                    move |artist_id, _, cx| {
                        let _ = v_art.update(cx, |this, cx| this.navigate(Route::ArtistDetail(artist_id), cx));
                    },
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.play_track_with_default_action(paths, idx);
                        });
                    },
                )
                .into_any_element()
            }
            Route::Settings => {
                let v_add = view.clone();
                let v_rm = view.clone();
                let v_scan = view.clone();
                let v_ana = view.clone();
                let v_lvl = view.clone();
                let v_xf = view.clone();
                let v_pa = view.clone();
                let v_paa = view.clone();
                let v_lr = view.clone();
                let v_shuf = view.clone();
                let v_rep = view.clone();
                let v_meta = view.clone();
                let v_net = view.clone();
                let v_net_ref = view.clone();
                let v_bkp = view.clone();
                let v_bkp_to = view.clone();
                let v_rst_pick = view.clone();
                let v_rst_latest = view.clone();
                let v_rst_confirm = view.clone();
                let v_rst_cancel = view.clone();
                let v_cln_p = view.clone();
                let v_cln_req = view.clone();
                let v_cln_cancel = view.clone();
                let v_cln_r = view.clone();
                let v_rebind = view.clone();
                let v_reset_kb = view.clone();
                let v_sw = view.clone();
                let v_cp = view.clone();
                let v_ren_start = view.clone();
                let v_ren_ok = view.clone();
                let v_ren_cancel = view.clone();
                let v_del_req = view.clone();
                let v_del_ok = view.clone();
                let v_del_cancel = view;
                render_settings(
                    &self.library.roots,
                    self.scanning,
                    self.scanned_files,
                    self.scan_total,
                    self.analyzing,
                    self.analyzed_files,
                    self.analysis_total,
                    &self.queue.volume_leveling,
                    self.queue.crossfade_secs,
                    self.queue.shuffle,
                    self.queue.play_across_albums,
                    self.graph.local_radio_enabled,
                    self.queue.repeat,
                    &self.graph.metadata_settings,
                    &self.network_settings,
                    &self.server_status,
                    self.zones.discovered_endpoints.len(),
                    self.last_backup.as_ref(),
                    self.last_restore.as_deref(),
                    self.restore_confirm_path.as_deref(),
                    self.cleanup_report.as_ref(),
                    self.cleanup_confirm_pending,
                    &self.shortcuts,
                    self.rebinding_action,
                    &self.user_state,
                    &self.profile_new_input,
                    &self.profile_rename_input,
                    self.profile_rename_id,
                    self.profile_delete_confirm_id,
                    layout,
                    palette,
                    move |_, cx| {
                        let _ = v_add.update(cx, |this, cx| this.prompt_add_folder(cx));
                    },
                    move |id, _, cx| {
                        let _ = v_rm.update(cx, |this, _| this.send_cmd(CoreCommand::RemoveWatchedFolder(id)));
                    },
                    move |_, cx| {
                        let _ = v_scan.update(cx, |this, _| this.send_cmd(CoreCommand::RescanLibrary));
                    },
                    move |_, cx| {
                        let _ = v_ana.update(cx, |this, _| this.send_cmd(CoreCommand::AnalyzeLibrary));
                    },
                    move |mode, _, cx| {
                        let _ = v_lvl.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SetVolumeLeveling(VolumeLevelingConfig {
                                mode,
                                ..this.queue.volume_leveling.clone()
                            }));
                        });
                    },
                    move |secs, _, cx| {
                        let _ = v_xf.update(cx, |this, _| this.send_cmd(CoreCommand::SetCrossfadeSecs(secs)));
                    },
                    move |act, _, cx| {
                        let _ = v_pa.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SetPlayActions(PlayActionPrefs {
                                album: act,
                                track: act,
                                artist: act,
                            }));
                        });
                    },
                    move |_, cx| {
                        let _ = v_paa.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::TogglePlayAcrossAlbums);
                        });
                    },
                    move |_, cx| {
                        let _ = v_lr.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::ToggleLocalRadio);
                        });
                    },
                    move |_, cx| {
                        let _ = v_shuf.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::ToggleShuffle);
                        });
                    },
                    move |_, cx| {
                        let _ = v_rep.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::CycleRepeat);
                        });
                    },
                    move |settings, _, cx| {
                        let _ = v_meta.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SetMetadataSettings(settings));
                        });
                    },
                    move |settings, _, cx| {
                        let _ = v_net.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SetNetworkSettings(settings));
                        });
                    },
                    move |_, cx| {
                        let _ = v_net_ref.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::RefreshNetworkEndpoints);
                        });
                    },
                    move |_, cx| {
                        let _ = v_bkp.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::BackupDatabase(None));
                        });
                    },
                    move |_, cx| {
                        let _ = v_bkp_to.update(cx, |this, cx| {
                            this.prompt_backup_to(cx);
                        });
                    },
                    move |_, cx| {
                        let _ = v_rst_pick.update(cx, |this, cx| {
                            this.prompt_restore_backup(cx);
                        });
                    },
                    move |_, cx| {
                        let _ = v_rst_latest.update(cx, |this, cx| {
                            this.restore_confirm_path = this.last_backup.as_ref().map(|b| b.path.clone());
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_rst_confirm.update(cx, |this, cx| {
                            if let Some(path) = this.restore_confirm_path.take() {
                                this.send_cmd(CoreCommand::RestoreDatabase(path));
                                cx.notify();
                            }
                        });
                    },
                    move |_, cx| {
                        let _ = v_rst_cancel.update(cx, |this, cx| {
                            this.restore_confirm_path = None;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_cln_p.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::PreviewLibraryCleanup);
                        });
                    },
                    move |_, cx| {
                        let _ = v_cln_req.update(cx, |this, cx| {
                            this.cleanup_confirm_pending = true;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_cln_cancel.update(cx, |this, cx| {
                            this.cleanup_confirm_pending = false;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_cln_r.update(cx, |this, cx| {
                            this.cleanup_confirm_pending = false;
                            this.send_cmd(CoreCommand::ExecuteLibraryCleanup);
                            cx.notify();
                        });
                    },
                    move |act, window, cx| {
                        let _ = v_rebind.update(cx, |this, cx| {
                            this.rebinding_action = if this.rebinding_action == Some(act) {
                                None
                            } else {
                                this.focus_handle.focus(window, cx);
                                Some(act)
                            };
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_reset_kb.update(cx, |this, cx| {
                            this.rebinding_action = None;
                            this.send_cmd(CoreCommand::ResetShortcuts);
                            cx.notify();
                        });
                    },
                    move |id, _, cx| {
                        let _ = v_sw.update(cx, |this, cx| {
                            this.profile_rename_id = None;
                            this.profile_delete_confirm_id = None;
                            this.send_cmd(CoreCommand::SwitchProfile(id));
                            cx.notify();
                        });
                    },
                    move |window, cx| {
                        let _ = v_cp.update(cx, |this, cx| {
                            let typed = this
                                .profile_new_input
                                .read(cx)
                                .value()
                                .trim()
                                .to_string();
                            let name = if typed.is_empty() {
                                next_default_profile_name(&this.user_state.profiles)
                            } else {
                                this.profile_new_input
                                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                                typed
                            };
                            this.send_cmd(CoreCommand::CreateProfile(name));
                        });
                    },
                    move |id, current_name, window, cx| {
                        let _ = v_ren_start.update(cx, |this, cx| {
                            this.profile_rename_id = Some(id);
                            this.profile_delete_confirm_id = None;
                            this.profile_rename_input.update(cx, |s, cx| {
                                s.set_value(current_name, window, cx);
                                s.focus(window, cx);
                            });
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_ren_ok.update(cx, |this, cx| {
                            if let Some(id) = this.profile_rename_id {
                                let name = this
                                    .profile_rename_input
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                if !name.is_empty() {
                                    this.send_cmd(CoreCommand::RenameProfile { id, name });
                                    this.profile_rename_id = None;
                                    cx.notify();
                                }
                            }
                        });
                    },
                    move |_, cx| {
                        let _ = v_ren_cancel.update(cx, |this, cx| {
                            this.profile_rename_id = None;
                            cx.notify();
                        });
                    },
                    move |id, _, cx| {
                        let _ = v_del_req.update(cx, |this, cx| {
                            this.profile_delete_confirm_id = Some(id);
                            this.profile_rename_id = None;
                            cx.notify();
                        });
                    },
                    move |id, _, cx| {
                        let _ = v_del_ok.update(cx, |this, cx| {
                            this.profile_delete_confirm_id = None;
                            this.send_cmd(CoreCommand::DeleteProfile(id));
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_del_cancel.update(cx, |this, cx| {
                            this.profile_delete_confirm_id = None;
                            cx.notify();
                        });
                    },
                )
                .into_any_element()
            }
            Route::Dsp => {
                let v_upd = view.clone();
                let v_stage = view.clone();
                let v_band = view.clone();
                let v_drag = view.clone();
                let v_save = view.clone();
                let v_pr = view.clone();
                let v_sync = view.clone();
                let v_opra = view.clone();
                let v_ir = view;
                let preset_count = self.dsp_presets.len();
                render_dsp(
                    &self.dsp_config,
                    &self.dsp_presets,
                    &self.playback.signal_path,
                    Some(self.dsp_badge_entity.clone().into_any_element()),
                    self.dsp_selected_stage,
                    self.dsp_selected_band,
                    self.dsp_dragging_band,
                    &self.opra_search_input,
                    &self.opra_results,
                    &self.opra_scroll,
                    self.opra_total,
                    self.opra_syncing,
                    layout,
                    palette,
                    move |cfg, _, cx| {
                        let _ = v_upd.update(cx, |this, cx| {
                            this.dsp_config = cfg.clone();
                            this.send_cmd(CoreCommand::SetDspConfig(cfg));
                            cx.notify();
                        });
                    },
                    move |st, _, cx| {
                        let _ = v_stage.update(cx, |this, cx| {
                            this.dsp_selected_stage = st;
                            cx.notify();
                        });
                    },
                    move |idx, _, cx| {
                        let _ = v_band.update(cx, |this, cx| {
                            this.dsp_selected_band = idx;
                            cx.notify();
                        });
                    },
                    move |idx, _, cx| {
                        let _ = v_drag.update(cx, |this, cx| {
                            if this.dsp_dragging_band != idx {
                                this.dsp_dragging_band = idx;
                                cx.notify();
                            }
                        });
                    },
                    move |_, cx| {
                        let _ = v_save.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SaveDspPreset {
                                name: format!("Preset {}", preset_count + 1),
                                config: this.dsp_config.clone(),
                            });
                        });
                    },
                    move |cfg, _, cx| {
                        let _ = v_pr.update(cx, |this, cx| {
                            this.dsp_config = cfg.clone();
                            this.send_cmd(CoreCommand::SetDspConfig(cfg));
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_sync.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SyncOpraCatalog);
                        });
                    },
                    move |id, _, cx| {
                        let _ = v_opra.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::ApplyOpraProfile(id));
                        });
                    },
                    move |_, cx| {
                        let _ = v_ir.update(cx, |this, cx| this.prompt_pick_ir(cx));
                    },
                )
                .into_any_element()
            }
            other => empty_state(
                other.label(),
                "Planned for an upcoming milestone (M5–M6).",
                palette,
            )
            .into_any_element(),
        }
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.focused(cx).is_none() {
            window.focus(&self.focus_handle, cx);
        }
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let layout = LayoutMetrics::from_viewport(window.viewport_size(), self.sidebar_override);
        let view = cx.entity().downgrade();

        if self.route == Route::DisplayMode {
            let v_keys = view;
            return div()
                .flex()
                .flex_col()
                .size_full()
                .bg(palette.bg_base)
                .track_focus(&self.focus_handle)
                .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                    let _ = v_keys.update(cx, |this, cx| this.handle_key_down(ev, window, cx));
                })
                .child(TitleBar::new().bg(palette.bg_base))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(self.now_playing_entity.clone()),
                )
                .into_any_element();
        }

        let theme_icon = if is_dark(self.theme_mode, window.appearance()) {
            IconName::Sun
        } else {
            IconName::Moon
        };
        let view_sidebar = view.clone();
        let view_back = view.clone();
        let view_fwd = view.clone();
        let view_collapse = view.clone();
        let view_theme = view.clone();
        let view_open = view.clone();
        let view_sp_close = view.clone();
        let view_dev_close = view.clone();
        let view_backdrop_close = view.clone();
        let view_dev_sel = view.clone();
        let view_dev_filter = view.clone();
        let view_asio_panel = view.clone();
        let view_zone_sel = view.clone();
        let view_zone_grp = view.clone();
        let view_zone_ungrp = view.clone();
        let view_zone_xfer = view.clone();
        let view_q_jump = view.clone();
        let view_q_rm = view.clone();
        let view_q_mv = view.clone();
        let view_q_clr = view.clone();
        let view_q_shuf = view.clone();
        let view_q_rep = view.clone();
        let view_q_paa = view.clone();
        let view_q_lr = view.clone();
        let view_q_sleep = view.clone();
        let view_q_save = view.clone();
        let view_bm_btn = view.clone();
        let view_bm_open = view.clone();
        let view_bm_del = view.clone();
        let view_bm_close = view.clone();
        let view_profile = view.clone();
        let view_q_close = view;

        let can_back = !self.back_stack.is_empty();
        let can_fwd = !self.forward_stack.is_empty();
        let main_content = self.render_content(layout, palette, cx);
        let active_profile_name = self
            .user_state
            .profiles
            .iter()
            .find(|p| p.id == self.user_state.active_profile_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Default".into());
        let pl_count = self.user_state.playlists.len();

        let popover_card = match self.popover {
            ActivePopover::None => None,
            ActivePopover::SignalPath => {
                let (pop_w, pop_h) = layout.popover_size(360.0, 460.0);
                Some(
                    render_signal_path_popover(
                        &self.playback.signal_path,
                        pop_w,
                        pop_h,
                        palette,
                        move |_, cx| {
                            let _ = view_sp_close.update(cx, |this, cx| {
                                this.toggle_popover(ActivePopover::None, cx);
                            });
                        },
                    )
                    .into_any_element(),
                )
            }
            ActivePopover::Devices => {
                let (pop_w, pop_h) = layout.popover_size(380.0, 520.0);
                Some(
                    render_device_picker(
                        &self.devices,
                        &self.zones,
                        &self.playback.output_config,
                        self.playback.active_device.as_deref(),
                        self.playback.signal_path.stages.last().map(|s| s.detail.as_str()),
                        self.device_filter,
                        pop_w,
                        pop_h,
                        palette,
                        move |filter, _, cx| {
                            let _ = view_dev_filter.update(cx, |this, cx| {
                                this.device_filter = filter;
                                cx.notify();
                            });
                        },
                        move |cfg, _, cx| {
                            let _ = view_dev_sel.update(cx, |this, cx| {
                                this.playback.output_config = cfg.clone();
                                this.send_cmd(CoreCommand::SelectDevice(cfg));
                                cx.notify();
                            });
                        },
                        move |dev_id, _, cx| {
                            let _ = view_asio_panel.update(cx, |this, _| {
                                this.send_cmd(CoreCommand::OpenAsioControlPanel(dev_id));
                            });
                        },
                        move |zone_id, _, cx| {
                            let _ = view_zone_sel.update(cx, |this, _| {
                                this.send_cmd(CoreCommand::SelectZone(zone_id));
                            });
                        },
                        move |master_id, member_id, _, cx| {
                            let _ = view_zone_grp.update(cx, |this, _| {
                                let mut members = vec![member_id];
                                if let Some(gid) = this
                                    .zones
                                    .zones
                                    .iter()
                                    .find(|z| z.id == master_id)
                                    .and_then(|z| z.group_id.as_ref())
                                {
                                    for z in &this.zones.zones {
                                        if z.group_id.as_ref() == Some(gid)
                                            && z.id != master_id
                                            && !members.contains(&z.id)
                                        {
                                            members.push(z.id.clone());
                                        }
                                    }
                                }
                                this.send_cmd(CoreCommand::GroupZones {
                                    master_id,
                                    member_ids: members,
                                });
                            });
                        },
                        move |zone_id, _, cx| {
                            let _ = view_zone_ungrp.update(cx, |this, _| {
                                this.send_cmd(CoreCommand::UngroupZone(zone_id));
                            });
                        },
                        move |from_zone_id, to_zone_id, _, cx| {
                            let _ = view_zone_xfer.update(cx, |this, _| {
                                this.send_cmd(CoreCommand::TransferZone {
                                    from_zone_id,
                                    to_zone_id,
                                });
                            });
                        },
                        move |_, cx| {
                            let _ = view_dev_close.update(cx, |this, cx| {
                                this.toggle_popover(ActivePopover::None, cx);
                            });
                        },
                    )
                    .into_any_element(),
                )
            }
            ActivePopover::Queue => {
                let (pop_w, pop_h) = layout.popover_size(380.0, 520.0);
                Some(
                    render_queue_panel(
                        &self.queue,
                        &self.queue_upcoming_scroll,
                        self.graph.local_radio_enabled,
                        pop_w,
                        pop_h,
                        palette,
                    move |idx, _, cx| {
                        let _ = view_q_jump.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::QueueJumpTo(idx));
                        });
                    },
                    move |idx, _, cx| {
                        let _ = view_q_rm.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::QueueRemove(idx));
                        });
                    },
                    move |from, to, _, cx| {
                        let _ = view_q_mv.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::QueueMove { from, to });
                        });
                    },
                    move |_, cx| {
                        let _ = view_q_clr.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::QueueClear);
                        });
                    },
                    move |_, cx| {
                        let _ = view_q_shuf.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::ToggleShuffle);
                        });
                    },
                    move |_, cx| {
                        let _ = view_q_rep.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::CycleRepeat);
                        });
                    },
                    move |_, cx| {
                        let _ = view_q_paa.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::TogglePlayAcrossAlbums);
                        });
                    },
                    move |_, cx| {
                        let _ = view_q_lr.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::ToggleLocalRadio);
                        });
                    },
                    move |_, cx| {
                        let _ = view_q_sleep.update(cx, |this, _| {
                            this.sleep_idx = (this.sleep_idx + 1) % SLEEP_CYCLE_MINS.len();
                            this.send_cmd(CoreCommand::SetSleepTimer(SLEEP_CYCLE_MINS[this.sleep_idx]));
                        });
                    },
                    move |_, cx| {
                        let _ = view_q_save.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SaveQueueAsPlaylist(format!(
                                "Queue Playlist {}",
                                pl_count + 1
                            )));
                        });
                    },
                        move |_, cx| {
                            let _ = view_q_close.update(cx, |this, cx| {
                                this.toggle_popover(ActivePopover::None, cx);
                            });
                        },
                    )
                    .into_any_element(),
                )
            }
            ActivePopover::Bookmarks => {
                let (bm_w, bm_h) = layout.popover_size(300.0, 420.0);
                let bm_card_h = compute_bookmarks_height(self.graph.bookmarks.len(), bm_h);
                let mut list = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_1();
                if self.graph.bookmarks.is_empty() {
                    list = list.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child("Save a Focus view from Albums or Tracks."),
                    );
                } else {
                    for (bi, bm) in self.graph.bookmarks.iter().enumerate() {
                        let bid = bm.id;
                        let broute = bm.route;
                        let bfocus = bm.focus.clone();
                        let cb_open = view_bm_open.clone();
                        let cb_del = view_bm_del.clone();
                        list = list.child(
                            div()
                                .id(("bm-item", bi))
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .justify_between()
                                .px_2()
                                .py_1p5()
                                .gap_2()
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(palette.bg_hover))
                                .on_click(move |_, _, cx| {
                                    let _ = cb_open.update(cx, |this, cx| {
                                        this.focus_query = bfocus.clone();
                                        this.focus_open = !this.focus_query.is_empty();
                                        if !this.focus_query.is_empty() {
                                            this.send_cmd(CoreCommand::ApplyFocus(this.focus_query.clone()));
                                        }
                                        this.toggle_popover(ActivePopover::None, cx);
                                        this.navigate(broute, cx);
                                    });
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(palette.text_primary)
                                        .child(bm.name.clone()),
                                )
                                .child(
                                    div()
                                        .id(("bm-del", bi))
                                        .flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .justify_center()
                                        .size(px(22.0))
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(palette.bg_sidebar))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            let _ = cb_del.update(cx, |this, _| {
                                                this.send_cmd(CoreCommand::DeleteBookmark(bid));
                                            });
                                        })
                                        .child(icon(IconName::X, 12.0, palette.text_secondary)),
                                ),
                        );
                    }
                }
                let col = div()
                    .id("bm-popover")
                    .w(px(bm_w))
                    .h(px(bm_card_h))
                    .overflow_hidden()
                    .occlude()
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .p_3()
                    .rounded_lg()
                    .shadow_xl()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_popover)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Bookmarks"),
                            )
                            .child(
                                div()
                                    .id("bm-close")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(22.0))
                                    .rounded_sm()
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.bg_hover))
                                    .on_click(move |_, _, cx| {
                                        let _ = view_bm_close.update(cx, |this, cx| {
                                            this.toggle_popover(ActivePopover::None, cx);
                                        });
                                    })
                                    .child(icon(IconName::X, 14.0, palette.text_secondary)),
                            ),
                    )
                    .child(list.overflow_y_scrollbar().id("bm-list"));
                Some(col.into_any_element())
            }
            ActivePopover::Volume => Some(self.volume_entity.clone().into_any_element()),
        };

        let active_popover = self.popover;
        let popover_el = popover_card.map(|card| {
            let positioned = match active_popover {
                ActivePopover::Bookmarks => {
                    let (bm_w, _) = layout.popover_size(300.0, 420.0);
                    let ideal: f32 = if cfg!(target_os = "windows") {
                        if layout.viewport_w >= 960.0 {
                            260.0
                        } else if layout.viewport_w >= 560.0 {
                            196.0
                        } else {
                            16.0
                        }
                    } else if layout.viewport_w >= 960.0 {
                        150.0
                    } else if layout.viewport_w >= 560.0 {
                        96.0
                    } else {
                        16.0
                    };
                    let bm_right = ideal.min((layout.viewport_w - bm_w - 16.0).max(16.0));
                    div()
                        .absolute()
                        .top(px(40.0))
                        .right(px(bm_right))
                        .child(card)
                }
                ActivePopover::Volume => div()
                    .absolute()
                    .bottom(px(84.0))
                    .right(px(if layout.viewport_w >= 560.0 {
                        100.0
                    } else {
                        16.0
                    }))
                    .child(card),
                _ => div().absolute().right_4().bottom(px(84.0)).child(card),
            };
            deferred(
                div()
                    .absolute()
                    .top(px(34.0))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .bg(rgba(0x00000033))
                    .occlude()
                    .on_any_mouse_down(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = view_backdrop_close.update(cx, |this, cx| {
                            this.toggle_popover(ActivePopover::None, cx);
                            this.focus_handle.focus(window, cx);
                        });
                    })
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(positioned),
            )
            .with_priority(1)
        });

        let view_keys = cx.entity().downgrade();
        let view_err_close = cx.entity().downgrade();
        let search_focused = self.search_input.read(cx).focus_handle(cx).is_focused(window);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.bg_base)
            .text_color(palette.text_primary)
            .track_focus(&self.focus_handle)
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                let _ = view_keys.update(cx, |this, cx| this.handle_key_down(ev, window, cx));
            })
            .child(
                TitleBar::new()
                    .bg(palette.bg_sidebar)
                    .border_b_1()
                    .border_color(palette.border_subtle)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .pr_3()
                            .gap_3()
                            .when(cfg!(target_os = "windows") && !window.is_maximized(), |el| {
                                el.pt(px(3.0))
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(topbar_icon_btn("tb-sidebar", IconName::PanelLeft, "Toggle Sidebar", true, palette, move |window, cx| {
                                        let _ = view_collapse.update(cx, |this, cx| {
                                            this.toggle_sidebar(window, cx);
                                            this.focus_handle.focus(window, cx);
                                        });
                                    }))
                                    .child(topbar_icon_btn("tb-back", IconName::ChevronLeft, "Back", can_back, palette, move |window, cx| {
                                        let _ = view_back.update(cx, |this, cx| {
                                            this.go_back(cx);
                                            this.focus_handle.focus(window, cx);
                                        });
                                    }))
                                    .child(topbar_icon_btn("tb-fwd", IconName::ChevronRight, "Forward", can_fwd, palette, move |window, cx| {
                                        let _ = view_fwd.update(cx, |this, cx| {
                                            this.go_forward(cx);
                                            this.focus_handle.focus(window, cx);
                                        });
                                    }))
                                    .when(layout.viewport_w >= 840.0, |el| {
                                        el.child(
                                            div()
                                                .pl_2()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.text_primary)
                                                .child("Retrono"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_1()
                                    .min_w(px(if layout.viewport_w < 860.0 { 110.0 } else { 140.0 }))
                                    .max_w(px(if layout.viewport_w < 960.0 { 200.0 } else { 300.0 }))
                                    .h(px(24.0))
                                    .px_2()
                                    .overflow_hidden()
                                    .rounded_md()
                                    .bg(palette.bg_surface)
                                    .border_1()
                                    .border_color(if search_focused {
                                        palette.focus_ring
                                    } else {
                                        palette.border_subtle
                                    })
                                    .occlude()
                                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        Input::new(&self.search_input)
                                            .xsmall()
                                            .appearance(false)
                                            .cleanable(true)
                                            .prefix(icon(IconName::Search, 13.0, palette.text_secondary)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_shrink_0()
                                    .gap_1p5()
                                    .child(self.status_entity.clone())
                                    .child(topbar_icon_btn("tb-bookmarks", IconName::Bookmark, "Bookmarks", true, palette, move |window, cx| {
                                        let _ = view_bm_btn.update(cx, |this, cx| {
                                            this.toggle_popover(ActivePopover::Bookmarks, cx);
                                            this.focus_handle.focus(window, cx);
                                        });
                                    }))
                                    .child(
                                        div()
                                            .id("tb-profile")
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .px_2()
                                            .h(px(24.0))
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(palette.bg_surface)
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                            .occlude()
                                            .hover(|s| s.bg(palette.bg_hover))
                                            .tooltip(|w, cx| Tooltip::new("Profile & Settings").build(w, cx))
                                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                                window.prevent_default();
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, window, cx| {
                                                let _ = view_profile.update(cx, |this, cx| {
                                                    this.navigate(Route::Settings, cx);
                                                    this.focus_handle.focus(window, cx);
                                                });
                                            })
                                            .child(icon(IconName::User, 12.0, palette.text_secondary))
                                            .when(layout.viewport_w >= 960.0, |el| {
                                                el.child(
                                                    div()
                                                        .max_w(px(96.0))
                                                        .truncate()
                                                        .child(active_profile_name),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("tb-open")
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .text_xs()
                                            .text_color(palette.text_primary)
                                            .occlude()
                                            .hover(|s| s.bg(palette.bg_hover))
                                            .tooltip(|w, cx| Tooltip::new("Open Audio Files").build(w, cx))
                                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                                window.prevent_default();
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, window, cx| {
                                                let _ = view_open.update(cx, |this, cx| {
                                                    this.prompt_open_files(cx);
                                                    this.focus_handle.focus(window, cx);
                                                });
                                            })
                                            .child(icon(IconName::FolderOpen, 13.0, palette.text_primary))
                                            .when(layout.viewport_w >= 960.0, |el| el.child("Open")),
                                    )
                                    .child(topbar_icon_btn("tb-theme", theme_icon, "Toggle Light / Dark Theme", true, palette, move |window, cx| {
                                        let _ = view_theme.update(cx, |this, cx| {
                                            this.toggle_theme(window, cx);
                                            this.focus_handle.focus(window, cx);
                                        });
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(render_sidebar(
                        self.route,
                        layout.sidebar_collapsed,
                        palette,
                        move |route, _, cx| {
                            let _ = view_sidebar.update(cx, |this, cx| this.navigate(route, cx));
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .child(main_content)
                            .when_some(self.last_error.clone(), |el, err| {
                                let v_err = view_err_close.clone();
                                el.child(
                                    div()
                                        .flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .px_6()
                                        .py_1p5()
                                        .bg(palette.bg_sidebar)
                                        .border_t_1()
                                        .border_color(palette.border_subtle)
                                        .child({
                                            let err_full = err.clone();
                                            div()
                                                .id("err-msg")
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(palette.error_text)
                                                .tooltip(move |w, cx| {
                                                    Tooltip::new(err_full.clone()).build(w, cx)
                                                })
                                                .child(format!("Error: {err}"))
                                        })
                                        .child(
                                            div()
                                                .id("err-dismiss")
                                                .flex()
                                                .flex_shrink_0()
                                                .items_center()
                                                .justify_center()
                                                .size(px(22.0))
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(palette.bg_hover))
                                                .on_click(move |_, _, cx| {
                                                    let _ = v_err.update(cx, |this, cx| {
                                                        this.last_error = None;
                                                        cx.notify();
                                                    });
                                                })
                                                .child(icon(IconName::X, 13.0, palette.text_secondary)),
                                        ),
                                )
                            }),
                    ),
            )
            .child(self.playbar_entity.clone())
            .children(popover_el)
            .into_any_element()
    }
}

fn compute_bookmarks_height(count: usize, max_h: f32) -> f32 {
    let header_h = 32.0;
    let body_h = if count == 0 {
        36.0
    } else {
        count as f32 * 30.0 + count.saturating_sub(1) as f32 * 4.0
    };
    let padding = 36.0;
    (header_h + body_h + padding)
        .min(max_h)
        .max(120.0_f32.min(max_h))
}

fn topbar_icon_btn(
    id: &'static str,
    name: IconName,
    tooltip: &'static str,
    enabled: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let color = if enabled {
        palette.text_primary
    } else {
        palette.text_secondary
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.0))
        .rounded_sm()
        .occlude()
        .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, window, cx| on_click(window, cx))
        })
        .when(!enabled, |el| el.opacity(0.4))
        .child(icon(name, 14.0, color))
}

#[cfg(test)]
mod tests {
    use super::compute_bookmarks_height;

    #[test]
    fn bookmarks_height_clamps_and_never_collapses() {
        assert_eq!(compute_bookmarks_height(0, 420.0), 120.0);
        assert_eq!(compute_bookmarks_height(20, 420.0), 420.0);
        let mid = compute_bookmarks_height(4, 420.0);
        assert!(mid > 120.0 && mid < 420.0);
        assert_eq!(compute_bookmarks_height(0, 96.0), 96.0);
    }
}
