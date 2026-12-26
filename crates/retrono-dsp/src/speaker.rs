use retrono_core::SpeakerSetupConfig;

const MAX_DELAY_SECS: f64 = 0.2;

#[derive(Debug, Clone, Default)]
pub struct SpeakerStage {
    sample_rate: u32,
    buf_l: Vec<f64>,
    buf_r: Vec<f64>,
    pos: usize,
}

impl SpeakerStage {
    pub fn ensure_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if self.sample_rate != sr {
            self.sample_rate = sr;
            let len = ((sr as f64 * MAX_DELAY_SECS).ceil() as usize).max(64);
            self.buf_l.clear();
            self.buf_l.resize(len, 0.0);
            self.buf_r.clear();
            self.buf_r.resize(len, 0.0);
            self.pos = 0;
        }
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.pos = 0;
    }

    pub fn process(&mut self, samples: &mut [f64], channels: usize, sample_rate: u32, cfg: &SpeakerSetupConfig) {
        if channels < 2 {
            let gain = 10_f64.powf(cfg.left_gain_db.clamp(-24.0, 12.0) / 20.0)
                * if cfg.invert_left { -1.0 } else { 1.0 };
            for s in samples {
                *s *= gain;
            }
            return;
        }
        self.ensure_rate(sample_rate);
        let len = self.buf_l.len();
        let sr = self.sample_rate as f64;
        let max_d = (len - 2) as f64;
        let dl = (cfg.left_delay_ms.max(0.0) * 0.001 * sr).clamp(0.0, max_d);
        let dr = (cfg.right_delay_ms.max(0.0) * 0.001 * sr).clamp(0.0, max_d);
        let gl = 10_f64.powf(cfg.left_gain_db.clamp(-24.0, 12.0) / 20.0)
            * if cfg.invert_left { -1.0 } else { 1.0 };
        let gr = 10_f64.powf(cfg.right_gain_db.clamp(-24.0, 12.0) / 20.0)
            * if cfg.invert_right { -1.0 } else { 1.0 };

        for frame in samples.chunks_exact_mut(channels) {
            let (in_l, in_r) = if cfg.swap_lr {
                (frame[1], frame[0])
            } else {
                (frame[0], frame[1])
            };
            self.buf_l[self.pos] = in_l;
            self.buf_r[self.pos] = in_r;
            let out_l = read_frac(&self.buf_l, self.pos, dl) * gl;
            let out_r = read_frac(&self.buf_r, self.pos, dr) * gr;
            frame[0] = out_l;
            frame[1] = out_r;
            self.pos = (self.pos + 1) % len;
        }
    }
}

#[inline]
fn read_frac(buf: &[f64], write_pos: usize, delay: f64) -> f64 {
    let len = buf.len();
    let d0 = delay.floor() as usize;
    let frac = delay - d0 as f64;
    let i0 = (write_pos + len - d0) % len;
    let i1 = (write_pos + len - d0 - 1) % len;
    buf[i0] * (1.0 - frac) + buf[i1] * frac
}
