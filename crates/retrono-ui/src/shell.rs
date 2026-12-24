use crate::{
    device_picker::render_device_picker,
    icons::icon,
    playbar::render_playbar,
    sidebar::render_sidebar,
    signal_path::render_signal_path_popover,
    theme::{Palette, apply_kit_theme, is_dark},
};
use gpui_kit::{assets::IconName, component::TitleBar, prelude::FluentBuilder, *};
use retrono_core::{CoreCommand, CoreEvent, DeviceInfo, PlaybackState, Route, ThemeMode};
use retrono_server::CoreHandle;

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
    popover: ActivePopover,
    last_error: Option<String>,
    _event_task: Task<()>,
}

impl ShellView {
    pub fn new(core: CoreHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme_mode = ThemeMode::Dark;
        apply_kit_theme(theme_mode, window, cx);

        let evt_rx = core.evt_rx.clone();
        let event_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = evt_rx.recv_async().await {
                let alive = this
                    .update(cx, |view, cx| {
                        match event {
                            CoreEvent::PlaybackUpdated(state) => view.playback = state,
                            CoreEvent::DevicesUpdated(devices) => view.devices = devices,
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
            popover: ActivePopover::None,
            last_error: None,
            _event_task: event_task,
        }
    }

    fn navigate(&mut self, next: Route, cx: &mut Context<Self>) {
        if next == self.route {
            return;
        }
        self.back_stack.push(self.route);
        self.forward_stack.clear();
        self.route = next;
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

    fn send_cmd(&self, cmd: CoreCommand) {
        let _ = self.core.cmd_tx.send(cmd);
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
        let view_open_main = view.clone();
        let view_play = view.clone();
        let view_prev = view.clone();
        let view_next = view.clone();
        let view_mute = view.clone();
        let view_sp = view.clone();
        let view_dev = view.clone();
        let view_sp_close = view.clone();
        let view_dev_close = view.clone();
        let view_dev_sel = view;

        let can_back = !self.back_stack.is_empty();
        let can_fwd = !self.forward_stack.is_empty();

        let popover_el = match self.popover {
            ActivePopover::None => None,
            ActivePopover::SignalPath => Some(
                div()
                    .absolute()
                    .right_4()
                    .bottom(px(80.0))
                    .child(render_signal_path_popover(
                        &self.playback.signal_path,
                        palette,
                        move |_, cx| {
                            let _ = view_sp_close.update(cx, |this, cx| {
                                this.popover = ActivePopover::None;
                                cx.notify();
                            });
                        },
                    )),
            ),
            ActivePopover::Devices => Some(
                div()
                    .absolute()
                    .right_4()
                    .bottom(px(80.0))
                    .child(render_device_picker(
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
                    )),
            ),
        };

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
                                    .gap_2()
                                    .w(px(280.0))
                                    .h(px(24.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .bg(palette.bg_surface)
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(icon(IconName::Search, 13.0, palette.text_secondary))
                                    .child("Search library..."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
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
                            .p_8()
                            .gap_4()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(self.route.label()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("M1 bit-perfect playback engine ready. Open local FLAC, WAV, AIFF, ALAC, MP3, AAC, Ogg, DSF, or DFF files."),
                            )
                            .child(
                                div().flex().child(
                                    div()
                                        .id("main-open-btn")
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px_4()
                                        .py_2()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(palette.accent_primary)
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(0xFFFFFF))
                                        .on_click(move |_, _, cx| {
                                            let _ = view_open_main.update(cx, |this, cx| {
                                                this.prompt_open_files(cx);
                                            });
                                        })
                                        .child(icon(IconName::FolderOpen, 15.0, rgb(0xFFFFFF)))
                                        .child("Open Audio Files"),
                                ),
                            )
                            .when_some(self.last_error.clone(), |el, err| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(0xF04E58))
                                        .child(format!("Audio error: {err}")),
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
