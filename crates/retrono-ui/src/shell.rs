use crate::{
    device_picker::render_device_picker,
    icons::icon,
    playbar::render_playbar,
    sidebar::render_sidebar,
    signal_path::render_signal_path_popover,
    theme::{Palette, apply_kit_theme, is_dark},
    views::{
        album_detail::render_album_detail, albums::render_albums,
        artist_detail::render_artist_detail, artists::render_artists, empty_state,
        folders::render_folders, genres::render_genres, home::render_home,
        search::render_search_results, settings::render_settings, tracks::render_tracks,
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
    AlbumDetail, ArtistDetail, CoreCommand, CoreEvent, DeviceInfo, FolderEntry, LibrarySnapshot,
    PlaybackState, Route, SearchResults, ThemeMode,
};
use retrono_server::CoreHandle;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePopover {
    None,
    SignalPath,
    Devices,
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
    library: LibrarySnapshot,
    album_detail: Option<AlbumDetail>,
    artist_detail: Option<ArtistDetail>,
    folder_current: Option<PathBuf>,
    folder_entries: Vec<FolderEntry>,
    search_input: Entity<InputState>,
    search_results: SearchResults,
    scanning: bool,
    scanned_files: u64,
    scan_total: u64,
    popover: ActivePopover,
    last_error: Option<String>,
    _event_task: Task<()>,
    _search_sub: Subscription,
}

impl ShellView {
    pub fn new(core: CoreHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme_mode = ThemeMode::Dark;
        apply_kit_theme(theme_mode, window, cx);

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search library..."));
        let cmd_search = core.cmd_tx.clone();
        let search_sub = cx.subscribe(&search_input, move |this, state, event: &InputEvent, cx| {
            match event {
                InputEvent::Change | InputEvent::PressEnter { .. } => {
                    let q = state.read(cx).value().to_string();
                    let _ = cmd_search.send(CoreCommand::SearchLibrary(q.clone()));
                    if matches!(event, InputEvent::PressEnter { .. }) && !q.trim().is_empty() {
                        this.navigate(Route::Search, cx);
                    }
                }
                _ => {}
            }
        });

        let evt_rx = core.evt_rx.clone();
        let event_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = evt_rx.recv_async().await {
                let alive = this
                    .update(cx, |view, cx| {
                        match event {
                            CoreEvent::PlaybackUpdated(state) => view.playback = state,
                            CoreEvent::DevicesUpdated(devices) => view.devices = devices,
                            CoreEvent::LibraryUpdated(snapshot) => view.library = snapshot,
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
                            }
                            CoreEvent::Error(err) => view.last_error = Some(err),
                        }
                        cx.notify();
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
            library: LibrarySnapshot::default(),
            album_detail: None,
            artist_detail: None,
            folder_current: None,
            folder_entries: Vec::new(),
            search_input,
            search_results: SearchResults::default(),
            scanning: false,
            scanned_files: 0,
            scan_total: 0,
            popover: ActivePopover::None,
            last_error: None,
            _event_task: event_task,
            _search_sub: search_sub,
        }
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
                render_albums(&self.library.albums, palette, move |album_id, _, cx| {
                    let _ = v_alb.update(cx, |this, cx| this.navigate(Route::AlbumDetail(album_id), cx));
                })
                .into_any_element()
            }
            Route::Tracks => {
                let v_play = view;
                render_tracks(&self.library.tracks, palette, move |paths, idx, _, cx| {
                    let _ = v_play.update(cx, |this, _| {
                        this.send_cmd(CoreCommand::PlayTracks {
                            paths,
                            start_index: idx,
                        });
                    });
                })
                .into_any_element()
            }
            Route::Artists => {
                let v_art = view;
                render_artists(&self.library.artists, palette, move |artist_id, _, cx| {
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
            Route::AlbumDetail(_) => {
                let Some(detail) = self.album_detail.as_ref() else {
                    return empty_state("Loading Album...", "", palette).into_any_element();
                };
                let v_play = view.clone();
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
                let v_scan = view;
                render_settings(
                    &self.library.roots,
                    self.scanning,
                    self.scanned_files,
                    self.scan_total,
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
                )
                .into_any_element()
            }
            other => empty_state(
                other.label(),
                "Planned for an upcoming milestone (M3–M6).",
                palette,
            )
            .into_any_element(),
        }
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let theme_icon = if is_dark(self.theme_mode, window.appearance()) {
            IconName::Sun
        } else {
            IconName::Moon
        };
        let view = cx.entity().downgrade();
        let view_sidebar = view.clone();
        let view_back = view.clone();
        let view_fwd = view.clone();
        let view_collapse = view.clone();
        let view_theme = view.clone();
        let view_open = view.clone();
        let view_play = view.clone();
        let view_prev = view.clone();
        let view_next = view.clone();
        let view_mute = view.clone();
        let view_sp = view.clone();
        let view_dev = view.clone();
        let view_sp_close = view.clone();
        let view_dev_close = view.clone();
        let view_backdrop_close = view.clone();
        let view_dev_sel = view;

        let can_back = !self.back_stack.is_empty();
        let can_fwd = !self.forward_stack.is_empty();
        let main_content = self.render_content(palette, cx);

        let popover_card = match self.popover {
            ActivePopover::None => None,
            ActivePopover::SignalPath => Some(
                render_signal_path_popover(
                    &self.playback.signal_path,
                    palette,
                    move |_, cx| {
                        let _ = view_sp_close.update(cx, |this, cx| {
                            this.popover = ActivePopover::None;
                            cx.notify();
                        });
                    },
                )
                .into_any_element(),
            ),
            ActivePopover::Devices => Some(
                render_device_picker(
                    &self.devices,
                    &self.playback.output_config,
                    palette,
                    move |cfg, _, cx| {
                        let _ = view_dev_sel.update(cx, |this, _| {
                            this.send_cmd(CoreCommand::SelectDevice(cfg));
                        });
                    },
                    move |_, cx| {
                        let _ = view_dev_close.update(cx, |this, cx| {
                            this.popover = ActivePopover::None;
                            cx.notify();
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
                            this.popover = ActivePopover::None;
                            cx.notify();
                        });
                    })
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(div().absolute().right_4().bottom(px(80.0)).child(card)),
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
                                    .when(self.scanning, |el| {
                                        let label = if self.scan_total > 0 {
                                            format!(
                                                "Scanning {} / {}",
                                                self.scanned_files, self.scan_total
                                            )
                                        } else {
                                            "Scanning...".into()
                                        };
                                        el.child(
                                            div()
                                                .px_2()
                                                .h(px(22.0))
                                                .flex()
                                                .items_center()
                                                .rounded_sm()
                                                .bg(palette.bg_surface)
                                                .text_xs()
                                                .text_color(palette.accent_primary)
                                                .child(label),
                                        )
                                    })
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
            .child(render_playbar(
                &self.playback,
                palette,
                move |_, cx| {
                    let _ = view_play.update(cx, |this, _| {
                        this.send_cmd(CoreCommand::TogglePlayPause);
                    });
                },
                move |_, cx| {
                    let _ = view_prev.update(cx, |this, _| {
                        this.send_cmd(CoreCommand::PrevTrack);
                    });
                },
                move |_, cx| {
                    let _ = view_next.update(cx, |this, _| {
                        this.send_cmd(CoreCommand::NextTrack);
                    });
                },
                move |_, cx| {
                    let _ = view_mute.update(cx, |this, _| {
                        this.send_cmd(CoreCommand::ToggleMute);
                    });
                },
                move |_, cx| {
                    let _ = view_sp.update(cx, |this, cx| {
                        this.popover = if this.popover == ActivePopover::SignalPath {
                            ActivePopover::None
                        } else {
                            ActivePopover::SignalPath
                        };
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = view_dev.update(cx, |this, cx| {
                        this.popover = if this.popover == ActivePopover::Devices {
                            ActivePopover::None
                        } else {
                            ActivePopover::Devices
                        };
                        this.send_cmd(CoreCommand::RefreshDevices);
                        cx.notify();
                    });
                },
            ))
            .children(popover_el)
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
