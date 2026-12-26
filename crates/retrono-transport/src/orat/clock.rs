use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Adjustable, Async, FixedAsync, PolynomialDegree, Resampler};
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::Instant;

fn epoch() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

pub fn monotonic_ns() -> u64 {
    epoch().elapsed().as_nanos() as u64
}

#[derive(Debug, Clone, Copy)]
struct ClockSample {
    rtt_ns: u64,
    offset_ns: i64,
    t4_ns: u64,
}

/// NTP-style 4-timestamp clock offset and drift estimator keeping minimum-RTT samples.
pub struct ClockSyncEstimator {
    window: VecDeque<ClockSample>,
    max_window: usize,
    offset_ns: i64,
    drift_ppm: f64,
    prev_best: Option<(u64, i64)>,
}

impl Default for ClockSyncEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl ClockSyncEstimator {
    pub fn new() -> Self {
        Self {
            window: VecDeque::with_capacity(16),
            max_window: 16,
            offset_ns: 0,
            drift_ppm: 0.0,
            prev_best: None,
        }
    }

    pub fn record(&mut self, t1_ns: u64, t2_ns: u64, t3_ns: u64, t4_ns: u64) {
        let total = t4_ns.saturating_sub(t1_ns);
        let remote = t3_ns.saturating_sub(t2_ns);
        let rtt_ns = total.saturating_sub(remote);
        // offset = ((t2 - t1) + (t3 - t4)) / 2 (remote_clock - local_clock)
        let d1 = t2_ns as i128 - t1_ns as i128;
        let d2 = t3_ns as i128 - t4_ns as i128;
        let offset_ns = ((d1 + d2) / 2) as i64;

        if self.window.len() == self.max_window {
            self.window.pop_front();
        }
        self.window.push_back(ClockSample {
            rtt_ns,
            offset_ns,
            t4_ns,
        });

        let Some(best) = self.window.iter().min_by_key(|s| s.rtt_ns).copied() else {
            return;
        };

        if self.window.len() == 1 {
            self.offset_ns = best.offset_ns;
        } else {
            let alpha = 0.25;
            self.offset_ns = ((1.0 - alpha) * self.offset_ns as f64
                + alpha * best.offset_ns as f64)
                .round() as i64;
        }

        if let Some((pt, poff)) = self.prev_best {
            let dt = best.t4_ns.saturating_sub(pt);
            if dt > 250_000_000 {
                let raw_ppm = (best.offset_ns - poff) as f64 / (dt as f64) * 1_000_000.0;
                self.drift_ppm = (self.drift_ppm * 0.7 + raw_ppm * 0.3).clamp(-500.0, 500.0);
                self.prev_best = Some((best.t4_ns, best.offset_ns));
            }
        } else {
            self.prev_best = Some((best.t4_ns, best.offset_ns));
        }
    }

    pub fn offset_ns(&self) -> i64 {
        self.offset_ns
    }

    pub fn offset_us(&self) -> i64 {
        self.offset_ns / 1_000
    }

    pub fn drift_ppm(&self) -> f64 {
        self.drift_ppm
    }
}

const DRIFT_CHUNK: usize = 256;

/// Asynchronous polynomial resampler for sub-millisecond multi-room drift compensation.
pub struct DriftCompensator {
    channels: usize,
    resampler: Option<Async<f64>>,
    ratio: f64,
    integral: f64,
    in_f64: Vec<f64>,
    out_f64: Vec<f64>,
    fifo: Vec<f64>,
}

impl DriftCompensator {
    pub fn new(channels: usize) -> Self {
        let ch = channels.max(1);
        let resampler = Async::<f64>::new_poly(
            1.0,
            1.01,
            PolynomialDegree::Cubic,
            DRIFT_CHUNK,
            ch,
            FixedAsync::Input,
        )
        .ok();
        let out_max = resampler
            .as_ref()
            .map(|r| r.output_frames_max() * ch)
            .unwrap_or(DRIFT_CHUNK * ch * 2);
        Self {
            channels: ch,
            resampler,
            ratio: 1.0,
            integral: 0.0,
            in_f64: vec![0.0; DRIFT_CHUNK * ch],
            out_f64: vec![0.0; out_max],
            fifo: Vec::with_capacity(DRIFT_CHUNK * ch * 4),
        }
    }

    pub fn current_ratio(&self) -> f64 {
        self.ratio
    }

