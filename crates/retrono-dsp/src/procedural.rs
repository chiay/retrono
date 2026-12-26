use crate::biquad::{BiquadCoeffs, RampedBiquad};
use retrono_core::{PeQChannel, ProceduralNode};

const PROC_RAMP_SAMPLES: f64 = 256.0;

#[derive(Debug)]
pub struct ProceduralStage {
    sample_rate: u32,
    channels: usize,
    last_gen: u64,
    biquads: Vec<RampedBiquad>,
    delays: Vec<(Vec<Vec<f64>>, usize, f64, usize)>,
    gains: Vec<f64>,
    config_sig: Vec<ProceduralNode>,
}

impl Default for ProceduralStage {
    fn default() -> Self {
        Self {
            sample_rate: 0,
            channels: 0,
            last_gen: u64::MAX,
            biquads: Vec::new(),
            delays: Vec::new(),
            gains: Vec::new(),
            config_sig: Vec::new(),
        }
    }
}

fn same_topology(a: &[ProceduralNode], b: &[ProceduralNode]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(x, y)| match (x, y) {
        (ProceduralNode::Gain { .. }, ProceduralNode::Gain { .. }) => true,
        (ProceduralNode::Mute { .. }, ProceduralNode::Mute { .. }) => true,
        (ProceduralNode::InvertPhase { .. }, ProceduralNode::InvertPhase { .. }) => true,
        (ProceduralNode::Delay { .. }, ProceduralNode::Delay { .. }) => true,
        (ProceduralNode::ParametricEq(ba), ProceduralNode::ParametricEq(bb)) => {
            ba.filter_type == bb.filter_type
        }
        (
            ProceduralNode::Crossover {
                is_highpass: ha,
                order: oa,
                ..
            },
            ProceduralNode::Crossover {
                is_highpass: hb,
                order: ob,
                ..
            },
        ) => ha == hb && (*oa >= 4) == (*ob >= 4),
        (ProceduralNode::Mix { .. }, ProceduralNode::Mix { .. }) => true,
        _ => false,
    })
}

impl ProceduralStage {
    pub fn reset(&mut self) {
        for bq in &mut self.biquads {
            bq.reset_state();
        }
        for (rings, pos, _, _) in &mut self.delays {
            for r in rings {
                r.fill(0.0);
            }
            *pos = 0;
        }
    }

    pub fn sync(&mut self, nodes: &[ProceduralNode], sample_rate: u32, channels: usize, dsp_gen: u64) {
        let sr = sample_rate.max(8_000);
        let ch = channels.max(1);
        if self.sample_rate == sr && self.channels == ch && self.last_gen == dsp_gen {
            return;
        }
        if self.sample_rate == sr && self.channels == ch && self.config_sig == nodes {
            self.last_gen = dsp_gen;
            return;
        }
        // When node topology, sample rate, and channel count are unchanged, ramp biquad targets in-place.
        if self.sample_rate == sr && self.channels == ch && same_topology(&self.config_sig, nodes) {
            let mut bq_idx = 0usize;
            for node in nodes {
                match node {
                    ProceduralNode::ParametricEq(band) => {
                        if let Some(bq) = self.biquads.get_mut(bq_idx) {
                            bq.set_target(BiquadCoeffs::from_band(band, sr as f64));
                        }
                        bq_idx += 1;
                    }
                    ProceduralNode::Crossover {
                        freq_hz,
                        is_highpass,
                        order,
                        ..
                    } => {
                        let c = BiquadCoeffs::butterworth_2nd(*freq_hz, sr as f64, *is_highpass);
                        if let Some(bq) = self.biquads.get_mut(bq_idx) {
                            bq.set_target(c);
                        }
                        bq_idx += 1;
                        if *order >= 4 {
                            if let Some(bq2) = self.biquads.get_mut(bq_idx) {
                                bq2.set_target(c);
                            }
                            bq_idx += 1;
                        }
                    }
                    _ => {}
                }
            }
            self.config_sig = nodes.to_vec();
            self.last_gen = dsp_gen;
            return;
        }

        self.sample_rate = sr;
        self.channels = ch;
        self.last_gen = dsp_gen;
        self.config_sig = nodes.to_vec();
        self.biquads.clear();
        self.delays.clear();
        self.gains.clear();

        for node in nodes {
            match node {
                ProceduralNode::Gain { db, .. } => {
                    self.gains.push(10_f64.powf(db.clamp(-36.0, 24.0) / 20.0));
                }
                ProceduralNode::ParametricEq(band) => {
                    let coeffs = BiquadCoeffs::from_band(band, sr as f64);
                    self.biquads.push(RampedBiquad::new(coeffs, ch));
                }
                ProceduralNode::Crossover {
                    freq_hz,
                    is_highpass,
                    order,
                    ..
                } => {
                    let c = BiquadCoeffs::butterworth_2nd(*freq_hz, sr as f64, *is_highpass);
                    self.biquads.push(RampedBiquad::new(c, ch));
                    if *order >= 4 {
                        self.biquads.push(RampedBiquad::new(c, ch));
                    }
                }
                ProceduralNode::Delay { ms, .. } => {
                    let max_len = ((sr as f64 * 0.2).ceil() as usize).max(2).next_power_of_two();
                    let mask = max_len - 1;
                    let init_d = (ms.max(0.0) * 0.001 * sr as f64).clamp(0.0, (max_len - 2) as f64);
                    self.delays.push((vec![vec![0.0; max_len]; ch], 0, init_d, mask));
                }
                _ => {}
            }
        }
    }

