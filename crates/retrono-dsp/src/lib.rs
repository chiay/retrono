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
use retrono_core::{DspConfig, DspStage, DspStageKind, PeQBand, PeQChannel};
use speaker::SpeakerStage;
use src::SrcStage;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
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

/// Stateful 64-bit `f64` Retrono DSP processor driven atomically by `DspHandle`.
pub struct DspProcessor {
    handle: DspHandle,
    seen_gen: u64,
    cached_cfg: Arc<DspConfig>,
    last_rate: u32,
    headroom: HeadroomStage,
    src_stage: SrcStage,
    peq_filters: Vec<(RampedBiquad, PeQChannel)>,
    opra_filters: Vec<(RampedBiquad, PeQChannel)>,
    opra_preamp_lin: f64,
    convolver: Option<PartitionedConvolver>,
    speaker: SpeakerStage,
    crossfeed: CrossfeedStage,
    procedural: ProceduralStage,
    dither: TpdfDither,
    smoothed_speed: f32,
}

impl DspProcessor {
    pub fn new(handle: DspHandle) -> Self {
        let cached_cfg = handle.load();
        Self {
            seen_gen: 0,
            handle,
            cached_cfg,
            last_rate: 0,
            headroom: HeadroomStage::default(),
            src_stage: SrcStage::new(),
            peq_filters: Vec::new(),
            opra_filters: Vec::new(),
            opra_preamp_lin: 1.0,
            convolver: None,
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

    fn sync_if_needed(&mut self, sample_rate: u32, channels: usize) {
        let cur_gen = self.handle.generation();
        if cur_gen == self.seen_gen && self.last_rate == sample_rate {
            return;
        }
        self.seen_gen = cur_gen;
        self.last_rate = sample_rate;
        let cfg = self.handle.load();
        let sr = sample_rate.max(8_000) as f64;

        self.headroom.set_gain_db(if cfg.headroom.enabled {
            cfg.headroom.gain_db
        } else {
            0.0
        });

        sync_biquad_bank(&mut self.peq_filters, cfg.parametric_eq.active_bands(), sr, channels);
        sync_biquad_bank(&mut self.opra_filters, &cfg.opra_eq.bands, sr, channels);
        self.opra_preamp_lin = 10_f64.powf(cfg.opra_eq.gain_db.clamp(-24.0, 12.0) / 20.0);

        if cfg.convolution.enabled {
            if let Some(ref path) = cfg.convolution.ir_path {
                let needs_reload = self
                    .convolver
                    .as_ref()
                    .is_none_or(|c| !c.matches(path, sample_rate, cfg.convolution.true_stereo));
                if needs_reload {
                    self.convolver = PartitionedConvolver::load_file(
                        path,
                        sample_rate,
                        cfg.convolution.gain_db,
                        cfg.convolution.true_stereo,
                    )
                    .ok();
                } else if let Some(ref mut c) = self.convolver {
                    c.set_extra_gain_db(cfg.convolution.gain_db);
                }
            } else {
                self.convolver = None;
            }
        } else {
            self.convolver = None;
        }

        self.cached_cfg = cfg;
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
        let cfg_check = self.handle.load();
        if !cfg_check.is_effectively_active() {
            self.handle.set_clipping(false);
            self.handle.set_processing_speed(None);
            return (input_rate, false);
        }

        let mut active_rate = input_rate;
        self.sync_if_needed(active_rate, ch);
        let cfg = self.cached_cfg.clone();
        let mut clipped = false;

        for &kind in &cfg.stage_order {
            if !cfg.is_stage_active(kind) {
                continue;
            }
            match kind {
                DspStageKind::Headroom => {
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
                    for (bq, mask) in &mut self.peq_filters {
                        bq.process_interleaved(samples, ch, *mask);
                    }
                }
                DspStageKind::OpraEq => {
                    for s in samples.iter_mut() {
                        *s *= self.opra_preamp_lin;
                    }
                    for (bq, mask) in &mut self.opra_filters {
                        bq.process_interleaved(samples, ch, *mask);
                    }
                }
                DspStageKind::Convolution => {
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
                        .process(samples, ch, active_rate, &cfg.procedural_eq.nodes);
                }
            }
        }

        for &s in samples.iter() {
            if s.abs() >= 1.0 {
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
    bank: &mut Vec<(RampedBiquad, PeQChannel)>,
    bands: &[PeQBand],
    sample_rate: f64,
    channels: usize,
) {
    if bank.len() != bands.len() {
        bank.clear();
        for b in bands {
            let c = BiquadCoeffs::from_band(b, sample_rate);
            bank.push((RampedBiquad::new(c, channels), b.channel));
        }
    } else {
        for ((bq, mask), b) in bank.iter_mut().zip(bands.iter()) {
            let c = BiquadCoeffs::from_band(b, sample_rate);
            bq.set_target(c);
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
}
