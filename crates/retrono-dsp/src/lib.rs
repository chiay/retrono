pub mod biquad;
pub mod convolution;
pub mod crossfeed;
pub mod dither;
pub mod headroom;
pub mod opra;
pub mod procedural;
pub mod speaker;
pub mod src;

use arc_swap::ArcSwap;
use biquad::{BiquadCoeffs, RampedBiquad};
use convolution::PartitionedConvolver;
use crossfeed::CrossfeedStage;
use dither::TpdfDither;
use headroom::HeadroomStage;
use procedural::ProceduralStage;
use retrono_core::{DspConfig, DspStage, DspStageKind, PeQBand, PeQChannel, PeQFilterType};
use speaker::SpeakerStage;
use src::SrcStage;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Instant;

#[derive(Default)]
pub struct DspChain {
    stages: Vec<Box<dyn DspStage>>,
}

impl DspChain {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, stage: Box<dyn DspStage>) {
        self.stages.push(stage);
    }

    pub fn is_empty(&self) -> bool {
        self.stages.is_empty()
    }
}

impl DspStage for DspChain {
    fn name(&self) -> &str {
        "Retrono DSP Chain"
    }

    fn process(&mut self, samples: &mut [f64], channels: usize) {
        for stage in &mut self.stages {
            stage.process(samples, channels);
        }
    }
}

/// Wait-free handle shared between the control/UI runtime and the audio processing thread.
#[derive(Clone)]
pub struct DspHandle {
    config: Arc<ArcSwap<DspConfig>>,
    generation: Arc<AtomicU64>,
    clipping: Arc<AtomicBool>,
    processing_speed_bits: Arc<AtomicU32>,
}

impl Default for DspHandle {
    fn default() -> Self {
        Self::new(DspConfig::default())
    }
}

impl DspHandle {
    pub fn new(initial: DspConfig) -> Self {
        Self {
            config: Arc::new(ArcSwap::from_pointee(initial)),
            generation: Arc::new(AtomicU64::new(1)),
            clipping: Arc::new(AtomicBool::new(false)),
            processing_speed_bits: Arc::new(AtomicU32::new(0.0f32.to_bits())),
        }
    }

    pub fn update(&self, cfg: DspConfig) {
        self.config.store(Arc::new(cfg));
        self.generation.fetch_add(1, Ordering::Release);
    }

    pub fn load(&self) -> Arc<DspConfig> {
        self.config.load_full()
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn clipping(&self) -> bool {
        self.clipping.load(Ordering::Relaxed)
    }

    pub fn set_clipping(&self, clipping: bool) {
        self.clipping.store(clipping, Ordering::Relaxed);
    }

    pub fn processing_speed(&self) -> Option<f32> {
        let v = f32::from_bits(self.processing_speed_bits.load(Ordering::Relaxed));
        if v.is_finite() && v > 0.01 {
            Some(v)
        } else {
            None
        }
    }

    pub fn set_processing_speed(&self, speed: Option<f32>) {
        self.processing_speed_bits
            .store(speed.unwrap_or(0.0).to_bits(), Ordering::Relaxed);
    }
}

type IrLoadKey = (PathBuf, u32, bool);

/// Stateful 64-bit `f64` Retrono DSP processor driven atomically by `DspHandle`.
pub struct DspProcessor {
    handle: DspHandle,
    headroom_gen: u64,
    peq_gen: u64,
    peq_rate: u32,
    opra_gen: u64,
    opra_rate: u32,
    conv_gen: u64,
    conv_rate: u32,
    headroom: HeadroomStage,
    src_stage: SrcStage,
    peq_filters: Vec<(RampedBiquad, PeQChannel, PeQFilterType)>,
    opra_filters: Vec<(RampedBiquad, PeQChannel, PeQFilterType)>,
    opra_preamp_lin: f64,
    convolver: Option<PartitionedConvolver>,
    ir_loader_rx: Option<Receiver<(IrLoadKey, Option<PartitionedConvolver>)>>,
    ir_loading_key: Option<IrLoadKey>,
    speaker: SpeakerStage,
    crossfeed: CrossfeedStage,
    procedural: ProceduralStage,
    dither: TpdfDither,
    smoothed_speed: f32,
}

impl DspProcessor {
    pub fn new(handle: DspHandle) -> Self {
        Self {
            handle,
            headroom_gen: 0,
            peq_gen: 0,
            peq_rate: 0,
            opra_gen: 0,
            opra_rate: 0,
            conv_gen: 0,
            conv_rate: 0,
            headroom: HeadroomStage::default(),
            src_stage: SrcStage::new(),
            peq_filters: Vec::new(),
            opra_filters: Vec::new(),
            opra_preamp_lin: 1.0,
            convolver: None,
            ir_loader_rx: None,
            ir_loading_key: None,
            speaker: SpeakerStage::default(),
            crossfeed: CrossfeedStage::default(),
            procedural: ProceduralStage::default(),
            dither: TpdfDither::new(),
            smoothed_speed: 0.0,
        }
    }

