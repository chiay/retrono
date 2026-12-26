use retrono_core::{CrossfeedConfig, CrossfeedPreset};
use std::f64::consts::PI;

/// BS2B-style 1st-order crossfeed network (high-shelf direct path + low-pass cross-channel feed).
#[derive(Debug, Clone)]
pub struct CrossfeedStage {
    sample_rate: u32,
    cutoff_hz: f64,
    feed_db: f64,
    a0_lo: f64,
    b1_lo: f64,
    a0_hi: f64,
    a1_hi: f64,
    b1_hi: f64,
    lo_l: f64,
    lo_r: f64,
    hi_in_l: f64,
    hi_in_r: f64,
    hi_out_l: f64,
    hi_out_r: f64,
}

impl Default for CrossfeedStage {
    fn default() -> Self {
        let mut s = Self {
            sample_rate: 0,
            cutoff_hz: 700.0,
            feed_db: 4.5,
            a0_lo: 0.0,
            b1_lo: 0.0,
            a0_hi: 1.0,
            a1_hi: 0.0,
            b1_hi: 0.0,
            lo_l: 0.0,
            lo_r: 0.0,
            hi_in_l: 0.0,
            hi_in_r: 0.0,
            hi_out_l: 0.0,
            hi_out_r: 0.0,
        };
        s.configure(48_000, &CrossfeedConfig::default());
        s
    }
}

impl CrossfeedStage {
    pub fn configure(&mut self, sample_rate: u32, cfg: &CrossfeedConfig) {
        let (fc, feed) = match cfg.preset {
            CrossfeedPreset::Custom => (cfg.cutoff_hz.clamp(200.0, 2000.0), cfg.feed_db.clamp(1.0, 15.0)),
            preset => preset.params(),
        };
        let sr = sample_rate.max(8_000);
        if self.sample_rate != sr && self.sample_rate != 0 {
            self.reset();
        }
        if self.sample_rate == sr
            && (self.cutoff_hz - fc).abs() < 1e-6
            && (self.feed_db - feed).abs() < 1e-6
        {
            return;
        }
        self.sample_rate = sr;
        self.cutoff_hz = fc;
        self.feed_db = feed;

        let sr_f = sr as f64;
        let g = 10_f64.powf(-feed / 20.0);
        let k = 1.0 / (1.0 + g);

        let x_lo = (-2.0 * PI * fc / sr_f).exp();
        self.b1_lo = x_lo;
        // DC gain of crossfeed path = g / (1 + g); direct path DC gain = 1 / (1 + g) -> unity sum, direct louder by feed_db.
        self.a0_lo = (g * k) * (1.0 - x_lo);

        let w = (PI * fc / sr_f).tan();
        let norm = 1.0 / (1.0 + w);
        // 1st-order high-shelf: H_hi(1) = 1 / (1 + g), H_hi(-1) = 1.0 (unity treble).
        self.a0_hi = (1.0 + k * w) * norm;
        self.a1_hi = (k * w - 1.0) * norm;
        self.b1_hi = (w - 1.0) * norm;
    }

    pub fn reset(&mut self) {
        self.lo_l = 0.0;
        self.lo_r = 0.0;
        self.hi_in_l = 0.0;
        self.hi_in_r = 0.0;
        self.hi_out_l = 0.0;
        self.hi_out_r = 0.0;
    }

    pub fn process(&mut self, samples: &mut [f64], channels: usize, sample_rate: u32, cfg: &CrossfeedConfig) {
        if channels < 2 {
            return;
        }
        self.configure(sample_rate, cfg);
        for frame in samples.chunks_exact_mut(channels) {
            let l = frame[0];
            let r = frame[1];

            let lo_l = self.a0_lo * l + self.b1_lo * self.lo_l;
            let lo_r = self.a0_lo * r + self.b1_lo * self.lo_r;
            self.lo_l = lo_l;
            self.lo_r = lo_r;

            let hi_l = self.a0_hi * l + self.a1_hi * self.hi_in_l - self.b1_hi * self.hi_out_l;
            let hi_r = self.a0_hi * r + self.a1_hi * self.hi_in_r - self.b1_hi * self.hi_out_r;
            self.hi_in_l = l;
            self.hi_in_r = r;
            self.hi_out_l = hi_l;
            self.hi_out_r = hi_r;

            frame[0] = hi_l + lo_r;
            frame[1] = hi_r + lo_l;
        }
    }
}
