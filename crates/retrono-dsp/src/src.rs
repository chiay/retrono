use audioadapter_buffers::direct::InterleavedSlice;
use retrono_core::{SrcConfig, SrcPhase, SrcSteepness};
use rubato::{Fft, FixedSync, Resampler, WindowFunction};
use std::f64::consts::PI;

const SRC_CHUNK: usize = 1024;
const SRC_CHUNK_MIN_PHASE: usize = 512;

pub struct SrcStage {
    in_rate: u32,
    out_rate: u32,
    channels: usize,
    phase: SrcPhase,
    steepness: SrcSteepness,
    resampler: Option<Fft<f64>>,
    in_fifo: Vec<f64>,
    in_read: usize,
    in_block: Vec<f64>,
    out_block: Vec<f64>,
    out_accum: Vec<f64>,
}

impl Default for SrcStage {
    fn default() -> Self {
        Self::new()
    }
}

impl SrcStage {
    pub fn new() -> Self {
        Self {
            in_rate: 0,
            out_rate: 0,
            channels: 0,
            phase: SrcPhase::Linear,
            steepness: SrcSteepness::Precise,
            resampler: None,
            in_fifo: Vec::with_capacity(SRC_CHUNK * 8),
            in_read: 0,
            in_block: Vec::new(),
            out_block: Vec::new(),
            out_accum: Vec::with_capacity(SRC_CHUNK * 16),
        }
    }

    pub fn reset(&mut self) {
        self.in_fifo.clear();
        self.in_read = 0;
        self.out_accum.clear();
        self.resampler = None;
    }

    pub fn ensure(&mut self, in_rate: u32, out_rate: u32, channels: usize, cfg: &SrcConfig) {
        let ch = channels.max(1);
        if in_rate == out_rate || in_rate == 0 || out_rate == 0 {
            self.resampler = None;
            self.in_rate = in_rate;
            self.out_rate = out_rate;
            self.channels = ch;
            self.phase = cfg.filter_phase;
            self.in_fifo.clear();
            self.in_read = 0;
            return;
        }
        if self.in_rate == in_rate
            && self.out_rate == out_rate
            && self.channels == ch
            && self.phase == cfg.filter_phase
            && self.steepness == cfg.filter_steepness
            && self.resampler.is_some()
        {
            return;
        }
        let (chunk_size, window, sub_chunks) = match cfg.filter_phase {
            SrcPhase::Minimum => (SRC_CHUNK_MIN_PHASE, WindowFunction::Blackman, 2),
            SrcPhase::Linear => {
                let win = match cfg.filter_steepness {
                    SrcSteepness::Smooth => WindowFunction::Hann,
                    SrcSteepness::Precise => WindowFunction::BlackmanHarris,
                    SrcSteepness::Steep => WindowFunction::BlackmanHarris2,
                };
                let sc = match cfg.filter_steepness {
                    SrcSteepness::Smooth => 4,
                    SrcSteepness::Precise => 2,
                    SrcSteepness::Steep => 1,
                };
                (SRC_CHUNK, win, sc)
            }
        };
        let rs = Fft::<f64>::new_custom(
            in_rate as usize,
            out_rate as usize,
            chunk_size,
            sub_chunks,
            ch,
            window,
            FixedSync::Input,
        )
        .ok();
        if let Some(ref r) = rs {
            let need_in = r.input_frames_max() * ch;
            let need_out = r.output_frames_max() * ch;
            self.in_block.resize(need_in, 0.0);
            self.out_block.resize(need_out, 0.0);
        }
        self.in_rate = in_rate;
        self.out_rate = out_rate;
        self.channels = ch;
        self.phase = cfg.filter_phase;
        self.steepness = cfg.filter_steepness;
        self.in_fifo.clear();
        self.in_read = 0;
        self.resampler = rs;
    }

    pub fn process(&mut self, samples: &mut Vec<f64>, channels: usize, in_rate: u32, out_rate: u32, cfg: &SrcConfig) {
        self.ensure(in_rate, out_rate, channels, cfg);
        let Some(ref mut rs) = self.resampler else {
            return;
        };
        let ch = channels.max(1);
        self.in_fifo.extend_from_slice(samples);
        self.out_accum.clear();

        while self.in_fifo.len() - self.in_read >= rs.input_frames_next() * ch {
            let need_frames = rs.input_frames_next();
            let need_samples = need_frames * ch;
            let out_cap_frames = rs.output_frames_next();
            let out_cap_samples = out_cap_frames * ch;
            if self.out_block.len() < out_cap_samples {
                self.out_block.resize(out_cap_samples, 0.0);
            }
            self.in_block[..need_samples].copy_from_slice(&self.in_fifo[self.in_read..self.in_read + need_samples]);

            let in_ad = InterleavedSlice::new(&self.in_block[..need_samples], ch, need_frames);
            let out_ad = InterleavedSlice::new_mut(&mut self.out_block[..out_cap_samples], ch, out_cap_frames);
            if let (Ok(in_buf), Ok(mut out_buf)) = (in_ad, out_ad) {
                if let Ok((_, out_written)) = rs.process_into_buffer(&in_buf, &mut out_buf, None) {
                    self.out_accum.extend_from_slice(&self.out_block[..out_written * ch]);
                }
            }
            self.in_read += need_samples;
            if self.in_read == self.in_fifo.len() {
                self.in_fifo.clear();
                self.in_read = 0;
            } else if self.in_read >= need_samples * 4 {
                self.in_fifo.drain(..self.in_read);
                self.in_read = 0;
            }
        }

        std::mem::swap(samples, &mut self.out_accum);
        self.out_accum.clear();
    }