    pub fn process(
        &mut self,
        samples: &mut [f64],
        channels: usize,
        sample_rate: u32,
        nodes: &[ProceduralNode],
        dsp_gen: u64,
    ) {
        self.sync(nodes, sample_rate, channels, dsp_gen);
        let ch_count = channels.max(1);
        let mut bq_idx = 0usize;
        let mut dl_idx = 0usize;
        let mut g_idx = 0usize;

        for node in nodes {
            match node {
                ProceduralNode::Gain { db, channel } => {
                    let target_g = 10_f64.powf(db.clamp(-36.0, 24.0) / 20.0);
                    let cur = self.gains.get_mut(g_idx);
                    let mut g = cur.as_deref().copied().unwrap_or(target_g);
                    let step = (target_g - g) / PROC_RAMP_SAMPLES;
                    for frame in samples.chunks_exact_mut(ch_count) {
                        if (target_g - g).abs() <= step.abs() || step == 0.0 {
                            g = target_g;
                        } else {
                            g += step;
                        }
                        for (c, s) in frame.iter_mut().enumerate() {
                            if ch_matches(*channel, c) {
                                *s *= g;
                            }
                        }
                    }
                    if let Some(slot) = cur {
                        *slot = g;
                    }
                    g_idx += 1;
                }
                ProceduralNode::Mute { channel } => {
                    for frame in samples.chunks_exact_mut(ch_count) {
                        for (c, s) in frame.iter_mut().enumerate() {
                            if ch_matches(*channel, c) {
                                *s = 0.0;
                            }
                        }
                    }
                }
                ProceduralNode::InvertPhase { channel } => {
                    for frame in samples.chunks_exact_mut(ch_count) {
                        for (c, s) in frame.iter_mut().enumerate() {
                            if ch_matches(*channel, c) {
                                *s = -*s;
                            }
                        }
                    }
                }
                ProceduralNode::Delay { ms, channel } => {
                    if let Some((rings, pos, cur_d, mask)) = self.delays.get_mut(dl_idx) {
                        let len = *mask + 1;
                        let m = *mask;
                        let target_d = (ms.max(0.0) * 0.001 * self.sample_rate as f64)
                            .clamp(0.0, (len - 2) as f64);
                        let step_d = (target_d - *cur_d) / PROC_RAMP_SAMPLES;
                        for frame in samples.chunks_exact_mut(ch_count) {
                            if (target_d - *cur_d).abs() <= step_d.abs() || step_d == 0.0 {
                                *cur_d = target_d;
                            } else {
                                *cur_d += step_d;
                            }
                            let d0 = cur_d.floor() as usize;
                            let frac = *cur_d - d0 as f64;
                            for (c, s) in frame.iter_mut().enumerate() {
                                if ch_matches(*channel, c) {
                                    if let Some(ring) = rings.get_mut(c) {
                                        ring[*pos] = *s;
                                        let i0 = (*pos + len - d0) & m;
                                        let i1 = (*pos + len - d0 - 1) & m;
                                        *s = ring[i0] * (1.0 - frac) + ring[i1] * frac;
                                    }
                                }
                            }
                            *pos = (*pos + 1) & m;
                        }
                    }
                    dl_idx += 1;
                }
                ProceduralNode::ParametricEq(band) => {
                    if let Some(bq) = self.biquads.get_mut(bq_idx) {
                        bq.process_interleaved(samples, ch_count, band.channel);
                    }
                    bq_idx += 1;
                }
                ProceduralNode::Crossover { order, channel, .. } => {
                    if let Some(bq) = self.biquads.get_mut(bq_idx) {
                        bq.process_interleaved(samples, ch_count, *channel);
                    }
                    bq_idx += 1;
                    if *order >= 4 {
                        if let Some(bq2) = self.biquads.get_mut(bq_idx) {
                            bq2.process_interleaved(samples, ch_count, *channel);
                        }
                        bq_idx += 1;
                    }
                }
                ProceduralNode::Mix {
                    left_to_left,
                    right_to_left,
                    left_to_right,
                    right_to_right,
                } => {
                    if ch_count >= 2 {
                        for frame in samples.chunks_exact_mut(ch_count) {
                            let l = frame[0];
                            let r = frame[1];
                            frame[0] = l * left_to_left + r * right_to_left;
                            frame[1] = l * left_to_right + r * right_to_right;
                        }
                    }
                }
            }
        }
    }
}

#[inline]
fn ch_matches(mask: PeQChannel, ch: usize) -> bool {
    match mask {
        PeQChannel::Both => true,
        PeQChannel::Left => ch == 0,
        PeQChannel::Right => ch == 1,
    }
}