    pub fn active_config(&self) -> Arc<DspConfig> {
        self.handle.load()
    }

    pub fn reset_state(&mut self) {
        self.src_stage.reset();
        for (bq, _, _) in &mut self.peq_filters {
            bq.reset_state();
        }
        for (bq, _, _) in &mut self.opra_filters {
            bq.reset_state();
        }
        if let Some(ref mut conv) = self.convolver {
            conv.reset();
        }
        self.speaker.reset();
        self.crossfeed.reset();
        self.procedural.reset();
    }

    pub fn flush_tail(
        &mut self,
        channels: usize,
        active_rate: u32,
        leveling_gain_db: Option<f32>,
        out: &mut Vec<f64>,
    ) {
        out.clear();
        let ch = channels.max(1);
        let cfg = self.handle.load();
        self.src_stage.flush_all(out);
        if let Some(ref mut conv) = self.convolver {
            if out.is_empty() {
                conv.flush_remaining(ch, out);
            } else {
                conv.process(out, ch);
                let mut conv_tail = Vec::new();
                conv.flush_remaining(ch, &mut conv_tail);
                out.extend_from_slice(&conv_tail);
            }
        }
        if out.is_empty() {
            return;
        }
        // Route flushed tail through downstream active DSP stages and leveling gain.
        let mut past_src = false;
        for &stage in &cfg.stage_order {
            if stage == DspStageKind::SampleRateConversion || stage == DspStageKind::Convolution {
                past_src = true;
                continue;
            }
            if !past_src || !cfg.enabled {
                continue;
            }
            match stage {
                DspStageKind::ParametricEq if cfg.parametric_eq.enabled => {
                    for (bq, mask, _) in &mut self.peq_filters {
                        bq.process_interleaved(out, ch, *mask);
                    }
                }
                DspStageKind::OpraEq if cfg.opra_eq.enabled => {
                    for s in out.iter_mut() {
                        *s *= self.opra_preamp_lin;
                    }
                    for (bq, mask, _) in &mut self.opra_filters {
                        bq.process_interleaved(out, ch, *mask);
                    }
                }
                DspStageKind::SpeakerSetup if cfg.speaker_setup.enabled => {
                    self.speaker.process(out, ch, active_rate, &cfg.speaker_setup);
                }
                DspStageKind::Crossfeed if cfg.crossfeed.enabled => {
                    self.crossfeed.process(out, ch, active_rate, &cfg.crossfeed);
                }
                DspStageKind::ProceduralEq if cfg.procedural_eq.enabled => {
                    let cur_gen = self.handle.generation();
                    self.procedural.process(out, ch, active_rate, &cfg.procedural_eq.nodes, cur_gen);
                }
                _ => {}
            }
        }
        if let Some(db) = leveling_gain_db.filter(|g| g.is_finite() && g.abs() > 0.01) {
            let lin = 10_f64.powf(db as f64 / 20.0);
            for s in out.iter_mut() {
                *s *= lin;
            }
        }
    }

    fn poll_ir_loader(&mut self, cfg: &DspConfig) {
        let done = self
            .ir_loader_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok());
        if let Some((key, loaded)) = done {
            self.ir_loader_rx = None;
            if self.ir_loading_key.as_ref() == Some(&key) {
                self.ir_loading_key = None;
                if let Some(mut conv) = loaded {
                    conv.set_extra_gain_db(cfg.convolution.gain_db);
                    self.convolver = Some(conv);
                } else {
                    self.convolver = None;
                }
            }
        }
    }

    fn sync_convolver(&mut self, cfg: &DspConfig, cur_gen: u64, active_rate: u32) {
        self.poll_ir_loader(cfg);
        if !cfg.convolution.enabled {
            self.convolver = None;
            self.ir_loading_key = None;
            self.conv_gen = cur_gen;
            self.conv_rate = active_rate;
            return;
        }
        let Some(ref path) = cfg.convolution.ir_path else {
            self.convolver = None;
            self.ir_loading_key = None;
            self.conv_gen = cur_gen;
            self.conv_rate = active_rate;
            return;
        };
        let key: IrLoadKey = (path.clone(), active_rate, cfg.convolution.true_stereo);
        let matches_loaded = self
            .convolver
            .as_ref()
            .is_some_and(|c| c.matches(&key.0, key.1, key.2));
        if matches_loaded {
            if let Some(ref mut c) = self.convolver {
                c.set_extra_gain_db(cfg.convolution.gain_db);
            }
            self.conv_gen = cur_gen;
            self.conv_rate = active_rate;
            return;
        }
        if self.ir_loading_key.as_ref() == Some(&key) {
            return;
        }
        // Load/decompress/resample IR off the audio thread.
        let (tx, rx) = mpsc::channel();
        let req_key = key.clone();
        let gain_db = cfg.convolution.gain_db;
        self.ir_loading_key = Some(key);
        self.ir_loader_rx = Some(rx);
        self.conv_gen = cur_gen;
        self.conv_rate = active_rate;
        let _ = std::thread::Builder::new()
            .name("retrono-ir-load".into())
            .spawn(move || {
                let loaded = PartitionedConvolver::load_file(&req_key.0, req_key.1, gain_db, req_key.2).ok();
                let _ = tx.send((req_key, loaded));
            });
    }