    pub fn flush_all(&mut self, samples: &mut Vec<f64>) {
        let Some(ref mut rs) = self.resampler else {
            return;
        };
        let ch = self.channels.max(1);
        let avail = self.in_fifo.len() - self.in_read;
        if avail == 0 {
            return;
        }
        let rem_frames = avail / ch;
        let need_frames = rs.input_frames_next();
        let need_samples = need_frames * ch;
        let out_cap_frames = rs.output_frames_next();
        let out_cap_samples = out_cap_frames * ch;
        if self.in_block.len() < need_samples {
            self.in_block.resize(need_samples, 0.0);
        }
        if self.out_block.len() < out_cap_samples {
            self.out_block.resize(out_cap_samples, 0.0);
        }
        let take = rem_frames.min(need_frames) * ch;
        self.in_block[..take].copy_from_slice(&self.in_fifo[self.in_read..self.in_read + take]);
        self.in_block[take..need_samples].fill(0.0);
        self.in_fifo.clear();
        self.in_read = 0;
        let idx = rubato::Indexing::new().partial_len(rem_frames.min(need_frames));
        if let (Ok(in_buf), Ok(mut out_buf)) = (
            InterleavedSlice::new(&self.in_block[..need_samples], ch, need_frames),
            InterleavedSlice::new_mut(&mut self.out_block[..out_cap_samples], ch, out_cap_frames),
        ) {
            if let Ok((_, out_written)) = rs.process_into_buffer(&in_buf, &mut out_buf, Some(&idx)) {
                samples.extend_from_slice(&self.out_block[..out_written * ch]);
            }
        }
    }
}

/// Resample planar/interleaved `f64` buffer once (used for IR rate matching).
pub fn resample_offline(input: &[f64], channels: usize, in_rate: u32, out_rate: u32) -> Vec<f64> {
    if in_rate == out_rate || in_rate == 0 || out_rate == 0 || input.is_empty() {
        return input.to_vec();
    }
    let ch = channels.max(1);
    let mut stage = SrcStage::new();
    let cfg = SrcConfig {
        enabled: true,
        filter_steepness: SrcSteepness::Steep,
        ..Default::default()
    };
    let mut buf = input.to_vec();
    let mut out = Vec::with_capacity((input.len() as f64 * out_rate as f64 / in_rate as f64) as usize + ch * 1024);
    let step = SRC_CHUNK * ch * 2;
    let mut pos = 0;
    while pos < buf.len() {
        let end = (pos + step).min(buf.len());
        let mut chunk = buf[pos..end].to_vec();
        stage.process(&mut chunk, ch, in_rate, out_rate, &cfg);
        out.extend_from_slice(&chunk);
        pos = end;
    }
    let mut tail = Vec::new();
    stage.flush_all(&mut tail);
    out.extend_from_slice(&tail);
    buf.clear();
    out
}

const DSD_BYTES: usize = 48;
const HALF_DSD_BYTES: usize = DSD_BYTES / 2;
const DSD_TAPS: usize = DSD_BYTES * 8; // 384 taps for steep ultrasonic DSD64 stopband rejection
const SACD_GAIN_DB: f64 = 6.0;

/// Fast symmetric 24 KB byte-LUT 384-tap Blackman-Harris 16:1 FIR decimator with
/// double-buffered history (zero modulo ops in the hot loop, fits inside L1d cache).
pub struct DsdToPcmDecimator {
    lut: Box<[[f32; 256]; HALF_DSD_BYTES]>,
    history: Vec<[u8; DSD_BYTES * 2]>,
    pos: usize,
}

impl Default for DsdToPcmDecimator {
    fn default() -> Self {
        Self::new()
    }
}

impl DsdToPcmDecimator {
    pub fn new() -> Self {
        Self::with_gain_db(SACD_GAIN_DB)
    }

