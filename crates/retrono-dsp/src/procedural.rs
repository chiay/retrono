use crate::biquad::{BiquadCoeffs, RampedBiquad};
use retrono_core::{PeQChannel, ProceduralNode};

#[derive(Debug, Default)]
pub struct ProceduralStage {
    sample_rate: u32,
    channels: usize,
    biquads: Vec<RampedBiquad>,
    delays: Vec<(Vec<Vec<f64>>, usize)>,
    config_sig: Vec<ProceduralNode>,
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
        for (rings, pos) in &mut self.delays {
            for r in rings {
                r.fill(0.0);
            }
            *pos = 0;
        }
    }

    pub fn sync(&mut self, nodes: &[ProceduralNode], sample_rate: u32, channels: usize) {
        let sr = sample_rate.max(8_000);
        let ch = channels.max(1);
        if self.sample_rate == sr && self.channels == ch && self.config_sig == nodes {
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
            return;
        }

        self.sample_rate = sr;
        self.channels = ch;
        self.config_sig = nodes.to_vec();
        self.biquads.clear();
        self.delays.clear();

        for node in nodes {
            match node {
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
                ProceduralNode::Delay { .. } => {
                    let max_len = (sr as f64 * 0.2).ceil() as usize;
                    self.delays.push((vec![vec![0.0; max_len]; ch], 0));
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
    ) {
        self.sync(nodes, sample_rate, channels);
        let ch_count = channels.max(1);
        let mut bq_idx = 0usize;
        let mut dl_idx = 0usize;

        for node in nodes {
            match node {
                ProceduralNode::Gain { db, channel } => {
                    let g = 10_f64.powf(db.clamp(-36.0, 24.0) / 20.0);
                    for frame in samples.chunks_exact_mut(ch_count) {
                        for (c, s) in frame.iter_mut().enumerate() {
                            if ch_matches(*channel, c) {
                                *s *= g;
                            }
                        }
                    }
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
                    if let Some((rings, pos)) = self.delays.get_mut(dl_idx) {
                        let len = rings.first().map(|r| r.len()).unwrap_or(1).max(1);
                        let d_samples = ((ms.max(0.0) * 0.001 * self.sample_rate as f64)
                            .round() as usize)
                            .min(len - 1);
                        for frame in samples.chunks_exact_mut(ch_count) {
                            for (c, s) in frame.iter_mut().enumerate() {
                                if ch_matches(*channel, c) {
                                    if let Some(ring) = rings.get_mut(c) {
                                        ring[*pos] = *s;
                                        *s = ring[(*pos + len - d_samples) % len];
                                    }
                                }
                            }
                            *pos = (*pos + 1) % len;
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