    /// Processes an interleaved `f64` block according to `stage_order`.
    /// Returns `(output_sample_rate, clipped)`.
    pub fn process_block(
        &mut self,
        samples: &mut Vec<f64>,
        channels: usize,
        input_rate: u32,
        max_device_rate: u32,
    ) -> (u32, bool) {
        let ch = channels.max(1);
        let in_frames = samples.len() / ch;
        if in_frames == 0 {
            return (input_rate, false);
        }

        let start = Instant::now();
        let cur_gen = self.handle.generation();
        let cfg = self.handle.load();
        if !cfg.is_effectively_active() {
            self.handle.set_clipping(false);
            self.handle.set_processing_speed(None);
            return (input_rate, false);
        }

        let mut active_rate = input_rate;
        let mut clipped = false;

        for &kind in &cfg.stage_order {
            if !cfg.is_stage_active(kind) {
                continue;
            }
            match kind {
                DspStageKind::Headroom => {
                    if self.headroom_gen != cur_gen {
                        self.headroom.set_gain_db(if cfg.headroom.enabled {
                            cfg.headroom.gain_db
                        } else {
                            0.0
                        });
                        self.headroom_gen = cur_gen;
                    }
                    if self.headroom.process(samples, ch) {
                        clipped = true;
                    }
                }
                DspStageKind::SampleRateConversion => {
                    let target = cfg.target_sample_rate(active_rate, max_device_rate);
                    if target != active_rate {
                        self.src_stage
                            .process(samples, ch, active_rate, target, &cfg.src);
                        active_rate = target;
                    }
                }
                DspStageKind::ParametricEq => {
                    if self.peq_gen != cur_gen || self.peq_rate != active_rate {
                        let rate_changed = self.peq_rate != 0 && self.peq_rate != active_rate;
                        sync_biquad_bank(
                            &mut self.peq_filters,
                            cfg.parametric_eq.active_bands(),
                            active_rate.max(8_000) as f64,
                            ch,
                            rate_changed,
                        );
                        self.peq_gen = cur_gen;
                        self.peq_rate = active_rate;
                    }
                    for (bq, mask, _) in &mut self.peq_filters {
                        bq.process_interleaved(samples, ch, *mask);
                    }
                }
                DspStageKind::OpraEq => {
                    if self.opra_gen != cur_gen || self.opra_rate != active_rate {
                        let rate_changed = self.opra_rate != 0 && self.opra_rate != active_rate;
                        sync_biquad_bank(
                            &mut self.opra_filters,
                            &cfg.opra_eq.bands,
                            active_rate.max(8_000) as f64,
                            ch,
                            rate_changed,
                        );
                        self.opra_preamp_lin =
                            10_f64.powf(cfg.opra_eq.gain_db.clamp(-24.0, 12.0) / 20.0);
                        self.opra_gen = cur_gen;
                        self.opra_rate = active_rate;
                    }
                    for s in samples.iter_mut() {
                        *s *= self.opra_preamp_lin;
                    }
                    for (bq, mask, _) in &mut self.opra_filters {
                        bq.process_interleaved(samples, ch, *mask);
                    }
                }
                DspStageKind::Convolution => {
                    if self.conv_gen != cur_gen
                        || self.conv_rate != active_rate
                        || self.ir_loading_key.is_some()
                    {
                        self.sync_convolver(&cfg, cur_gen, active_rate);
                    }
                    if let Some(ref mut conv) = self.convolver {
                        conv.process(samples, ch);
                    }
                }
                DspStageKind::SpeakerSetup => {
                    self.speaker.process(samples, ch, active_rate, &cfg.speaker_setup);
                }
                DspStageKind::Crossfeed => {
                    self.crossfeed.process(samples, ch, active_rate, &cfg.crossfeed);
                }
                DspStageKind::ProceduralEq => {
                    self.procedural
                        .process(samples, ch, active_rate, &cfg.procedural_eq.nodes, cur_gen);
                }
            }
        }

        for &s in samples.iter() {
            if s > 1.0 || s < -1.0 {
                clipped = true;
                break;
            }
        }
        self.handle
            .set_clipping(cfg.headroom.clipping_indicator && clipped);

        let elapsed = start.elapsed().as_secs_f64();
        let audio_secs = in_frames as f64 / input_rate.max(1) as f64;
        if elapsed > 1e-9 && audio_secs > 0.0 {
            let inst_speed = (audio_secs / elapsed).min(999.9) as f32;
            self.smoothed_speed = if self.smoothed_speed <= 0.01 {
                inst_speed
            } else {
                self.smoothed_speed * 0.85 + inst_speed * 0.15
            };
            self.handle.set_processing_speed(Some(self.smoothed_speed));
        }

        (active_rate, clipped)
    }