    pub fn with_gain_db(gain_db: f64) -> Self {
        let fc = 0.016; // ~45 kHz at DSD64 (2.8224 MHz), strong stopband before 88.2 kHz Nyquist
        let mut taps = [0.0f64; DSD_TAPS];
        let mid = (DSD_TAPS - 1) as f64 * 0.5;
        let denom = (DSD_TAPS - 1) as f64;
        let mut sum = 0.0;
        for (i, tap) in taps.iter_mut().enumerate() {
            let n = i as f64 - mid;
            let sinc = if n.abs() < 1e-12 {
                2.0 * fc
            } else {
                (2.0 * PI * fc * n).sin() / (PI * n)
            };
            // 4-term Blackman-Harris window (~-92 dB sidelobes).
            let r = 2.0 * PI * i as f64 / denom;
            let win = 0.35875 - 0.48829 * r.cos() + 0.14128 * (2.0 * r).cos() - 0.01168 * (3.0 * r).cos();
            *tap = sinc * win;
            sum += *tap;
        }
        let gain_lin = 10_f64.powf(gain_db / 20.0);
        if sum.abs() > 1e-12 {
            let scale = gain_lin / sum;
            for t in &mut taps {
                *t *= scale;
            }
        }
        let mut lut = Box::new([[0.0f32; 256]; HALF_DSD_BYTES]);
        for b in 0..HALF_DSD_BYTES {
            for byte in 0..256usize {
                let mut acc = 0.0f64;
                for bit in 0..8 {
                    let s = if (byte >> (7 - bit)) & 1 == 1 { 1.0 } else { -1.0 };
                    acc += s * taps[b * 8 + bit];
                }
                lut[b][byte] = acc as f32;
            }
        }
        Self {
            lut,
            history: Vec::new(),
            pos: 0,
        }
    }

    pub fn reset(&mut self) {
        for h in &mut self.history {
            h.fill(0x69);
        }
        self.pos = 0;
    }

    pub fn decimate_to_f64(&mut self, dsd_bytes: &[u8], channels: usize, out: &mut Vec<f64>) {
        let ch = channels.max(1);
        if self.history.len() != ch {
            self.history.resize(ch, [0x69; DSD_BYTES * 2]);
            self.pos = 0;
        }
        let pair_stride = ch * 2;
        let out_frames = dsd_bytes.len() / pair_stride;
        out.clear();
        out.reserve(out_frames * ch);

        for f in 0..out_frames {
            let base = f * pair_stride;
            for b_idx in 0..2 {
                let row = base + b_idx * ch;
                let p = self.pos;
                for c in 0..ch {
                    let b = dsd_bytes[row + c];
                    self.history[c][p] = b;
                    self.history[c][p + DSD_BYTES] = b;
                }
                self.pos = p + 1;
                if self.pos == DSD_BYTES {
                    self.pos = 0;
                }
            }
            let p = self.pos;
            for c in 0..ch {
                let hist = &self.history[c][p..p + DSD_BYTES];
                let mut acc = 0.0f64;
                for k in 0..HALF_DSD_BYTES {
                    let b_lo = hist[k] as usize;
                    let b_hi = hist[DSD_BYTES - 1 - k].reverse_bits() as usize;
                    acc += self.lut[k][b_lo] as f64 + self.lut[k][b_hi] as f64;
                }
                out.push(acc);
            }
        }
    }
}

/// 2nd-order Sigma-Delta Modulator converting normalized `f64` PCM into MSB-first 1-bit DSD bytes.
#[derive(Debug, Clone, Default)]
pub struct SdmModulator {
    states: Vec<(f64, f64, f64)>,
    acc_bytes: Vec<u8>,
}

impl SdmModulator {
    pub fn modulate_to_dsd(&mut self, pcm: &[f64], channels: usize, osr: usize, out: &mut Vec<u8>) {
        let ch = channels.max(1);
        if self.states.len() != ch {
            self.states.resize(ch, (0.0, 0.0, 0.0));
        }
        if self.acc_bytes.len() != ch {
            self.acc_bytes.resize(ch, 0);
        }
        self.acc_bytes.fill(0);
        let osr = osr.max(8);
        let frames = pcm.len() / ch;
        let total_bits = frames * osr;
        let out_bytes_per_ch = total_bits / 8;
        out.clear();
        out.reserve(out_bytes_per_ch * ch);

        let mut bit_count = 0usize;
        for f in 0..frames {
            for _ in 0..osr {
                for c in 0..ch {
                    let x = (pcm[f * ch + c] * 0.5).clamp(-0.5, 0.5);
                    let (i1, i2, q_prev) = &mut self.states[c];
                    *i1 += x - *q_prev;
                    *i2 += *i1 - *q_prev;
                    let q = if *i2 >= 0.0 { 1.0 } else { -1.0 };
                    *q_prev = q;
                    self.acc_bytes[c] = (self.acc_bytes[c] << 1) | if q > 0.0 { 1 } else { 0 };
                }
                bit_count += 1;
                if bit_count == 8 {
                    out.extend_from_slice(&self.acc_bytes);
                    self.acc_bytes.fill(0);
                    bit_count = 0;
                }
            }
        }
    }
}