    /// Update PI loop ratio from phase error in microseconds (positive = slave behind, speed up output slightly -> smaller ratio).
    pub fn update_error_us(&mut self, error_us: f64) -> f64 {
        let kp = 2.0e-7;
        let ki = 1.0e-8;
        self.integral = (self.integral + error_us).clamp(-50_000.0, 50_000.0);
        // Increasing ratio produces more frames (slows clock); decreasing trims lag.
        let adj = -(kp * error_us + ki * self.integral);
        self.ratio = (1.0 + adj).clamp(0.998, 1.002);
        if let Some(rs) = self.resampler.as_mut() {
            let _ = rs.set_resample_ratio_relative(self.ratio, true);
        }
        self.ratio
    }

    pub fn is_bypass(&self, error_us: f64) -> bool {
        error_us.abs() < 50.0 && (self.ratio - 1.0).abs() < 1e-6
    }

    pub fn process_i32(&mut self, input: &[i32], error_us: f64, out: &mut Vec<i32>) {
        out.clear();
        if self.is_bypass(error_us) {
            out.extend_from_slice(input);
            return;
        }
        self.update_error_us(error_us);
        let Some(rs) = self.resampler.as_mut() else {
            out.extend_from_slice(input);
            return;
        };
        let ch = self.channels;
        let scale = i32::MAX as f64 + 1.0;
        self.fifo.extend(input.iter().map(|&s| s as f64 / scale));

        let need_frames = DRIFT_CHUNK;
        let need_samples = need_frames * ch;
        while self.fifo.len() >= need_samples {
            self.in_f64[..need_samples].copy_from_slice(&self.fifo[..need_samples]);
            self.fifo.drain(..need_samples);
            let out_cap_frames = rs.output_frames_next();
            let out_cap_samples = out_cap_frames * ch;
            if self.out_f64.len() < out_cap_samples {
                self.out_f64.resize(out_cap_samples, 0.0);
            }
            if let (Ok(in_ad), Ok(mut out_ad)) = (
                InterleavedSlice::new(&self.in_f64[..need_samples], ch, need_frames),
                InterleavedSlice::new_mut(&mut self.out_f64[..out_cap_samples], ch, out_cap_frames),
            ) {
                if let Ok((_, written)) = rs.process_into_buffer(&in_ad, &mut out_ad, None) {
                    out.extend(
                        self.out_f64[..written * ch]
                            .iter()
                            .map(|&s| (s * scale).clamp(i32::MIN as f64, i32::MAX as f64).round() as i32),
                    );
                }
            }
        }
    }

    pub fn flush_i32(&mut self, out: &mut Vec<i32>) {
        out.clear();
        if self.fifo.is_empty() {
            return;
        }
        let ch = self.channels.max(1);
        let scale = i32::MAX as f64 + 1.0;
        if let Some(rs) = self.resampler.as_mut() {
            let need_frames = DRIFT_CHUNK;
            let need_samples = need_frames * ch;
            let rem_frames = (self.fifo.len() / ch).min(need_frames);
            if rem_frames > 0 {
                let take = rem_frames * ch;
                self.in_f64[..take].copy_from_slice(&self.fifo[..take]);
                self.in_f64[take..need_samples].fill(0.0);
                let out_cap_frames = rs.output_frames_next();
                let out_cap_samples = out_cap_frames * ch;
                if self.out_f64.len() < out_cap_samples {
                    self.out_f64.resize(out_cap_samples, 0.0);
                }
                let idx = rubato::Indexing::new().partial_len(rem_frames);
                if let (Ok(in_ad), Ok(mut out_ad)) = (
                    InterleavedSlice::new(&self.in_f64[..need_samples], ch, need_frames),
                    InterleavedSlice::new_mut(&mut self.out_f64[..out_cap_samples], ch, out_cap_frames),
                ) {
                    if let Ok((_, written)) = rs.process_into_buffer(&in_ad, &mut out_ad, Some(&idx)) {
                        out.extend(
                            self.out_f64[..written * ch]
                                .iter()
                                .map(|&s| (s * scale).clamp(i32::MIN as f64, i32::MAX as f64).round() as i32),
                        );
                    }
                }
            }
        } else {
            out.extend(
                self.fifo
                    .iter()
                    .map(|&s| (s * scale).clamp(i32::MIN as f64, i32::MAX as f64).round() as i32),
            );
        }
        self.fifo.clear();
    }
}