    pub fn quantize_to_i32(
        &mut self,
        f64_buf: &[f64],
        channels: usize,
        bit_depth: u8,
        enable_dither: bool,
        out_i32: &mut Vec<i32>,
    ) {
        self.dither
            .quantize_to_i32(f64_buf, channels, bit_depth, enable_dither, out_i32);
    }
}

fn sync_biquad_bank(
    bank: &mut Vec<(RampedBiquad, PeQChannel, PeQFilterType)>,
    bands: &[PeQBand],
    sample_rate: f64,
    channels: usize,
    rate_changed: bool,
) {
    if bank.len() != bands.len() {
        bank.clear();
        for b in bands {
            let c = BiquadCoeffs::from_band(b, sample_rate);
            bank.push((RampedBiquad::new(c, channels), b.channel, b.filter_type));
        }
    } else {
        for ((bq, mask, prev_type), b) in bank.iter_mut().zip(bands.iter()) {
            let c = BiquadCoeffs::from_band(b, sample_rate);
            if rate_changed || *prev_type != b.filter_type {
                bq.snap_and_reset(c);
                *prev_type = b.filter_type;
            } else {
                bq.set_target(c);
            }
            *mask = b.channel;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use realfft::RealFftPlanner;
    use retrono_core::{
        CrossfeedConfig, CrossfeedPreset, PeQFilterType, ProceduralNode, SpeakerSetupConfig,
        SrcConfig, SrcMode, SrcPhase, SrcSteepness,
    };
    use std::f64::consts::PI;

    struct Gain(f64);

    impl DspStage for Gain {
        fn name(&self) -> &str {
            "Gain"
        }

        fn process(&mut self, samples: &mut [f64], _channels: usize) {
            for sample in samples {
                *sample *= self.0;
            }
        }
    }

    #[test]
    fn passthrough_and_stage_chain_work() {
        let mut chain = DspChain::new();
        let mut buf = [0.25, -0.5, 1.0, 0.0];
        chain.process(&mut buf, 2);
        assert_eq!(buf, [0.25, -0.5, 1.0, 0.0]);

        chain.push(Box::new(Gain(0.5)));
        chain.process(&mut buf, 2);
        assert_eq!(buf, [0.125, -0.25, 0.5, 0.0]);
    }

    #[test]
    fn all_biquad_types_match_analytical_fft_within_0_05_db() {
        let sr = 48_000.0;
        let fft_n = 8192usize;
        let mut planner = RealFftPlanner::<f64>::new();
        let fft = planner.plan_fft_forward(fft_n);

        let bands = vec![
            PeQBand { enabled: true, filter_type: PeQFilterType::Bell, freq_hz: 1000.0, gain_db: 6.0, q: 1.5, channel: PeQChannel::Both },
            PeQBand { enabled: true, filter_type: PeQFilterType::LowShelf, freq_hz: 150.0, gain_db: -4.5, q: 0.71, channel: PeQChannel::Both },
            PeQBand { enabled: true, filter_type: PeQFilterType::HighShelf, freq_hz: 6000.0, gain_db: 3.5, q: 0.71, channel: PeQChannel::Both },
            PeQBand { enabled: true, filter_type: PeQFilterType::LowPass, freq_hz: 3000.0, gain_db: 0.0, q: 0.707, channel: PeQChannel::Both },
            PeQBand { enabled: true, filter_type: PeQFilterType::HighPass, freq_hz: 400.0, gain_db: 0.0, q: 0.707, channel: PeQChannel::Both },
            PeQBand { enabled: true, filter_type: PeQFilterType::BandPass, freq_hz: 1500.0, gain_db: 0.0, q: 2.0, channel: PeQChannel::Both },
            PeQBand { enabled: true, filter_type: PeQFilterType::Notch, freq_hz: 2000.0, gain_db: 0.0, q: 4.0, channel: PeQChannel::Both },
            PeQBand { enabled: true, filter_type: PeQFilterType::AllPass, freq_hz: 1200.0, gain_db: 0.0, q: 1.0, channel: PeQChannel::Both },
        ];

        for band in bands {
            let coeffs = BiquadCoeffs::from_band(&band, sr);
            let mut bq = RampedBiquad::new(coeffs, 1);
            let mut impulse = vec![0.0f64; fft_n];
            impulse[0] = 1.0;
            bq.process_interleaved(&mut impulse, 1, PeQChannel::Both);

            let mut spec = fft.make_output_vec();
            fft.process(&mut impulse, &mut spec).unwrap();

            for &bin in &[20usize, 80, 170, 350, 700, 1500, 2500] {
                let freq = bin as f64 * sr / fft_n as f64;
                let measured_db = 20.0 * spec[bin].norm().max(1e-12).log10();
                let expected_db = coeffs.magnitude_db(freq, sr);
                if expected_db > -45.0 {
                    assert!(
                        (measured_db - expected_db).abs() <= 0.05,
                        "{:?} at {freq:.1} Hz: measured {measured_db:.4} dB vs expected {expected_db:.4} dB",
                        band.filter_type
                    );
                }
            }
        }
    }

    #[test]
    fn live_eq_ramping_has_no_click_spikes() {
        let sr = 48_000.0;
        let mut cfg = DspConfig::default();
        cfg.enabled = true;
        cfg.parametric_eq.enabled = true;
        cfg.parametric_eq.bands_a = vec![PeQBand {
            enabled: true,
            filter_type: PeQFilterType::Bell,
            freq_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            channel: PeQChannel::Both,
        }];
        let handle = DspHandle::new(cfg.clone());
        let mut proc = DspProcessor::new(handle.clone());

        let mut samples = Vec::with_capacity(2048 * 2);
        for i in 0..2048 {
            let s = (2.0 * PI * 1000.0 * i as f64 / sr).sin() * 0.4;
            samples.push(s);
            samples.push(s);
        }
        let mut part1 = samples[..1024 * 2].to_vec();
        proc.process_block(&mut part1, 2, 48_000, 192_000);

        cfg.parametric_eq.bands_a[0].gain_db = 9.0;
        cfg.parametric_eq.bands_a[0].freq_hz = 1200.0;
        handle.update(cfg);

        let mut part2 = samples[1024 * 2..].to_vec();
        proc.process_block(&mut part2, 2, 48_000, 192_000);

        let mut combined = part1;
        combined.extend_from_slice(&part2);
        let mut max_step = 0.0f64;
        for w in combined.chunks_exact(2).map(|p| p[0]).collect::<Vec<_>>().windows(2) {
            max_step = max_step.max((w[1] - w[0]).abs());
        }
        assert!(max_step < 0.25, "unexpected discontinuity step {max_step}");
    }

    #[test]
    fn src_rubato_44100_to_96000_preserves_tone_amplitude() {
        let mut stage = SrcStage::new();
        let cfg = SrcConfig {
            enabled: true,
            mode: SrcMode::Custom(96_000),
            filter_phase: SrcPhase::Linear,
            filter_steepness: SrcSteepness::Steep,
            dsd_to_pcm_rate: 176_400,
            sdm_output_dsd: None,
        };
        let frames = 8192usize;
        let mut buf = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (2.0 * PI * 1000.0 * i as f64 / 44_100.0).sin() * 0.5;
            buf.push(s);
            buf.push(s);
        }
        stage.process(&mut buf, 2, 44_100, 96_000, &cfg);
        assert!(buf.len() > frames * 2);
        let mid = &buf[buf.len() / 2..buf.len() - 512];
        let rms = (mid.iter().step_by(2).map(|v| v * v).sum::<f64>()
            / (mid.len() / 2) as f64)
            .sqrt();
        let rms_db = 20.0 * rms.log10();
        let exp_db = 20.0 * (0.5 / std::f64::consts::SQRT_2).log10();
        assert!(
            (rms_db - exp_db).abs() < 0.05,
            "SRC amplitude mismatch: {rms_db:.4} dB vs {exp_db:.4} dB"
        );
    }

    #[test]
    fn partitioned_convolution_matches_direct_ir_and_true_stereo() {
        let delay = 1500usize;
        let mut ir_l = vec![0.0f64; delay + 1];
        ir_l[delay] = 0.5;
        let ir = convolution::ImpulseResponse {
            sample_rate: 48_000,
            channels: 1,
            taps: vec![ir_l],
            gain_db: 0.0,
        };
        let mut conv = PartitionedConvolver::from_ir(&ir, 0.0);
        let total = 4096usize;
        let mut sig = vec![0.0f64; total * 2];
        sig[0] = 1.0;
        sig[1] = 1.0;
        conv.process(&mut sig, 2);

        let peak_idx = sig
            .iter()
            .step_by(2)
            .enumerate()
            .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
            .unwrap()
            .0;
        assert_eq!(peak_idx, delay);
        assert!((sig[peak_idx * 2] - 0.5).abs() < 1e-6);

        let ir4 = convolution::ImpulseResponse {
            sample_rate: 48_000,
            channels: 4,
            taps: vec![vec![0.0], vec![1.0], vec![0.0], vec![0.0]],
            gain_db: 0.0,
        };
        let mut c4 = PartitionedConvolver::from_ir(&ir4, 0.0);
        let mut s4 = vec![0.0f64; 2048 * 2];
        s4[0] = 0.75;
        c4.process(&mut s4, 2);
        assert!(s4[0].abs() < 1e-6);
        assert!((s4[1] - 0.75).abs() < 1e-6);
    }

    #[test]
    fn headroom_speaker_crossfeed_procedural_dither_and_opra_work() {
        let mut hr = HeadroomStage::default();
        hr.set_gain_db(-6.0);
        let mut b = [2.5, 2.5];
        assert!(hr.process(&mut b, 2));

        let mut sp = SpeakerStage::default();
        let scfg = SpeakerSetupConfig {
            enabled: true,
            invert_left: true,
            swap_lr: true,
            ..Default::default()
        };
        let mut sbuf = [0.25, 0.75];
        sp.process(&mut sbuf, 2, 48_000, &scfg);
        assert!((sbuf[0] - -0.75).abs() < 1e-6);
        assert!((sbuf[1] - 0.25).abs() < 1e-6);

        let mut cf = CrossfeedStage::default();
        let ccfg = CrossfeedConfig {
            enabled: true,
            preset: CrossfeedPreset::Bs2b,
            ..Default::default()
        };
        let mut cbuf = vec![0.0f64; 256 * 2];
        for i in 0..256 {
            cbuf[i * 2] = 0.5;
        }
        cf.process(&mut cbuf, 2, 48_000, &ccfg);
        assert!(cbuf[500] > 0.0 && cbuf[501] > 0.0, "expected crossfeed bleed into R");

        let mut pg = ProceduralStage::default();
        let mut pbuf = [0.5, 0.5];
        pg.process(
            &mut pbuf,
            2,
            48_000,
            &[ProceduralNode::Gain {
                db: -6.0206,
                channel: PeQChannel::Left,
            }],
            1,
        );
        assert!((pbuf[0] - 0.25).abs() < 1e-3);
        assert!((pbuf[1] - 0.5).abs() < 1e-6);

        let mut dith = TpdfDither::new();
        let mut out_q = Vec::new();
        dith.quantize_to_i32(&[0.0; 100], 2, 16, true, &mut out_q);
        assert_eq!(out_q.len(), 100);
        assert!(out_q.iter().all(|&s| (s >> 16).abs() <= 2));

        let jsonl = r#"
{"type":"vendor","id":"sennheiser","data":{"name":"Sennheiser"}}
{"type":"product","id":"sennheiser::hd600","data":{"name":"HD 600","vendor_id":"sennheiser"}}
{"type":"eq","id":"sennheiser:hd600::auto","data":{"author":"AutoEQ","details":"Harman","type":"parametric_eq","product_id":"sennheiser::hd600","parameters":{"gain_db":-5.5,"bands":[{"type":"low_shelf","frequency":105,"gain_db":5.5,"q":0.71},{"type":"peak_dip","frequency":3200,"gain_db":-2.0,"q":2.2}]}}}
"#;
        let parsed = opra::parse_opra_jsonl(jsonl);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].display_name(), "Sennheiser HD 600");
        assert_eq!(parsed[0].bands.len(), 2);
        assert_eq!(opra::search_opra(&parsed, "hd 600", 10).len(), 1);
        let starter = opra::builtin_opra_profiles();
        assert_eq!(starter.len(), 10);
        assert!(starter.iter().all(|p| !p.bands.is_empty()));
    }

    #[test]
    fn post_src_peq_tracks_upsampled_rate() {
        let mut cfg = DspConfig::default();
        cfg.enabled = true;
        cfg.src.enabled = true;
        cfg.src.mode = SrcMode::Custom(96_000);
        cfg.parametric_eq.enabled = true;
        cfg.parametric_eq.bands_a = vec![PeQBand {
            enabled: true,
            filter_type: PeQFilterType::Bell,
            freq_hz: 1000.0,
            gain_db: 6.0,
            q: 3.0,
            channel: PeQChannel::Both,
        }];
        let handle = DspHandle::new(cfg);
        let mut proc = DspProcessor::new(handle);

        let measure_gain_db = |p: &mut DspProcessor, freq: f64| -> f64 {
            p.reset_state();
            let frames = 8192usize;
            let mut buf = Vec::with_capacity(frames * 2);
            for i in 0..frames {
                let s = (2.0 * PI * freq * i as f64 / 44_100.0).sin() * 0.25;
                buf.push(s);
                buf.push(s);
            }
            let (out_rate, _) = p.process_block(&mut buf, 2, 44_100, 192_000);
            assert_eq!(out_rate, 96_000);
            let mid = &buf[buf.len() / 2..buf.len() - 512];
            let rms = (mid.iter().step_by(2).map(|v| v * v).sum::<f64>()
                / (mid.len() / 2) as f64)
                .sqrt();
            let in_rms = 0.25 / std::f64::consts::SQRT_2;
            20.0 * (rms / in_rms).log10()
        };

        let boost_1k = measure_gain_db(&mut proc, 1000.0);
        let boost_shifted = measure_gain_db(&mut proc, 2177.0); // 1000 * (96000 / 44100)
        assert!(
            boost_1k > 4.5,
            "expected ~+6 dB boost at 1 kHz after SRC, got {boost_1k:.2} dB"
        );
        assert!(
            boost_shifted.abs() < 1.5,
            "PEQ incorrectly shifted to upsampled frequency: {boost_shifted:.2} dB at 2177 Hz"
        );
    }

    #[test]
    fn mono_ir_convolution_preserves_independent_stereo() {
        let ir = convolution::ImpulseResponse {
            sample_rate: 48_000,
            channels: 1,
            taps: vec![vec![0.5]],
            gain_db: -6.0206, // ~0.5x
        };
        let mut conv = PartitionedConvolver::from_ir(&ir, 0.0);
        let mut sig = vec![0.0f64; 4096 * 2];
        sig[0] = 1.0; // Left-only impulse
        conv.process(&mut sig, 2);

        let peak_l = sig.iter().step_by(2).fold(0.0f64, |m, &v| m.max(v.abs()));
        let peak_r = sig.iter().skip(1).step_by(2).fold(0.0f64, |m, &v| m.max(v.abs()));
        assert!((peak_l - 0.25).abs() < 1e-3, "expected 0.5 * 0.5 = 0.25 on L, got {peak_l}");
        assert!(peak_r < 1e-9, "mono IR leaked Left channel into Right: {peak_r}");

        // Extra gain must preserve IR's intrinsic gain_db (-6 dB).
        conv.set_extra_gain_db(6.0206); // +6 dB cancels -6 dB -> unity -> 0.5
        conv.reset();
        let mut sig2 = vec![0.0f64; 4096 * 2];
        sig2[0] = 1.0;
        conv.process(&mut sig2, 2);
        let peak_l2 = sig2.iter().step_by(2).fold(0.0f64, |m, &v| m.max(v.abs()));
        assert!((peak_l2 - 0.5).abs() < 1e-3, "expected ir_gain_db + extra_gain_db = 0 dB -> 0.5, got {peak_l2}");
    }

    #[test]
    fn dsd_to_pcm_decimator_rejects_ultrasonic_noise() {
        let mut dec = src::DsdToPcmDecimator::with_gain_db(0.0);
        // Alternating DSD silence pattern (0x69) must stay near zero.
        let silence = vec![0x69u8; 4096 * 2];
        let mut out_sil = Vec::new();
        dec.decimate_to_f64(&silence, 2, &mut out_sil);
        let tail_sil = &out_sil[out_sil.len() / 2..];
        let max_sil = tail_sil.iter().fold(0.0f64, |m, &v| m.max(v.abs()));
        assert!(max_sil < 0.02, "expected quiet DSD silence, got {max_sil}");

        // High-frequency ultrasonic tone (~235 kHz square: 6 ones, 6 zeros at 2.8224 MHz) must be strongly attenuated.
        dec.reset();
        let mut ultra = Vec::with_capacity(4096 * 2);
        for i in 0..4096 {
            let b = if (i % 2) == 0 { 0xFC } else { 0x03 };
            ultra.push(b);
            ultra.push(b);
        }
        let mut out_ultra = Vec::new();
        dec.decimate_to_f64(&ultra, 2, &mut out_ultra);
        let tail_u = &out_ultra[out_ultra.len() / 2..];
        let rms_u = (tail_u.iter().map(|v| v * v).sum::<f64>() / tail_u.len() as f64).sqrt();
        assert!(rms_u < 0.01, "ultrasonic DSD noise aliased strongly: rms={rms_u}");

        // Alternating 1-bit Nyquist pattern (0xAA) must be strongly attenuated (>60 dB).
        dec.reset();
        let nyq = vec![0xAAu8; 4096 * 2];
        let mut out_nyq = Vec::new();
        dec.decimate_to_f64(&nyq, 2, &mut out_nyq);
        let tail_n = &out_nyq[out_nyq.len() / 2..];
        let rms_n = (tail_n.iter().map(|v| v * v).sum::<f64>() / tail_n.len() as f64).sqrt();
        assert!(rms_n < 0.001, "DSD Nyquist 0xAA leaked: rms={rms_n}");

        // Cross-byte chronological continuity check: proves oldest-to-newest byte order matches MSB-to-LSB bit order.
        let mut peak_for_pair = |b0: u8, b1: u8| -> f64 {
            dec.reset();
            let mut flush = vec![0x00u8; 48 * 2];
            let mut tmp = Vec::new();
            dec.decimate_to_f64(&flush, 2, &mut tmp);
            let mut mono = vec![0x00u8; 64];
            mono[24] = b0;
            mono[25] = b1;
            let mut stereo = Vec::with_capacity(mono.len() * 2);
            for b in mono {
                stereo.push(b);
                stereo.push(b);
            }
            flush.clear();
            dec.decimate_to_f64(&stereo, 2, &mut tmp);
            tmp.chunks_exact(2)
                .map(|c| c[0])
                .fold(f64::NEG_INFINITY, f64::max)
        };
        let peak_adjacent = peak_for_pair(0x01, 0x80); // 00000001_10000000 (adjacent across byte boundary)
        let peak_apart = peak_for_pair(0x80, 0x01);    // 10000000_00000001 (15 bits apart)
        assert!(
            peak_adjacent > peak_apart + 1e-4,
            "DSD cross-byte order mismatch: adjacent={peak_adjacent:.6}, apart={peak_apart:.6}"
        );

        // Unity DC step check: exact settled value and strict monotonicity across the main transition lobe.
        dec.reset();
        let step = vec![0xFFu8; 128 * 2];
        let mut out_step = Vec::new();
        dec.decimate_to_f64(&step, 2, &mut out_step);
        let mono_step: Vec<f64> = out_step.chunks_exact(2).map(|c| c[0]).collect();
        let final_val = *mono_step.last().unwrap();
        assert!(
            (final_val - 1.0).abs() < 1e-3,
            "expected unity DC step output (~1.0), got {final_val}"
        );
        for w in mono_step.windows(2) {
            if w[0] > 0.05 && w[1] < 0.95 {
                assert!(
                    w[1] > w[0],
                    "DSD step main lobe must be strictly monotonic: {} -> {}",
                    w[0],
                    w[1]
                );
            }
        }
    }

    #[test]
    fn tpdf_dither_uses_fir_high_pass_noise_shaping() {
        let mut d = dither::TpdfDither::new();
        let n = 8192usize;
        let src = vec![0.0f64; n];
        let mut out = Vec::new();
        d.quantize_to_i32(&src, 1, 16, true, &mut out);
        // Compute quantization error in LSBs and compare difference power (HF) vs sum power (LF).
        let err: Vec<f64> = out.iter().map(|&s| (s >> 16) as f64).collect();
        let diff_pow: f64 = err.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f64>() / (n - 1) as f64;
        let sum_pow: f64 = err.windows(2).map(|w| (w[1] + w[0]).powi(2)).sum::<f64>() / (n - 1) as f64;
        assert!(diff_pow > sum_pow * 1.5, "expected high-pass shaped dither (diff={diff_pow:.3}, sum={sum_pow:.3})");
    }

    #[test]
    fn crossfeed_preserves_bass_panning_and_unity_treble() {
        let mut cf = CrossfeedStage::default();
        let cfg = CrossfeedConfig {
            enabled: true,
            preset: CrossfeedPreset::Bs2b, // 700 Hz, 4.5 dB
            ..Default::default()
        };

        // 1. Hard-left DC bass: direct (L) must be ~+4.5 dB LOUDER than crossfed (R), not inverted.
        let mut dc = vec![0.0f64; 4096 * 2];
        for f in 0..4096 {
            dc[f * 2] = 1.0;
        }
        cf.process(&mut dc, 2, 48_000, &cfg);
        let l_dc = dc[4095 * 2];
        let r_dc = dc[4095 * 2 + 1];
        assert!(l_dc > r_dc, "bass stereo panning inverted: L={l_dc}, R={r_dc}");
        let diff_db = 20.0 * (l_dc / r_dc).log10();
        assert!((diff_db - 4.5).abs() < 0.25, "expected ~4.5 dB L/R ratio at DC, got {diff_db:.2} dB");
        assert!((l_dc + r_dc - 1.0).abs() < 0.01, "expected unity DC sum, got {}", l_dc + r_dc);

        // 2. Mono Nyquist alternating (+1, -1): must be ~0 dB (unity treble), not -3.8 dB.
        cf.reset();
        let mut nyq = vec![0.0f64; 2048 * 2];
        for f in 0..2048 {
            let v = if f % 2 == 0 { 0.5 } else { -0.5 };
            nyq[f * 2] = v;
            nyq[f * 2 + 1] = v;
        }
        cf.process(&mut nyq, 2, 48_000, &cfg);
        let tail = &nyq[2000 * 2..];
        let max_nyq = tail.iter().fold(0.0f64, |m, &v| m.max(v.abs()));
        assert!((max_nyq - 0.5).abs() < 0.03, "expected unity treble at Nyquist (0.5), got {max_nyq}");
    }

    #[test]
    fn full_scale_i32_does_not_false_clip_and_procedural_preserves_state() {
        let mut cfg = DspConfig::default();
        cfg.enabled = true;
        cfg.headroom.enabled = true;
        cfg.headroom.gain_db = 0.0;
        let handle = DspHandle::new(cfg);
        let mut proc = DspProcessor::new(handle);
        let mut fs_buf = vec![1.0f64, -1.0f64, 0.5, -0.5];
        let (_, clipped) = proc.process_block(&mut fs_buf, 2, 48_000, 192_000);
        assert!(!clipped, "exact +/-1.0 full-scale must not false-trigger clipping");

        let mut pg = ProceduralStage::default();
        let mut nodes = vec![
            ProceduralNode::Delay { ms: 3.0, channel: PeQChannel::Both }, // 144 frames > 128-frame blk1
            ProceduralNode::ParametricEq(PeQBand {
                enabled: true,
                filter_type: PeQFilterType::Bell,
                freq_hz: 1000.0,
                gain_db: 0.0,
                q: 1.0,
                channel: PeQChannel::Both,
            }),
        ];
        let mut blk1 = vec![0.0f64; 128 * 2];
        blk1[0] = 1.0;
        pg.process(&mut blk1, 2, 48_000, &nodes, 1);

        // Edit EQ gain live (same topology): delay ring must stay intact!
        if let ProceduralNode::ParametricEq(ref mut b) = nodes[1] {
            b.gain_db = 3.0;
        }
        let mut blk2 = vec![0.0f64; 128 * 2];
        pg.process(&mut blk2, 2, 48_000, &nodes, 2);
        let delayed_peak = blk2.iter().fold(0.0f64, |m, &v| m.max(v.abs()));
        assert!(delayed_peak > 0.1, "live Procedural EQ edit wiped delay state");
    }
}
