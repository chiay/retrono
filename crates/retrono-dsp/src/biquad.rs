use retrono_core::{PeQBand, PeQFilterType};
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl BiquadCoeffs {
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// Standard RBJ Audio EQ Cookbook coefficients normalized to `a0 = 1.0`.
    pub fn from_band(band: &PeQBand, sample_rate: f64) -> Self {
        if !band.enabled || sample_rate <= 0.0 {
            return Self::IDENTITY;
        }
        let nyquist = sample_rate * 0.495;
        let f0 = band.freq_hz.clamp(5.0, nyquist);
        let q = band.q.clamp(0.05, 40.0);
        let gain_db = band.gain_db.clamp(-36.0, 36.0);
        let a = 10_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);

        let (b0, b1, b2, a0, a1, a2) = match band.filter_type {
            PeQFilterType::Bell => {
                if gain_db.abs() < 1e-6 {
                    return Self::IDENTITY;
                }
                (
                    1.0 + alpha * a,
                    -2.0 * cos_w0,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos_w0,
                    1.0 - alpha / a,
                )
            }
            PeQFilterType::LowShelf => {
                if gain_db.abs() < 1e-6 {
                    return Self::IDENTITY;
                }
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                    (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
            PeQFilterType::HighShelf => {
                if gain_db.abs() < 1e-6 {
                    return Self::IDENTITY;
                }
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                    (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
            PeQFilterType::LowPass => (
                (1.0 - cos_w0) * 0.5,
                1.0 - cos_w0,
                (1.0 - cos_w0) * 0.5,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
            PeQFilterType::HighPass => (
                (1.0 + cos_w0) * 0.5,
                -(1.0 + cos_w0),
                (1.0 + cos_w0) * 0.5,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
            PeQFilterType::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha),
            PeQFilterType::Notch => (
                1.0,
                -2.0 * cos_w0,
                1.0,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
            PeQFilterType::AllPass => (
                1.0 - alpha,
                -2.0 * cos_w0,
                1.0 + alpha,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
        };

        let inv_a0 = 1.0 / a0;
        Self {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
        }
    }

    pub fn butterworth_2nd(freq_hz: f64, sample_rate: f64, is_highpass: bool) -> Self {
        let band = PeQBand {
            enabled: true,
            filter_type: if is_highpass {
                PeQFilterType::HighPass
            } else {
                PeQFilterType::LowPass
            },
            freq_hz,
            gain_db: 0.0,
            q: std::f64::consts::FRAC_1_SQRT_2,
            channel: retrono_core::PeQChannel::Both,
        };
        Self::from_band(&band, sample_rate)
    }

    /// Evaluates complex frequency response `(re, im)` of `H(e^(j*w))`.
    pub fn complex_response(&self, freq_hz: f64, sample_rate: f64) -> (f64, f64) {
        let w = 2.0 * PI * freq_hz / sample_rate;
        let c1 = w.cos();
        let s1 = -w.sin();
        let c2 = (2.0 * w).cos();
        let s2 = -(2.0 * w).sin();

        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = self.b1 * s1 + self.b2 * s2;
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = self.a1 * s1 + self.a2 * s2;
        let denom = (dr * dr + di * di).max(1e-30);
        ((nr * dr + ni * di) / denom, (ni * dr - nr * di) / denom)
    }

    pub fn magnitude_db(&self, freq_hz: f64, sample_rate: f64) -> f64 {
        let (re, im) = self.complex_response(freq_hz, sample_rate);
        let mag = (re * re + im * im).sqrt().max(1e-12);
        20.0 * mag.log10()
    }
}

pub fn combined_response_db(
    bands: &[PeQBand],
    preamp_db: f64,
    freq_hz: f64,
    sample_rate: f64,
) -> f64 {
    let mut total_db = preamp_db;
    for band in bands {
        if band.enabled {
            total_db += BiquadCoeffs::from_band(band, sample_rate).magnitude_db(freq_hz, sample_rate);
        }
    }
    total_db
}

const RAMP_SAMPLES: usize = 256;

/// Transposed Direct Form II biquad with per-sample coefficient ramping for click-free live edits.
#[derive(Debug, Clone)]
pub struct RampedBiquad {
    cur: BiquadCoeffs,
    target: BiquadCoeffs,
    step: BiquadCoeffs,
    ramp_remaining: usize,
    states: Vec<(f64, f64)>,
}

impl RampedBiquad {
    pub fn new(target: BiquadCoeffs, channels: usize) -> Self {
        Self {
            cur: target,
            target,
            step: BiquadCoeffs {
                b0: 0.0,
                b1: 0.0,
                b2: 0.0,
                a1: 0.0,
                a2: 0.0,
            },
            ramp_remaining: 0,
            states: vec![(0.0, 0.0); channels.max(1)],
        }
    }

    pub fn set_target(&mut self, target: BiquadCoeffs) {
        if self.target == target {
            return;
        }
        self.target = target;
        let inv = 1.0 / RAMP_SAMPLES as f64;
        self.step = BiquadCoeffs {
            b0: (target.b0 - self.cur.b0) * inv,
            b1: (target.b1 - self.cur.b1) * inv,
            b2: (target.b2 - self.cur.b2) * inv,
            a1: (target.a1 - self.cur.a1) * inv,
            a2: (target.a2 - self.cur.a2) * inv,
        };
        self.ramp_remaining = RAMP_SAMPLES;
    }

    /// Snaps coefficients immediately and clears filter memory (used on sample-rate or filter-type changes).
    pub fn snap_and_reset(&mut self, target: BiquadCoeffs) {
        self.cur = target;
        self.target = target;
        self.step = BiquadCoeffs {
            b0: 0.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        };
        self.ramp_remaining = 0;
        self.reset_state();
    }

    #[inline]
    fn tick_coeffs(&mut self) -> BiquadCoeffs {
        if self.ramp_remaining > 0 {
            self.ramp_remaining -= 1;
            if self.ramp_remaining == 0 {
                self.cur = self.target;
            } else {
                self.cur.b0 += self.step.b0;
                self.cur.b1 += self.step.b1;
                self.cur.b2 += self.step.b2;
                self.cur.a1 += self.step.a1;
                self.cur.a2 += self.step.a2;
            }
        }
        self.cur
    }

    pub fn ensure_channels(&mut self, channels: usize) {
        if self.states.len() != channels.max(1) {
            self.states.resize(channels.max(1), (0.0, 0.0));
        }
    }

    pub fn process_interleaved(
        &mut self,
        samples: &mut [f64],
        channels: usize,
        channel_mask: retrono_core::PeQChannel,
    ) {
        self.ensure_channels(channels);
        let ch_count = channels.max(1);
        for frame in samples.chunks_exact_mut(ch_count) {
            let c = self.tick_coeffs();
            for (ch, x_ref) in frame.iter_mut().enumerate() {
                let active = match channel_mask {
                    retrono_core::PeQChannel::Both => true,
                    retrono_core::PeQChannel::Left => ch == 0,
                    retrono_core::PeQChannel::Right => ch == 1,
                };
                if !active {
                    continue;
                }
                let x = *x_ref;
                let (z1, z2) = &mut self.states[ch];
                let y = c.b0 * x + *z1;
                *z1 = c.b1 * x - c.a1 * y + *z2;
                *z2 = c.b2 * x - c.a2 * y;
                // Flush subnormals to zero for steady-state CPU stability.
                if z1.abs() < 1e-24 {
                    *z1 = 0.0;
                }
                if z2.abs() < 1e-24 {
                    *z2 = 0.0;
                }
                *x_ref = y;
            }
        }
    }

    pub fn reset_state(&mut self) {
        for s in &mut self.states {
            *s = (0.0, 0.0);
        }
    }
}
