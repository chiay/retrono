use crate::theme::Palette;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

fn fmt_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn seek_ratio_from_x(pos_x: f32, bounds: Bounds<Pixels>) -> Option<f32> {
    let w = f32::from(bounds.size.width);
    if w <= 1.0 {
        return None;
    }
    Some(((pos_x - f32::from(bounds.origin.x)) / w).clamp(0.0, 1.0))
}

fn effective_seek_ratio(position_secs: f64, duration_secs: f64, scrub_ratio: Option<f32>) -> f32 {
    if let Some(sr) = scrub_ratio {
        return sr.clamp(0.0, 1.0);
    }
    if duration_secs > 0.0 {
        (position_secs / duration_secs).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_waveform_seekbar(
    id: &'static str,
    waveform: Arc<[u8]>,
    position_secs: f64,
    duration_secs: f64,
    height_px: f32,
    tooltip_top_px: f32,
    palette: Palette,
    hover_ratio: Option<f32>,
    scrub_ratio: Option<f32>,
    on_seek: impl Fn(f64, &mut Window, &mut App) + Clone + 'static,
    on_scrub: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
    on_hover: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let ratio = effective_seek_ratio(position_secs, duration_secs, scrub_ratio);
    let preview_ratio = scrub_ratio.or(hover_ratio);
    let wf = waveform;
    let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let bounds_pre = bounds_cell.clone();
    let bounds_down = bounds_cell.clone();
    let bounds_move = bounds_cell;

    let accent = palette.accent_primary;
    let unplayed = rgba(
        ((palette.text_secondary.r * 255.0) as u32) << 24
            | ((palette.text_secondary.g * 255.0) as u32) << 16
            | ((palette.text_secondary.b * 255.0) as u32) << 8
            | 0x60,
    );
    let playhead_color = palette.text_primary;
    let on_hover_leave = on_hover.clone();
    let on_scrub_down = on_scrub.clone();
    let on_scrub_move_win = on_scrub.clone();
    let on_scrub_up_win = on_scrub;
    let on_seek_move_win = on_seek.clone();
    let on_seek_up_win = on_seek;

    let cv = canvas(
        move |bounds, _, _| {
            bounds_pre.set(bounds);
        },
        move |bounds, _, window, _| {
            if let Some(cur_sr) = scrub_ratio {
                if duration_secs > 0.0 {
                    let on_scrub_m = on_scrub_move_win.clone();
                    let on_seek_m = on_seek_move_win.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        if ev.pressed_button != Some(MouseButton::Left) {
                            on_scrub_m(None, window, cx);
                            on_seek_m(cur_sr.clamp(0.0, 1.0) as f64 * duration_secs, window, cx);
                        } else if let Some(r) = seek_ratio_from_x(f32::from(ev.position.x), bounds) {
                            on_scrub_m(Some(r), window, cx);
                        }
                    });
                    let on_scrub_u = on_scrub_up_win.clone();
                    let on_seek_u = on_seek_up_win.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                            let r = seek_ratio_from_x(f32::from(ev.position.x), bounds)
                                .unwrap_or(cur_sr)
                                .clamp(0.0, 1.0);
                            on_scrub_u(None, window, cx);
                            on_seek_u(r as f64 * duration_secs, window, cx);
                        }
                    });
                }
            }

            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 2.0 || h <= 2.0 {
                return;
            }
            let mid_y = f32::from(bounds.origin.y) + h * 0.5;
            let origin_x = f32::from(bounds.origin.x);

            if wf.is_empty() {
                let bar_h = 4.0f32.min(h);
                let top = mid_y - bar_h * 0.5;
                window.paint_quad(
                    fill(
                        Bounds::new(point(px(origin_x), px(top)), size(px(w), px(bar_h))),
                        unplayed,
                    )
                    .corner_radii(px(bar_h * 0.5)),
                );
                if ratio > 0.0 {
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(px(origin_x), px(top)),
                                size(px((w * ratio).max(2.0)), px(bar_h)),
                            ),
                            accent,
                        )
                        .corner_radii(px(bar_h * 0.5)),
                    );
                }
            } else {
                let stride = 3.0f32;
                let bar_w = 2.0f32;
                let count = (w / stride).floor().max(1.0) as usize;
                let bins = wf.len();
                for i in 0..count {
                    let b0 = (i * bins) / count;
                    let b1 = (((i + 1) * bins) / count).max(b0 + 1).min(bins);
                    let peak = wf[b0..b1].iter().copied().max().unwrap_or(0) as f32 / 255.0;
                    let bar_h = (peak * (h - 2.0)).max(2.0);
                    let x = origin_x + i as f32 * stride;
                    let frac = (i as f32 + 0.5) / count as f32;
                    let color = if frac <= ratio { accent } else { unplayed };
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(px(x), px(mid_y - bar_h * 0.5)),
                                size(px(bar_w), px(bar_h)),
                            ),
                            color,
                        )
                        .corner_radii(px(1.0)),
                    );
                }
            }

            if let Some(hr) = preview_ratio {
                let hx = origin_x + w * hr.clamp(0.0, 1.0);
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(hx - 0.5), bounds.origin.y),
                        size(px(1.5), bounds.size.height),
                    ),
                    playhead_color,
                ));
            }
        },
    )
    .size_full();

    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .flex_1()
        .min_w_0()
        .h(px(height_px))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            if duration_secs > 0.0 {
                if let Some(r) = seek_ratio_from_x(f32::from(ev.position.x), bounds_down.get()) {
                    cx.stop_propagation();
                    on_scrub_down(Some(r), window, cx);
                }
            }
        })
        .on_mouse_move(move |ev, window, cx| {
            if scrub_ratio.is_some() {
                return;
            }
            if duration_secs > 0.0 {
                if let Some(r) = seek_ratio_from_x(f32::from(ev.position.x), bounds_move.get()) {
                    on_hover(Some(r), window, cx);
                }
            }
        })
        .on_hover(move |hovered, window, cx| {
            if !hovered {
                on_hover_leave(None, window, cx);
            }
        })
        .child(cv)
        .children(preview_ratio.filter(|_| duration_secs > 0.0).map(|hr| {
            let secs = hr.clamp(0.0, 1.0) as f64 * duration_secs;
            let pct = (hr.clamp(0.12, 0.88)) * 100.0;
            div()
                .absolute()
                .top(px(tooltip_top_px))
                .left(relative(pct / 100.0))
                .ml(px(-20.0))
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .shadow_md()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_popover)
                .text_xs()
                .text_color(palette.text_primary)
                .child(fmt_time(secs))
        }))
}

