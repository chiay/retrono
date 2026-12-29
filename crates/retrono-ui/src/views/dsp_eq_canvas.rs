use crate::theme::Palette;
use gpui_kit::*;
use retrono_core::PeQBand;
use retrono_dsp::biquad::combined_response_db;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct EqCurveCache {
    bands: Vec<PeQBand>,
    preamp_bits: u64,
    cols: usize,
    ratios: Vec<f32>,
}

thread_local! {
    static EQ_CURVE_CACHE: RefCell<EqCurveCache> = const {
        RefCell::new(EqCurveCache {
            bands: Vec::new(),
            preamp_bits: 0,
            cols: 0,
            ratios: Vec::new(),
        })
    };
}

const MIN_FREQ: f64 = 20.0;
const MAX_FREQ: f64 = 20_000.0;
const GAIN_SPAN_DB: f64 = 36.0; // -18..+18 dB
const GRID_FREQS: &[f64] = &[50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0];
const GRID_DBS: &[f64] = &[-12.0, -6.0, 0.0, 6.0, 12.0];

fn freq_to_ratio(freq: f64) -> f32 {
    let ratio = (freq.clamp(MIN_FREQ, MAX_FREQ) / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln();
    ratio.clamp(0.0, 1.0) as f32
}

fn ratio_to_freq(ratio: f32) -> f64 {
    MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(ratio.clamp(0.0, 1.0) as f64)
}

fn db_to_ratio(db: f64) -> f32 {
    (0.5 - db / GAIN_SPAN_DB).clamp(0.0, 1.0) as f32
}

fn ratio_to_db(ratio: f32) -> f64 {
    ((0.5 - ratio.clamp(0.0, 1.0) as f64) * GAIN_SPAN_DB).clamp(-18.0, 18.0)
}

fn eq_coords_from_point(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> Option<(f64, f64)> {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 1.0 || h <= 1.0 {
        return None;
    }
    let rx = ((f32::from(pos.x) - f32::from(bounds.origin.x)) / w).clamp(0.0, 1.0);
    let ry = ((f32::from(pos.y) - f32::from(bounds.origin.y)) / h).clamp(0.0, 1.0);
    Some((ratio_to_freq(rx), ratio_to_db(ry)))
}

#[allow(clippy::too_many_arguments)]
pub fn render_eq_canvas(
    bands: &[PeQBand],
    preamp_db: f64,
    selected_band: usize,
    dragging_band: Option<usize>,
    palette: Palette,
    on_select: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_drag_state: impl Fn(Option<usize>, &mut Window, &mut App) + Clone + 'static,
    on_move_band: impl Fn(usize, f64, f64, &mut Window, &mut App) + Clone + 'static,
    on_scroll_q: impl Fn(usize, f64, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let bands_rc: Rc<[PeQBand]> = Rc::from(bands);
    let bands_hit = bands_rc.clone();
    let bands_q = bands_rc.clone();
    let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let bounds_pre = bounds_cell.clone();
    let bounds_down = bounds_cell;
    let on_drag_move_end = on_drag_state.clone();
    let on_drag_up_win = on_drag_state.clone();
    let on_move_win = on_move_band.clone();

    let accent = palette.accent_primary;
    let fill_col = rgba(
        ((accent.r * 255.0) as u32) << 24
            | ((accent.g * 255.0) as u32) << 16
            | ((accent.b * 255.0) as u32) << 8
            | 0x38,
    );
    let grid_col = palette.border_subtle;
    let zero_col = rgba(
        ((palette.text_secondary.r * 255.0) as u32) << 24
            | ((palette.text_secondary.g * 255.0) as u32) << 16
            | ((palette.text_secondary.b * 255.0) as u32) << 8
            | 0x70,
    );
    let node_text = palette.text_primary;

    let cv = canvas(
        move |bounds, _, _| {
            bounds_pre.set(bounds);
        },
        move |bounds, _, window, _| {
            if let Some(idx) = dragging_band {
                let on_move_cb = on_move_win.clone();
                let on_end_cb = on_drag_move_end.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if ev.pressed_button != Some(MouseButton::Left) {
                        on_end_cb(None, window, cx);
                    } else if let Some((freq, db)) = eq_coords_from_point(ev.position, bounds) {
                        on_move_cb(idx, freq, db, window, cx);
                    }
                });
                let on_up_cb = on_drag_up_win.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        on_up_cb(None, window, cx);
                    }
                });
            }

            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 4.0 || h <= 4.0 {
                return;
            }
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);

            // Logarithmic vertical frequency grid
            for &freq in GRID_FREQS {
                let x = ox + freq_to_ratio(freq) * w;
                window.paint_quad(fill(
                    Bounds::new(point(px(x), px(oy)), size(px(1.0), px(h))),
                    grid_col,
                ));
            }
            // Horizontal dB grid
            for &db in GRID_DBS {
                let y = oy + db_to_ratio(db) * h;
                let col = if db.abs() < 0.01 { zero_col } else { grid_col };
                window.paint_quad(fill(
                    Bounds::new(point(px(ox), px(y)), size(px(w), px(1.0))),
                    col,
                ));
            }

            // Combined frequency response curve + shaded area (memoized by bands, preamp_db, and width)
            let zero_y = oy + h * 0.5;
            let step = 2.0f32;
            let cols = (w / step).floor().max(1.0) as usize;
            let preamp_bits = preamp_db.to_bits();
            EQ_CURVE_CACHE.with(|cell| {
                let mut cache = cell.borrow_mut();
                if cache.cols != cols || cache.preamp_bits != preamp_bits || cache.bands != *bands_rc {
                    cache.bands.clear();
                    cache.bands.extend_from_slice(&bands_rc);
                    cache.preamp_bits = preamp_bits;
                    cache.cols = cols;
                    cache.ratios.clear();
                    cache.ratios.reserve(cols);
                    for i in 0..cols {
                        let rx = (i as f32 + 0.5) / cols as f32;
                        let freq = ratio_to_freq(rx);
                        let db = combined_response_db(&bands_rc, preamp_db, freq, 48_000.0);
                        cache.ratios.push(db_to_ratio(db));
                    }
                }
                for (i, &ry) in cache.ratios.iter().enumerate() {
                    let y = oy + ry * h;
                    let x = ox + i as f32 * step;

                    let (top, bar_h) = if y < zero_y {
                        (y, (zero_y - y).max(1.0))
                    } else {
                        (zero_y, (y - zero_y).max(1.0))
                    };
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(top)), size(px(step), px(bar_h))),
                        fill_col,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(y - 1.25)), size(px(step + 0.5), px(2.5))),
                        accent,
                    ));
                }
            });

            // Band handle nodes
            for (idx, band) in bands_rc.iter().enumerate() {
                if !band.enabled {
                    continue;
                }
                let x = ox + freq_to_ratio(band.freq_hz) * w;
                let y = oy + db_to_ratio(band.gain_db) * h;
                let is_sel = idx == selected_band;
                let r = if is_sel { 7.5f32 } else { 5.5f32 };
                window.paint_quad(
                    fill(
                        Bounds::new(point(px(x - r), px(y - r)), size(px(r * 2.0), px(r * 2.0))),
                        if is_sel { accent } else { node_text },
                    )
                    .corner_radii(px(r)),
                );
                if is_sel {
                    let inner = 3.0f32;
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(px(x - inner), px(y - inner)),
                                size(px(inner * 2.0), px(inner * 2.0)),
                            ),
                            rgb(0xFFFFFF),
                        )
                        .corner_radii(px(inner)),
                    );
                }
            }
        },
    )
    .size_full();

    let on_drag_down = on_drag_state;
    let on_move_down = on_move_band;
    div()
        .id("dsp-eq-canvas")
        .relative()
        .w_full()
        .h(px(210.0))
        .rounded_lg()
        .bg(palette.bg_sidebar)
        .border_1()
        .border_color(palette.border_subtle)
        .overflow_hidden()
        .cursor_crosshair()
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let b = bounds_down.get();
            let w = f32::from(b.size.width);
            let h = f32::from(b.size.height);
            if w <= 1.0 || h <= 1.0 {
                return;
            }
            let mx = f32::from(ev.position.x) - f32::from(b.origin.x);
            let my = f32::from(ev.position.y) - f32::from(b.origin.y);
            let mut best: Option<(usize, f32)> = None;
            for (idx, band) in bands_hit.iter().enumerate() {
                let bx = freq_to_ratio(band.freq_hz) * w;
                let by = db_to_ratio(band.gain_db) * h;
                let d = ((mx - bx).powi(2) + (my - by).powi(2)).sqrt();
                if d < 18.0 && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((idx, d));
                }
            }
            if let Some((idx, _)) = best {
                on_select(idx, window, cx);
                on_drag_down(Some(idx), window, cx);
            } else if let Some((freq, db)) = eq_coords_from_point(ev.position, b) {
                if selected_band < bands_hit.len() {
                    on_move_down(selected_band, freq, db, window, cx);
                    on_drag_down(Some(selected_band), window, cx);
                }
            }
        })
        .on_scroll(move |ev, window, cx| {
            if let Some(band) = bands_q.get(selected_band) {
                let dy = match ev.delta {
                    ScrollDelta::Lines(p) => p.y,
                    ScrollDelta::Pixels(p) => f32::from(p.y) / 20.0,
                };
                if dy.abs() > 0.01 {
                    cx.stop_propagation();
                    let next_q = (band.q + dy as f64 * 0.15).clamp(0.2, 12.0);
                    on_scroll_q(selected_band, next_q, window, cx);
                }
            }
        })
        .child(cv)
        .child(
            div()
                .absolute()
                .bottom_1()
                .left_2()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("20 Hz"),
        )
        .child(
            div()
                .absolute()
                .bottom_1()
                .right_2()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("20 kHz"),
        )
        .child(
            div()
                .absolute()
                .top_1()
                .left_2()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("+18 dB"),
        )
        .child(
            div()
                .absolute()
                .bottom_6()
                .left_2()
                .text_xs()
                .text_color(palette.text_secondary)
                .child("-18 dB"),
        )
}

#[cfg(test)]
mod tests {
    use super::eq_coords_from_point;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn eq_coords_clamp_outside_canvas_bounds() {
        let bounds = Bounds::new(point(px(50.0), px(100.0)), size(px(400.0), px(200.0)));

        let (f_min, db_max) = eq_coords_from_point(point(px(0.0), px(10.0)), bounds).unwrap();
        assert!((f_min - 20.0).abs() < 1e-6);
        assert!((db_max - 18.0).abs() < 1e-6);

        let (f_max, db_min) = eq_coords_from_point(point(px(900.0), px(500.0)), bounds).unwrap();
        assert!((f_max - 20_000.0).abs() < 1e-4);
        assert!((db_min - (-18.0)).abs() < 1e-6);

        let (f_mid, db_mid) = eq_coords_from_point(point(px(250.0), px(200.0)), bounds).unwrap();
        assert!((f_mid - (20.0_f64 * 20_000.0).sqrt()).abs() < 0.1);
        assert!(db_mid.abs() < 1e-6);

        let zero = Bounds::new(point(px(0.0), px(0.0)), size(px(0.0), px(0.0)));
        assert!(eq_coords_from_point(point(px(10.0), px(10.0)), zero).is_none());
    }
}
