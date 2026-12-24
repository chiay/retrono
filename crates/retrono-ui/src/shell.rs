use crate::{
    playbar::render_playbar,
    sidebar::render_sidebar,
    theme::{Palette, apply_kit_theme, is_dark},
};
use gpui_kit::{component::TitleBar, prelude::FluentBuilder, *};
use retrono_core::{CoreCommand, CoreEvent, Route, SignalQuality, ThemeMode};
use retrono_server::CoreHandle;

pub struct ShellView {
    core: CoreHandle,
    route: Route,
    back_stack: Vec<Route>,
    forward_stack: Vec<Route>,
    sidebar_collapsed: bool,
    theme_mode: ThemeMode,
    playing: bool,
    signal_quality: SignalQuality,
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
                            CoreEvent::PlaybackChanged { playing } => view.playing = playing,
                            CoreEvent::SignalPathChanged(path) => {
                                view.signal_quality = path.overall_quality();
                            }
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
            playing: false,
            signal_quality: SignalQuality::Lossless,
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

    fn send_cmd(&self, cmd: CoreCommand) {
        let _ = self.core.cmd_tx.send(cmd);
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::for_mode(self.theme_mode, window.appearance());
        let theme_label = if is_dark(self.theme_mode, window.appearance()) {
            "Light"
        } else {
            "Dark"
        };
        let view = cx.entity().downgrade();
        let view_sidebar = view.clone();
        let view_back = view.clone();
        let view_fwd = view.clone();
        let view_collapse = view.clone();
        let view_theme = view.clone();
        let view_play = view.clone();
        let view_prev = view.clone();
        let view_next = view;

        let can_back = !self.back_stack.is_empty();
        let can_fwd = !self.forward_stack.is_empty();

        div()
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
                                    .child(topbar_btn("tb-sidebar", "Menu", true, palette, move |_, cx| {
                                        let _ = view_collapse.update(cx, |this, cx| {
                                            this.sidebar_collapsed = !this.sidebar_collapsed;
                                            cx.notify();
                                        });
                                    }))
                                    .child(topbar_btn("tb-back", "<", can_back, palette, move |_, cx| {
                                        let _ = view_back.update(cx, |this, cx| this.go_back(cx));
                                    }))
                                    .child(topbar_btn("tb-fwd", ">", can_fwd, palette, move |_, cx| {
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
                                    .w(px(280.0))
                                    .h(px(24.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .bg(palette.bg_surface)
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child("Search library..."),
                            )
                            .child(topbar_btn("tb-theme", theme_label, true, palette, move |window, cx| {
                                let _ = view_theme.update(cx, |this, cx| {
                                    this.toggle_theme(window, cx);
                                });
                            })),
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
                            .gap_2()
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
                                    .child("M0 shell ready — local-first, zero sign-in, bit-perfect audio arrives in M1."),
                            ),
                    ),
            )
            .child(render_playbar(
                self.playing,
                self.signal_quality,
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
            ))
    }
}

fn topbar_btn(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(24.0))
        .px_2()
        .rounded_sm()
        .text_xs()
        .when(enabled, |el| {
            el.cursor_pointer()
                .text_color(palette.text_primary)
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, window, cx| on_click(window, cx))
        })
        .when(!enabled, |el| el.text_color(palette.text_secondary).opacity(0.45))
        .child(label)
}