#[cfg(test)]
mod tests {
    use super::{effective_seek_ratio, seek_ratio_from_x};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn seek_ratio_clamps_outside_bounds() {
        let bounds = Bounds::new(point(px(100.0), px(0.0)), size(px(200.0), px(24.0)));
        assert_eq!(seek_ratio_from_x(50.0, bounds), Some(0.0));
        assert_eq!(seek_ratio_from_x(100.0, bounds), Some(0.0));
        assert!((seek_ratio_from_x(200.0, bounds).unwrap() - 0.5).abs() < 1e-5);
        assert_eq!(seek_ratio_from_x(300.0, bounds), Some(1.0));
        assert_eq!(seek_ratio_from_x(450.0, bounds), Some(1.0));

        let tiny = Bounds::new(point(px(0.0), px(0.0)), size(px(0.5), px(24.0)));
        assert_eq!(seek_ratio_from_x(10.0, tiny), None);
    }

    #[test]
    fn effective_seek_ratio_prefers_scrub_over_position() {
        assert!((effective_seek_ratio(30.0, 120.0, None) - 0.25).abs() < 1e-5);
        assert!((effective_seek_ratio(30.0, 120.0, Some(0.75)) - 0.75).abs() < 1e-5);
        assert_eq!(effective_seek_ratio(30.0, 120.0, Some(1.5)), 1.0);
        assert_eq!(effective_seek_ratio(30.0, 0.0, None), 0.0);
    }
}
