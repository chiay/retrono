use crate::{icons::icon, theme::Palette, views::artwork_box, views::fmt_duration};
use gpui_kit::{
    assets::IconName,
    component::{scroll::ScrollableElement as _, tooltip::Tooltip},
    prelude::FluentBuilder,
    *,
};
use retrono_core::{QueueEntry, QueueSnapshot, RepeatMode};
use std::sync::Arc;

#[derive(Clone)]
struct QueueDrag(usize);

struct QueueDragPreview {
    title: String,
    palette: Palette,
}

impl Render for QueueDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1p5()
            .rounded_md()
            .bg(self.palette.bg_surface)
            .border_1()
            .border_color(self.palette.accent_primary)
            .text_xs()
            .text_color(self.palette.text_primary)
            .child(self.title.clone())
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_queue_panel(
    queue: &QueueSnapshot,
    upcoming_scroll: &UniformListScrollHandle,
    local_radio_enabled: bool,
    max_width: f32,
    max_height: f32,
    palette: Palette,
    on_jump: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_remove: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_move: impl Fn(usize, usize, &mut Window, &mut App) + Clone + 'static,
    on_clear: impl Fn(&mut Window, &mut App) + 'static,
    on_shuffle: impl Fn(&mut Window, &mut App) + 'static,
    on_repeat: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_play_across_albums: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_local_radio: impl Fn(&mut Window, &mut App) + 'static,
    on_sleep_cycle: impl Fn(&mut Window, &mut App) + 'static,
    on_save_playlist: impl Fn(&mut Window, &mut App) + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let repeat_icon = if queue.repeat == RepeatMode::One {
        IconName::Repeat1
    } else {
        IconName::Repeat
    };
    let sleep_label = match queue.sleep_timer_remaining_secs {
        Some(secs) => format!("{}m", (secs / 60).max(1)),
        None => "Sleep".into(),
    };

    let mut body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap_2()
        .overflow_hidden();

    if !queue.history.is_empty() {
        body = body.child(
            div()
                .flex_shrink_0()
                .px_1()
                .pt_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child("PREVIOUSLY PLAYED"),
        );
        for entry in queue.history.iter().rev().take(2).rev() {
            body = body.child(static_row(entry, true, palette));
        }
    }

    if let Some(cur) = queue.current.as_ref() {
        body = body.child(
            div()
                .flex_shrink_0()
                .px_1()
                .pt_2()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.accent_text)
                .child("NOW PLAYING"),
        );
        body = body.child(
            div()
                .flex_shrink_0()
                .rounded_md()
                .bg(palette.bg_hover)
                .child(static_row(cur, false, palette)),
        );
    }

    body = body.child(
        div()
            .flex_shrink_0()
            .px_1()
            .pt_2()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.text_secondary)
            .child(format!("UP NEXT ({})", queue.upcoming.len())),
    );

    if queue.upcoming.is_empty() {
        body = body.child(
            div()
                .flex_shrink_0()
                .p_3()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("Queue is empty."),
        );
    } else {
        let upcoming_arc: Arc<[QueueEntry]> = Arc::from(queue.upcoming.as_slice());
        let count = upcoming_arc.len();
        let up_list = uniform_list("q-upcoming-list", count, move |range, _, _| {
            range
                .map(|idx| {
                    let entry = &upcoming_arc[idx];
                    let cb_jump = on_jump.clone();
                    let cb_rm = on_remove.clone();
                    let cb_drop = on_move.clone();
                    let cb_up = on_move.clone();
                    let cb_down = on_move.clone();
                    let preview_title = entry.title.clone();

                    div()
                        .id(("q-up", idx))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .w_full()
                        .min_w_0()
                        .h(px(44.0))
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_drag(QueueDrag(idx), move |_, _, _, cx| {
                            let t = preview_title.clone();
                            cx.new(|_| QueueDragPreview { title: t, palette })
                        })
                        .on_drop(move |drag: &QueueDrag, w, cx| {
                            if drag.0 != idx {
                                cb_drop(drag.0, idx, w, cx);
                            }
                        })
                        .on_click(move |_, w, cx| cb_jump(idx, w, cx))
                        .child(icon(IconName::GripVertical, 12.0, palette.text_secondary))
                        .child(artwork_box(entry.artwork_path.as_deref(), 32.0, false, palette))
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
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(palette.text_primary)
                                        .truncate()
                                        .child(entry.title.clone()),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .text_xs()
                                        .text_color(palette.text_secondary)
                                        .truncate()
                                        .child(entry.artist.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_shrink_0()
                                .gap_0p5()
                                .when(idx > 0, |el| {
                                    el.child(small_icon_btn(
                                        ("q-up-mv", idx).into(),
                                        IconName::ArrowUp,
                                        "Move Up",
                                        palette,
                                        move |w, cx| cb_up(idx, idx - 1, w, cx),
                                    ))
                                })
                                .when(idx + 1 < count, |el| {
                                    el.child(small_icon_btn(
                                        ("q-dn-mv", idx).into(),
                                        IconName::ArrowDown,
                                        "Move Down",
                                        palette,
                                        move |w, cx| cb_down(idx, idx + 1, w, cx),
                                    ))
                                })
                                .child(small_icon_btn(
                                    ("q-rm", idx).into(),
                                    IconName::X,
                                    "Remove from Queue",
                                    palette,
                                    move |w, cx| cb_rm(idx, w, cx),
                                )),
                        )
                })
                .collect()
        })
        .size_full()
        .track_scroll(upcoming_scroll);

        body = body.child(
            div()
                .relative()
                .flex_1()
                .min_h(px(100.0))
                .w_full()
                .child(up_list)
                .vertical_scrollbar(upcoming_scroll),
        );
    }

    div()
        .w(px(max_width))
        .h(px(max_height))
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
        .gap_3()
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
                        .child("Queue"),
                )
                .child(
                    div()
                        .id("qp-close")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(22.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.bg_hover))
                        .tooltip(|w, cx| Tooltip::new("Close Queue").build(w, cx))
                        .on_click(move |_, w, cx| on_close(w, cx))
                        .child(icon(IconName::X, 14.0, palette.text_secondary)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_wrap()
                .items_center()
                .justify_between()
                .pb_2()
                .border_b_1()
                .border_color(palette.border_subtle)
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(ctrl_chip("qp-shuf", IconName::Shuffle, None, queue.shuffle, true, "Toggle Shuffle (disables Albums & Radio)", palette, on_shuffle))
                        .child(ctrl_chip(
                            "qp-rep",
                            repeat_icon,
                            Some(queue.repeat.label()),
                            queue.repeat != RepeatMode::Off,
                            true,
                            "Cycle Repeat Mode (Off / All / One)",
                            palette,
                            on_repeat,
                        ))
                        .child(ctrl_chip(
                            "qp-albums",
                            IconName::Disc3,
                            Some("Albums"),
                            queue.play_across_albums,
                            true,
                            "Play Across Albums (sequential, disables Shuffle & Radio)",
                            palette,
                            on_toggle_play_across_albums,
                        ))
                        .child(ctrl_chip(
                            "qp-lr",
                            IconName::Radio,
                            Some("Radio"),
                            local_radio_enabled,
                            true,
                            "Toggle Local Radio (disables Albums & Shuffle)",
                            palette,
                            on_toggle_local_radio,
                        ))
                        .child(
                            div()
                                .id("qp-sleep")
                                .flex()
                                .items_center()
                                .gap_1()
                                .px_2()
                                .h(px(26.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .tooltip(|w, cx| Tooltip::new("Cycle Sleep Timer").build(w, cx))
                                .when(queue.sleep_timer_remaining_secs.is_some(), |el| {
                                    el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
                                })
                                .when(queue.sleep_timer_remaining_secs.is_none(), |el| {
                                    el.bg(palette.bg_sidebar)
                                        .text_color(palette.text_secondary)
                                        .hover(|s| s.bg(palette.bg_hover))
                                })
                                .on_click(move |_, w, cx| on_sleep_cycle(w, cx))
                                .child(icon(
                                    IconName::Clock,
                                    13.0,
                                    if queue.sleep_timer_remaining_secs.is_some() {
                                        rgb(0xFFFFFF)
                                    } else {
                                        palette.text_secondary
                                    },
                                ))
                                .child(sleep_label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(ctrl_chip(
                            "qp-save",
                            IconName::Save,
                            None,
                            false,
                            queue.current.is_some() || !queue.upcoming.is_empty(),
                            "Save Queue as Playlist",
                            palette,
                            on_save_playlist,
                        ))
                        .child(ctrl_chip(
                            "qp-clear",
                            IconName::X,
                            Some("Clear"),
                            false,
                            !queue.upcoming.is_empty(),
                            "Clear Upcoming Queue",
                            palette,
                            on_clear,
                        )),
                ),
        )
        .child(body)
}

fn static_row(entry: &QueueEntry, muted: bool, palette: Palette) -> impl IntoElement {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .w_full()
        .min_w_0()
        .gap_2p5()
        .px_2()
        .py_1p5()
        .when(muted, |el| el.opacity(0.6))
        .child(artwork_box(entry.artwork_path.as_deref(), 32.0, false, palette))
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
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(entry.title.clone()),
                )
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(entry.artist.clone()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(fmt_duration(entry.duration_secs)),
        )
}

#[allow(clippy::too_many_arguments)]
fn ctrl_chip(
    id: &'static str,
    ico: IconName,
    label: Option<&'static str>,
    active: bool,
    enabled: bool,
    tooltip: &'static str,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if active {
        rgb(0xFFFFFF)
    } else {
        palette.text_secondary
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .h(px(26.0))
        .rounded_sm()
        .text_xs()
        .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
        .when(active, |el| el.bg(palette.accent_primary).text_color(fg))
        .when(!active, |el| {
            el.bg(palette.bg_sidebar).text_color(fg)
        })
        .when(enabled, |el| {
            el.cursor_pointer()
                .when(!active, |el| el.hover(|s| s.bg(palette.bg_hover)))
                .on_click(move |_, w, cx| on_click(w, cx))
        })
        .when(!enabled, |el| el.opacity(0.4))
        .child(icon(ico, 13.0, fg))
        .when_some(label, |el, text| el.child(text))
}

fn small_icon_btn(
    id: ElementId,
    ico: IconName,
    tooltip: &'static str,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(22.0))
        .rounded_sm()
        .cursor_pointer()
        .hover(|s| s.bg(palette.bg_sidebar))
        .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
        .on_click(move |_, w, cx| {
            cx.stop_propagation();
            on_click(w, cx);
        })
        .child(icon(ico, 12.0, palette.text_secondary))
}
