use crate::theme::Palette;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

fn fmt_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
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
    on_seek: impl Fn(f64, &mut Window, &mut App) + 'static,
    on_hover: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let ratio = if duration_secs > 0.0 {
        (position_secs / duration_secs).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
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

    let cv = canvas(
        move |bounds, _, _| {
            bounds_pre.set(bounds);
        },
        move |bounds, _, window, _| {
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

            if let Some(hr) = hover_ratio {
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
            let b = bounds_down.get();
            let w = f32::from(b.size.width);
            if w > 1.0 && duration_secs > 0.0 {
                let r = ((f32::from(ev.position.x) - f32::from(b.origin.x)) / w).clamp(0.0, 1.0);
                on_seek(r as f64 * duration_secs, window, cx);
            }
        })
        .on_mouse_move(move |ev, window, cx| {
            let b = bounds_move.get();
            let w = f32::from(b.size.width);
            if w > 1.0 && duration_secs > 0.0 {
                let r = ((f32::from(ev.position.x) - f32::from(b.origin.x)) / w).clamp(0.0, 1.0);
                on_hover(Some(r), window, cx);
            }
        })
        .on_hover(move |hovered, window, cx| {
            if !hovered {
                on_hover_leave(None, window, cx);
            }
        })
        .child(cv)
        .children(hover_ratio.filter(|_| duration_secs > 0.0).map(|hr| {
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
