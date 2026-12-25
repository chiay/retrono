use crate::{
    device_picker::{DeviceBackendFilter, render_device_picker},
    icons::icon,
    media_controls::OsMediaControls,
    playbar::render_playbar,
    queue_panel::render_queue_panel,
    sidebar::render_sidebar,
    signal_path::render_signal_path_popover,
    theme::{Palette, apply_kit_theme, is_dark},
    views::{
        album_detail::render_album_detail,
        albums::render_albums,
        artist_detail::render_artist_detail,
        artists::render_artists,
        dsp::render_dsp,
        empty_state,
        folders::render_folders,
        genres::render_genres,
        history::render_history,
        home::render_home,
        listen_later::render_listen_later,
        now_playing::{NowPlayingTab, render_display_mode, render_now_playing},
        playlists::render_playlists,
        search::render_search_results,
        settings::render_settings,
        tracks::render_tracks,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        TitleBar,
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};
use retrono_core::{
    AlbumDetail, AlbumSummary, ArtistDetail, ArtistSummary, CoreCommand, CoreEvent, DeviceInfo,
    DspConfig, DspPreset, DspStageKind, FolderEntry, LibrarySnapshot, OpraProfile,
    PlayActionPrefs, PlaybackState, QueueSnapshot, Route, SearchResults, ThemeMode, TrackRow,
    UserStateSnapshot, VolumeLevelingConfig,
};
use retrono_server::CoreHandle;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePopover {
    None,
    SignalPath,
    Devices,
    Queue,
}

const SLEEP_CYCLE_MINS: &[Option<u64>] = &[None, Some(15), Some(30), Some(60)];

struct PlaybarEntity {
    shell: WeakEntity<ShellView>,
    cmd_tx: flume::Sender<CoreCommand>,
    playback: PlaybackState,
    hover_ratio: Option<f32>,
    queue_open: bool,
    dsp_active: bool,
    theme_mode: ThemeMode,
}

impl Render for PlaybarEntity {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let cmd_play = self.cmd_tx.clone();
        let cmd_prev = self.cmd_tx.clone();
        let cmd_next = self.cmd_tx.clone();
        let cmd_seek = self.cmd_tx.clone();
        let cmd_mute = self.cmd_tx.clone();
        let self_hov = cx.entity().downgrade();
        let sh_np = self.shell.clone();
        let sh_dm = self.shell.clone();
        let sh_q = self.shell.clone();
        let sh_dsp = self.shell.clone();
        let sh_sp = self.shell.clone();
        let sh_dev = self.shell.clone();

        render_playbar(
            &self.playback,
            palette,
            self.hover_ratio,
            self.queue_open,
            self.dsp_active,
            move |_, _| {
                let _ = cmd_play.send(CoreCommand::TogglePlayPause);
            },
            move |_, _| {
                let _ = cmd_prev.send(CoreCommand::PrevTrack);
            },
            move |_, _| {
                let _ = cmd_next.send(CoreCommand::NextTrack);
            },
            move |secs, _, _| {
                let _ = cmd_seek.send(CoreCommand::Seek(secs));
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
        if self.scanning {
            let label = if self.scan_total > 0 {
                format!("Scanning {} / {}", self.scanned_files, self.scan_total)
            } else {
                "Scanning...".into()
            };
            return div()
                .px_2()
                .h(px(22.0))
                .flex()
                .items_center()
                .rounded_sm()
                .bg(palette.bg_surface)
                .text_xs()
                .text_color(palette.accent_primary)
                .child(label)
                .into_any_element();
        }
        if self.analyzing {
            let label = if self.analysis_total > 0 {
                format!("Analyzing {} / {}", self.analyzed_files, self.analysis_total)
            } else {
                "Analyzing...".into()
            };
            return div()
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

pub struct ShellView {
    core: CoreHandle,
    route: Route,
    back_stack: Vec<Route>,
    forward_stack: Vec<Route>,
    sidebar_collapsed: bool,
    theme_mode: ThemeMode,
    playback: PlaybackState,
    devices: Vec<DeviceInfo>,
    device_filter: DeviceBackendFilter,
    library: LibrarySnapshot,
    tracks_arc: Arc<[TrackRow]>,
    track_paths_arc: Arc<[PathBuf]>,
    albums_arc: Arc<[AlbumSummary]>,
    artists_arc: Arc<[ArtistSummary]>,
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
    album_detail: Option<AlbumDetail>,
    artist_detail: Option<ArtistDetail>,
    folder_current: Option<PathBuf>,
    folder_entries: Vec<FolderEntry>,
    search_input: Entity<InputState>,
    search_results: SearchResults,
    scanning: bool,
    scanned_files: u64,
    scan_total: u64,
    analyzing: bool,
    analyzed_files: u64,
    analysis_total: u64,
    waveform_hover_ratio: Option<f32>,
    now_playing_tab: NowPlayingTab,
    sleep_idx: usize,
    popover: ActivePopover,
    last_error: Option<String>,
    playbar_entity: Entity<PlaybarEntity>,
    status_entity: Entity<StatusBadgeEntity>,
    media_controls: OsMediaControls,
    _event_task: Task<()>,
    _search_sub: Subscription,
    _opra_sub: Subscription,
    _search_debounce: Option<Task<()>>,
}

impl ShellView {
    pub fn new(core: CoreHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme_mode = ThemeMode::Dark;
        apply_kit_theme(theme_mode, window, cx);

        let shell_weak = cx.entity().downgrade();
        let playbar_entity = cx.new(|_| PlaybarEntity {
            shell: shell_weak,
            cmd_tx: core.cmd_tx.clone(),
            playback: PlaybackState::default(),
            hover_ratio: None,
            queue_open: false,
            dsp_active: false,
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

        let media_controls = OsMediaControls::new(window, core.cmd_tx.clone());
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search library..."));
        let cmd_search = core.cmd_tx.clone();
        let search_sub = cx.subscribe(&search_input, move |this, state, event: &InputEvent, cx| {
            match event {
                InputEvent::Change => {
                    let q = state.read(cx).value().to_string();
                    let tx = cmd_search.clone();
                    this._search_debounce = Some(cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(Duration::from_millis(120)).await;
                        let _ = tx.send(CoreCommand::SearchLibrary(q));
                    }));
                }
                InputEvent::PressEnter { .. } => {
                    this._search_debounce = None;
                    let q = state.read(cx).value().to_string();
                    let _ = cmd_search.send(CoreCommand::SearchLibrary(q.clone()));
                    if !q.trim().is_empty() {
                        this.navigate(Route::Search, cx);
                    }
                }
                _ => {}
            }
        });

        let opra_search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search headphones..."));
        let cmd_opra = core.cmd_tx.clone();
        let opra_sub = cx.subscribe(&opra_search_input, move |_, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                let q = state.read(cx).value().to_string();
                let _ = cmd_opra.send(CoreCommand::SearchOpra(q));
            }
        });

        let evt_rx = core.evt_rx.clone();
        let event_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = evt_rx.recv_async().await {
                let alive = this
                    .update(cx, |view, cx| {
                        let mut notify_shell = true;
                        match event {
                            CoreEvent::PlaybackUpdated(state) => {
                                view.media_controls.sync(&state);
                                view.playbar_entity.update(cx, |pb, cx| {
                                    pb.playback = state.clone();
                                    cx.notify();
                                });
                                view.playback = state;
                                // Avoid re-rendering the entire library view on every 250 ms tick.
                                notify_shell = matches!(
                                    view.route,
                                    Route::NowPlaying | Route::DisplayMode | Route::Dsp
                                ) || view.popover == ActivePopover::SignalPath;
                            }
                            CoreEvent::DspConfigUpdated { config, presets } => {
                                let dsp_on = config.is_effectively_active();
                                view.playbar_entity.update(cx, |pb, cx| {
                                    pb.dsp_active = dsp_on;
                                    cx.notify();
                                });
                                view.dsp_config = config;
                                view.dsp_presets = presets;
                            }
                            CoreEvent::OpraCatalogUpdated {
                                syncing,
                                total,
                                results,
                            } => {
                                view.opra_syncing = syncing;
                                view.opra_total = total;
                                view.opra_results = results;
                            }
                            CoreEvent::DevicesUpdated(devices) => view.devices = devices,
                            CoreEvent::LibraryUpdated(snapshot) => {
                                view.tracks_arc = Arc::from(snapshot.tracks.as_slice());
                                view.track_paths_arc = Arc::from(
                                    snapshot.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
                                );
                                view.albums_arc = Arc::from(snapshot.albums.as_slice());
                                view.artists_arc = Arc::from(snapshot.artists.as_slice());
                                view.library = snapshot;
                            }
                            CoreEvent::QueueUpdated(queue) => view.queue = queue,
                            CoreEvent::UserStateUpdated(us) => view.user_state = us,
                            CoreEvent::AlbumDetailLoaded(detail) => {
                                view.album_detail = Some(detail);
                            }
                            CoreEvent::ArtistDetailLoaded(detail) => {
                                view.artist_detail = Some(detail);
                            }
                            CoreEvent::FolderLoaded { current, entries } => {
                                view.folder_current = current;
                                view.folder_entries = entries;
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
                            CoreEvent::Error(err) => view.last_error = Some(err),
                        }
                        if notify_shell {
                            cx.notify();
                        }
                    })
                    .is_ok();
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
            sidebar_collapsed: false,
            theme_mode,
            playback: PlaybackState::default(),
            devices: Vec::new(),
            device_filter: DeviceBackendFilter::All,
            library: LibrarySnapshot::default(),
            tracks_arc: Arc::from([]),
            track_paths_arc: Arc::from([]),
            albums_arc: Arc::from([]),
            artists_arc: Arc::from([]),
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
            album_detail: None,
            artist_detail: None,
            folder_current: None,
            folder_entries: Vec::new(),
            search_input,
            search_results: SearchResults::default(),
            scanning: false,
            scanned_files: 0,
            scan_total: 0,
            analyzing: false,
            analyzed_files: 0,
            analysis_total: 0,
            waveform_hover_ratio: None,
            now_playing_tab: NowPlayingTab::AlbumArt,
            sleep_idx: 0,
            popover: ActivePopover::None,
            last_error: None,
            playbar_entity,
            status_entity,
            media_controls,
            _event_task: event_task,
            _search_sub: search_sub,
            _opra_sub: opra_sub,
            _search_debounce: None,
        }
    }

    fn toggle_popover(&mut self, target: ActivePopover, cx: &mut Context<Self>) {
        self.popover = if self.popover == target {
            ActivePopover::None
        } else {
            target
        };
        let q_open = self.popover == ActivePopover::Queue;
        self.playbar_entity.update(cx, |pb, cx| {
            pb.queue_open = q_open;
            cx.notify();
        });
        cx.notify();
    }

    fn navigate(&mut self, next: Route, cx: &mut Context<Self>) {
        if next == self.route {
            return;
        }
        self.back_stack.push(self.route);
        self.forward_stack.clear();
        self.route = next;
        match next {
            Route::Folders => self.send_cmd(CoreCommand::LoadFolder(self.folder_current.clone())),
            Route::AlbumDetail(id) => self.send_cmd(CoreCommand::LoadAlbumDetail {
                album_id: id,
                version_id: None,
            }),
            Route::ArtistDetail(id) => self.send_cmd(CoreCommand::LoadArtistDetail(id)),
            _ => {}
        }
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.back_stack.pop() {
            self.forward_stack.push(self.route);
            self.route = prev;
            cx.notify();
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.forward_stack.pop() {
            self.back_stack.push(self.route);
            self.route = next;
            cx.notify();
        }
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_mode = if is_dark(self.theme_mode, window.appearance()) {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        apply_kit_theme(self.theme_mode, window, cx);
        let mode = self.theme_mode;
        self.playbar_entity.update(cx, |pb, cx| {
            pb.theme_mode = mode;
            cx.notify();
        });
        self.status_entity.update(cx, |st, cx| {
            st.theme_mode = mode;
            cx.notify();
        });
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

    fn send_cmd(&self, cmd: CoreCommand) {
        let _ = self.core.cmd_tx.send(cmd);
    }

    fn render_content(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        match self.route {
            Route::Home => {
                let v_add = view.clone();
                let v_scan = view.clone();
                let v_alb = view;
                render_home(
                    &self.library,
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
                )
                .into_any_element()
            }
            Route::Albums => {
                let v_alb = view;
                render_albums(self.albums_arc.clone(), palette, move |album_id, _, cx| {
                    let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                })
                .into_any_element()
            }
            Route::Tracks => {
                let v_play = view;
                render_tracks(
                    self.tracks_arc.clone(),
                    self.track_paths_arc.clone(),
                    palette,
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::PlayTracks {
                                paths,
                                start_index: idx,
                            });
                        });
                    },
                )
                .into_any_element()
            }
            Route::Artists => {
                let v_art = view;
                render_artists(self.artists_arc.clone(), palette, move |artist_id, _, cx| {
                    let _ = v_art.update(cx, |this, cx| this.navigate(Route::ArtistDetail(artist_id), cx));
                })
                .into_any_element()
            }
            Route::Genres => render_genres(&self.library.genres, palette).into_any_element(),
            Route::Folders => {
                let v_dir = view.clone();
                let v_file = view;
                render_folders(
                    self.folder_current.as_ref(),
                    &self.folder_entries,
                    palette,
                    move |dir, _, cx| {
                        let _ = v_dir.update(cx, |this, _| this.send_cmd(CoreCommand::LoadFolder(dir)));
                    },
                    move |path, _, cx| {
                        let _ = v_file.update(cx, |this, _| this.send_cmd(CoreCommand::OpenFiles(vec![path])));
                    },
                )
                .into_any_element()
            }
            Route::Playlists => {
                let v_pl = view;
                render_playlists(&self.user_state.playlists, palette, move |id, _, cx| {
                    let _ = v_pl.update(cx, |this, _| this.send_cmd(CoreCommand::PlayPlaylist(id)));
                })
                .into_any_element()
            }
            Route::ListenLater => {
                let v_open = view.clone();
                let v_rm = view;
                render_listen_later(
                    &self.user_state.listen_later,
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
                    &self.user_state.history,
                    palette,
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::PlayTracks {
                                paths,
                                start_index: idx,
                            });
                        });
                    },
                    move |_, cx| {
                        let _ = v_clr.update(cx, |this, _| this.send_cmd(CoreCommand::ClearHistory));
                    },
                )
                .into_any_element()
            }
            Route::NowPlaying => {
                let v_tab = view.clone();
                let v_dm = view.clone();
                let v_seek = view.clone();
                let v_hov = view;
                render_now_playing(
                    &self.playback,
                    self.now_playing_tab,
                    self.waveform_hover_ratio,
                    palette,
                    move |tab, _, cx| {
                        let _ = v_tab.update(cx, |this, cx| {
                            this.now_playing_tab = tab;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = v_dm.update(cx, |this, cx| this.navigate(Route::DisplayMode, cx));
                    },
                    move |secs, _, cx| {
                        let _ = v_seek.update(cx, |this, _| this.send_cmd(CoreCommand::Seek(secs)));
                    },
                    move |ratio, _, cx| {
                        let _ = v_hov.update(cx, |this, cx| {
                            if this.waveform_hover_ratio != ratio {
                                this.waveform_hover_ratio = ratio;
                                cx.notify();
                            }
                        });
                    },
                )
                .into_any_element()
            }
            Route::AlbumDetail(_) => {
                let Some(detail) = self.album_detail.as_ref() else {
                    return empty_state("Loading Album...", "", palette).into_any_element();
                };
                let v_play = view.clone();
                let v_next = view.clone();
                let v_add = view.clone();
                let v_ll = view.clone();
                let v_art = view.clone();
                let v_ver = view.clone();
                let v_prim = view;
                render_album_detail(
                    detail,
                    palette,
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::PlayTracks {
                                paths,
                                start_index: idx,
                            });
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
                    move |aid, _, cx| {
                        let _ = v_art.update(cx, |this, cx| this.navigate(Route::ArtistDetail(aid), cx));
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
                )
                .into_any_element()
            }
            Route::ArtistDetail(_) => {
                let Some(detail) = self.artist_detail.as_ref() else {
                    return empty_state("Loading Artist...", "", palette).into_any_element();
                };
                let v_alb = view.clone();
                let v_play = view;
                render_artist_detail(
                    detail,
                    palette,
                    move |album_id, _, cx| {
                        let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                    },
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::PlayTracks {
                                paths,
                                start_index: idx,
                            });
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
                    palette,
                    move |album_id, _, cx| {
                        let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                    },
                    move |artist_id, _, cx| {
                        let _ = v_art.update(cx, |this, cx| this.navigate(Route::ArtistDetail(artist_id), cx));
                    },
                    move |paths, idx, _, cx| {
                        let _ = v_play.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::PlayTracks {
                                paths,
                                start_index: idx,
                            });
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
                let v_sw = view.clone();
                let v_cp = view;
                let profile_count = self.user_state.profiles.len();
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
                    &self.user_state,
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
                                ..this.user_state.play_actions
                            }));
                        });
                    },
                    move |id, _, cx| {
                        let _ = v_sw.update(cx, |this, _| this.send_cmd(CoreCommand::SwitchProfile(id)));
                    },
                    move |_, cx| {
                        let _ = v_cp.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::CreateProfile(format!("Profile {}", profile_count + 1)));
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
                    self.dsp_selected_stage,
                    self.dsp_selected_band,
                    self.dsp_dragging_band,
                    &self.opra_search_input,
                    &self.opra_results,
                    self.opra_total,
                    self.opra_syncing,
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
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let view = cx.entity().downgrade();

        if self.route == Route::DisplayMode {
            let v_exit = view.clone();
            let v_seek = view.clone();
            let v_hov = view;
            return render_display_mode(
                &self.playback,
                self.waveform_hover_ratio,
                palette,
                move |_, cx| {
                    let _ = v_exit.update(cx, |this, cx| this.go_back(cx));
                },
                move |secs, _, cx| {
                    let _ = v_seek.update(cx, |this, _| this.send_cmd(CoreCommand::Seek(secs)));
                },
                move |ratio, _, cx| {
                    let _ = v_hov.update(cx, |this, cx| {
                        if this.waveform_hover_ratio != ratio {
                            this.waveform_hover_ratio = ratio;
                            cx.notify();
                        }
                    });
                },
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
        let view_q_jump = view.clone();
        let view_q_rm = view.clone();
        let view_q_mv = view.clone();
        let view_q_clr = view.clone();
        let view_q_shuf = view.clone();
        let view_q_rep = view.clone();
        let view_q_sleep = view.clone();
        let view_q_save = view.clone();
        let view_q_close = view;

        let can_back = !self.back_stack.is_empty();
        let can_fwd = !self.forward_stack.is_empty();
        let main_content = self.render_content(palette, cx);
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
            ActivePopover::SignalPath => Some(
                render_signal_path_popover(&self.playback.signal_path, palette, move |_, cx| {
                    let _ = view_sp_close.update(cx, |this, cx| {
                        this.toggle_popover(ActivePopover::None, cx);
                    });
                })
                .into_any_element(),
            ),
            ActivePopover::Devices => {
                let max_popover_h =
                    (f32::from(window.viewport_size().height) - 130.0).clamp(260.0, 520.0);
                Some(
                    render_device_picker(
                        &self.devices,
                        &self.playback.output_config,
                        self.device_filter,
                        max_popover_h,
                        palette,
                        move |filter, _, cx| {
                            let _ = view_dev_filter.update(cx, |this, cx| {
                                this.device_filter = filter;
                                cx.notify();
                            });
                        },
                        move |cfg, _, cx| {
                            let _ = view_dev_sel.update(cx, |this, _| {
                                this.send_cmd(CoreCommand::SelectDevice(cfg));
                            });
                        },
                        move |dev_id, _, cx| {
                            let _ = view_asio_panel.update(cx, |this, _| {
                                this.send_cmd(CoreCommand::OpenAsioControlPanel(dev_id));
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
            ActivePopover::Queue => Some(
                render_queue_panel(
                    &self.queue,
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
            ),
        };

        let popover_el = popover_card.map(|card| {
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_any_mouse_down(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = view_backdrop_close.update(cx, |this, cx| {
                            this.toggle_popover(ActivePopover::None, cx);
                        });
                    })
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(div().absolute().right_4().bottom(px(84.0)).child(card)),
            )
            .with_priority(1)
        });

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.bg_base)
            .text_color(palette.text_primary)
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
                            .pr_3()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(topbar_icon_btn("tb-sidebar", IconName::PanelLeft, true, palette, move |_, cx| {
                                        let _ = view_collapse.update(cx, |this, cx| {
                                            this.sidebar_collapsed = !this.sidebar_collapsed;
                                            cx.notify();
                                        });
                                    }))
                                    .child(topbar_icon_btn("tb-back", IconName::ChevronLeft, can_back, palette, move |_, cx| {
                                        let _ = view_back.update(cx, |this, cx| this.go_back(cx));
                                    }))
                                    .child(topbar_icon_btn("tb-fwd", IconName::ChevronRight, can_fwd, palette, move |_, cx| {
                                        let _ = view_fwd.update(cx, |this, cx| this.go_forward(cx));
                                    }))
                                    .child(
                                        div()
                                            .pl_2()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child("Retrono"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .w(px(300.0))
                                    .h(px(24.0))
                                    .px_2()
                                    .rounded_md()
                                    .bg(palette.bg_surface)
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .child(
                                        Input::new(&self.search_input)
                                            .appearance(false)
                                            .cleanable(true)
                                            .prefix(icon(IconName::Search, 13.0, palette.text_secondary)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(self.status_entity.clone())
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .px_2()
                                            .h(px(24.0))
                                            .rounded_sm()
                                            .bg(palette.bg_surface)
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                            .child(icon(IconName::User, 12.0, palette.text_secondary))
                                            .child(active_profile_name),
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
                                            .hover(|s| s.bg(palette.bg_hover))
                                            .on_click(move |_, _, cx| {
                                                let _ = view_open.update(cx, |this, cx| {
                                                    this.prompt_open_files(cx);
                                                });
                                            })
                                            .child(icon(IconName::FolderOpen, 13.0, palette.text_primary))
                                            .child("Open"),
                                    )
                                    .child(topbar_icon_btn("tb-theme", theme_icon, true, palette, move |window, cx| {
                                        let _ = view_theme.update(cx, |this, cx| {
                                            this.toggle_theme(window, cx);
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
                        self.sidebar_collapsed,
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
                                el.child(
                                    div()
                                        .px_6()
                                        .py_1p5()
                                        .border_t_1()
                                        .border_color(palette.border_subtle)
                                        .text_xs()
                                        .text_color(rgb(0xF04E58))
                                        .child(format!("Error: {err}")),
                                )
                            }),
                    ),
            )
            .child(self.playbar_entity.clone())
            .children(popover_el)
            .into_any_element()
    }
}

fn topbar_icon_btn(
    id: &'static str,
    name: IconName,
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
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, window, cx| on_click(window, cx))
        })
        .when(!enabled, |el| el.opacity(0.4))
        .child(icon(name, 14.0, color))
}
