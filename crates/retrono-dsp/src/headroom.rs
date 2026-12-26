const RAMP_SAMPLES: usize = 256;

#[derive(Debug, Clone)]
pub struct HeadroomStage {
    cur_gain: f64,
    target_gain: f64,
    step: f64,
    ramp_remaining: usize,
}

impl Default for HeadroomStage {
    fn default() -> Self {
        Self {
            cur_gain: 1.0,
            target_gain: 1.0,
            step: 0.0,
            ramp_remaining: 0,
        }
    }
}

impl HeadroomStage {
    pub fn set_gain_db(&mut self, gain_db: f64) {
        let clamped = gain_db.clamp(-30.0, 0.0);
        let target = 10_f64.powf(clamped / 20.0);
        if (target - self.target_gain).abs() < 1e-12 {
            return;
        }
        self.target_gain = target;
        self.step = (target - self.cur_gain) / RAMP_SAMPLES as f64;
        self.ramp_remaining = RAMP_SAMPLES;
    }

    /// Applies ramped attenuation and returns `true` if any sample reaches or exceeds `±1.0`.
    pub fn process(&mut self, samples: &mut [f64], channels: usize) -> bool {
        let ch = channels.max(1);
        let mut clipped = false;
        for frame in samples.chunks_exact_mut(ch) {
            if self.ramp_remaining > 0 {
                self.ramp_remaining -= 1;
                if self.ramp_remaining == 0 {
                    self.cur_gain = self.target_gain;
                } else {
                    self.cur_gain += self.step;
                }
            }
            for s in frame {
                *s *= self.cur_gain;
                if *s > 1.0 || *s < -1.0 {
                    clipped = true;
                }
            }
        }
        clipped
    }
}
