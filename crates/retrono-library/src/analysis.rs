use ebur128::{EbuR128, Mode};
use retrono_audio::decoder::open_decoder;
use retrono_core::{
    ACOUSTIC_DIMS, CoreError, CoreResult, DecodedChunk, SampleEncoding, TrackAnalysis,
    WAVEFORM_BINS,
};
use retrono_dsp::src::DsdToPcmDecimator;
use rustfft::{Fft, FftPlanner, num_complex::Complex};
use std::f32::consts::PI;
use std::path::Path;
use std::sync::Arc;

const SILENCE_THRESH: f64 = 1e-3; // -60 dBFS
const FFT_SIZE: usize = 2048;
const FFT_HOP: usize = 1024;
const COARSE_MAX: usize = 16_384;

/// Reusable per-worker analyzer that caches the FFT plan and Hann window across tracks.
pub struct TrackAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    hann: Vec<f32>,
    fft_buf: Vec<Complex<f32>>,
    prev_mag: Vec<f32>,
}

impl Default for TrackAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl TrackAnalyzer {
    pub fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let hann: Vec<f32> = (0..FFT_SIZE)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos()))
            .collect();
        Self {
            fft,
            hann,
            fft_buf: vec![Complex::new(0.0f32, 0.0f32); FFT_SIZE],
            prev_mag: vec![0.0f32; FFT_SIZE / 2],
        }
    }

    pub fn analyze_file(&mut self, track_id: i64, path: &Path) -> CoreResult<TrackAnalysis> {
        self.prev_mag.fill(0.0);
        analyze_file_with_resources(
            track_id,
            path,
            &*self.fft,
            &self.hann,
            &mut self.fft_buf,
            &mut self.prev_mag,
        )
    }
}

pub fn analyze_file(track_id: i64, path: &Path) -> CoreResult<TrackAnalysis> {
    TrackAnalyzer::new().analyze_file(track_id, path)
}

fn analyze_file_with_resources(
    track_id: i64,
    path: &Path,
    fft: &dyn Fft<f32>,
    hann: &[f32],
    fft_buf: &mut [Complex<f32>],
    prev_mag: &mut [f32],
) -> CoreResult<TrackAnalysis> {
    let mut decoder = open_decoder(path)?;
    let fmt = decoder.format();
    let channels = fmt.channels.max(1) as usize;
    let is_dsd = matches!(fmt.encoding, SampleEncoding::Dsd { .. });
    let out_rate = if is_dsd {
        (fmt.sample_rate / 16).max(44_100)
    } else {
        fmt.sample_rate.max(1)
    };

    let mut ebu = EbuR128::new(
        channels as u32,
        out_rate,
        Mode::I | Mode::TRUE_PEAK | Mode::SAMPLE_PEAK,
    )
    .map_err(|e| CoreError::Backend(format!("ebur128 init: {e}")))?;

    let mut f64_interleaved = Vec::with_capacity(8192);
    let mut dsd_dec = DsdToPcmDecimator::new();
    let mut dsd_f64 = Vec::with_capacity(8192);
    let mut total_frames: u64 = 0;
    let mut first_non_silent: Option<u64> = None;
    let mut last_non_silent: Option<u64> = None;

    // 3-second blocks for EBU-style Dynamic Range (DR) scoring.
    let block_frames = (out_rate as u64) * 3;
    let mut cur_block_frames: u64 = 0;
    let mut cur_block_sq_sum: f64 = 0.0;
    let mut cur_block_peak: f64 = 0.0;
    let mut block_rms = Vec::<f64>::new();
    let mut block_peaks = Vec::<f64>::new();

    // Waveform peak envelope accumulator (downsampled to exactly 2048 bins at end).
    let est_frames = (decoder.duration_secs().max(0.0) * out_rate as f64) as usize;
    let mut wf_bins = vec![0.0f32; WAVEFORM_BINS];
    let mut coarse_peaks = Vec::<f32>::with_capacity(COARSE_MAX.min(est_frames / 64 + 16));
    let use_direct_bins = est_frames >= WAVEFORM_BINS;

    // Acoustic feature extraction (23D pure-Rust spectral + chroma vector).
    let mut mono_buf = Vec::<f32>::with_capacity(FFT_SIZE * 4);
    let mut mono_read = 0usize;
    let mut feat = AcousticAccum::new();

    let inv_i32 = 1.0 / (i32::MAX as f64 + 1.0);

    while let Some(chunk) = decoder.next_chunk()? {
        f64_interleaved.clear();
        match chunk {
            DecodedChunk::PcmI32(ref v) => {
                if v.is_empty() {
                    continue;
                }
                f64_interleaved.extend(v.iter().map(|&s| s as f64 * inv_i32));
            }
            DecodedChunk::PcmF64(ref v) => {
                if v.is_empty() {
                    continue;
                }
                f64_interleaved.extend_from_slice(v);
            }
            DecodedChunk::DsdBytes(ref dsd) => {
                dsd_dec.decimate_to_f64(dsd, channels, &mut dsd_f64);
                if dsd_f64.is_empty() {
                    continue;
                }
                f64_interleaved.extend_from_slice(&dsd_f64);
            }
        }
        let frames = f64_interleaved.len() / channels;
        if frames == 0 {
            continue;
        }

        let mut chunk_peak = 0.0f32;

        for f in 0..frames {
            let mut frame_peak = 0.0f64;
            let mut mono_sum = 0.0f64;
            let base = f * channels;
            for ch in 0..channels {
                let s = f64_interleaved[base + ch];
                let a = s.abs();
                if a > frame_peak {
                    frame_peak = a;
                }
                cur_block_sq_sum += s * s;
                mono_sum += s;
            }
            if frame_peak > cur_block_peak {
                cur_block_peak = frame_peak;
            }
            if frame_peak as f32 > chunk_peak {
                chunk_peak = frame_peak as f32;
            }

            let abs_frame = total_frames + f as u64;
            if frame_peak >= SILENCE_THRESH {
                if first_non_silent.is_none() {
                    first_non_silent = Some(abs_frame);
                }
                last_non_silent = Some(abs_frame);
            }

            if use_direct_bins {
                let bin = ((abs_frame as u128 * WAVEFORM_BINS as u128) / est_frames as u128)
                    .min((WAVEFORM_BINS - 1) as u128) as usize;
                if frame_peak as f32 > wf_bins[bin] {
                    wf_bins[bin] = frame_peak as f32;
                }
            }

            mono_buf.push((mono_sum / channels as f64) as f32);
            cur_block_frames += 1;
            if cur_block_frames >= block_frames {
                let rms = (cur_block_sq_sum / (cur_block_frames as f64 * channels as f64)).sqrt();
                block_rms.push(rms);
                block_peaks.push(cur_block_peak);
                cur_block_frames = 0;
                cur_block_sq_sum = 0.0;
                cur_block_peak = 0.0;
            }
        }

        if !use_direct_bins {
            coarse_peaks.push(chunk_peak);
        }

        ebu.add_frames_f64(&f64_interleaved)
            .map_err(|e| CoreError::Backend(format!("ebur128 process: {e}")))?;

        while mono_buf.len() - mono_read >= FFT_SIZE {
            feat.push_window(
                &mono_buf[mono_read..mono_read + FFT_SIZE],
                hann,
                fft,
                fft_buf,
                prev_mag,
                out_rate as f32,
            );
            mono_read += FFT_HOP;
            if mono_read >= FFT_SIZE * 4 {
                mono_buf.drain(0..mono_read);
                mono_read = 0;
            }
        }

        total_frames += frames as u64;
    }

    if cur_block_frames > out_rate as u64 / 2 {
        let rms = (cur_block_sq_sum / (cur_block_frames as f64 * channels as f64)).sqrt();
        block_rms.push(rms);
        block_peaks.push(cur_block_peak);
    }

    let lufs_integrated = match ebu.loudness_global() {
        Ok(v) if v.is_finite() => v,
        _ => -70.0,
    };

    let mut max_tp = 0.0f64;
    for ch in 0..channels {
        if let Ok(tp) = ebu.true_peak(ch as u32) {
            if tp > max_tp {
                max_tp = tp;
            }
        }
    }
    let true_peak_db = if max_tp > 1e-12 {
        (20.0 * max_tp.log10()).clamp(-96.0, 24.0)
    } else {
        -96.0
    };

    let dynamic_range = compute_dr(&mut block_rms, &mut block_peaks);
    let sr_f64 = out_rate as f64;
    let silence_start_ms = first_non_silent
        .map(|f| (f as f64 * 1000.0 / sr_f64).round() as u64)
        .unwrap_or(0);
    let silence_end_ms = last_non_silent
        .map(|f| ((f + 1) as f64 * 1000.0 / sr_f64).round() as u64)
        .unwrap_or((total_frames as f64 * 1000.0 / sr_f64).round() as u64);

    if !use_direct_bins && !coarse_peaks.is_empty() {
        for (i, slot) in wf_bins.iter_mut().enumerate() {
            let start = (i * coarse_peaks.len()) / WAVEFORM_BINS;
            let end = (((i + 1) * coarse_peaks.len()) / WAVEFORM_BINS)
                .max(start + 1)
                .min(coarse_peaks.len());
            *slot = coarse_peaks[start..end]
                .iter()
                .copied()
                .fold(0.0f32, f32::max);
        }
    }

    let waveform: Vec<u8> = wf_bins
        .into_iter()
        .map(|p| (p.clamp(0.0, 1.0).powf(0.85) * 255.0).round() as u8)
        .collect();

    let embedding = feat.finalize();
    debug_assert_eq!(embedding.len(), ACOUSTIC_DIMS);

    Ok(TrackAnalysis {
        track_id,
        lufs_integrated,
        album_lufs: None,
        true_peak_db,
        dynamic_range,
        silence_start_ms,
        silence_end_ms,
        waveform,
        embedding,
    })
}

pub fn compute_album_lufs(track_lufs: &[f64]) -> Option<f64> {
    let valid: Vec<f64> = track_lufs
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > -69.0)
        .collect();
    if valid.is_empty() {
        return None;
    }
    let power_mean: f64 = valid.iter().map(|l| 10_f64.powf(l / 10.0)).sum::<f64>() / valid.len() as f64;
    if power_mean > 0.0 {
        Some(10.0 * power_mean.log10())
    } else {
        None
    }
}

fn compute_dr(block_rms: &mut [f64], block_peaks: &mut [f64]) -> f64 {
    if block_rms.is_empty() || block_peaks.is_empty() {
        return 0.0;
    }
    block_rms.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    block_peaks.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));

    let top_n = (block_rms.len() / 5).max(1);
    let rms_mean = (block_rms[..top_n].iter().map(|v| v * v).sum::<f64>() / top_n as f64).sqrt();
    let peak2 = if block_peaks.len() >= 2 {
        block_peaks[1]
    } else {
        block_peaks[0]
    };
    if rms_mean <= 1e-12 || peak2 <= 1e-12 {
        return 0.0;
    }
    let dr = 20.0 * peak2.log10() - 20.0 * rms_mean.log10();
    dr.clamp(0.0, 40.0)
}

struct AcousticAccum {
    n: f64,
    sum_rms: f64,
    sq_rms: f64,
    sum_zcr: f64,
    sq_zcr: f64,
    sum_centroid: f64,
    sum_rolloff: f64,
    sum_flatness: f64,
    sum_flux: f64,
    sum_low: f64,
    sum_mid: f64,
    sum_high: f64,
    chroma: [f64; 12],
}

impl AcousticAccum {
    fn new() -> Self {
        Self {
            n: 0.0,
            sum_rms: 0.0,
            sq_rms: 0.0,
            sum_zcr: 0.0,
            sq_zcr: 0.0,
            sum_centroid: 0.0,
            sum_rolloff: 0.0,
            sum_flatness: 0.0,
            sum_flux: 0.0,
            sum_low: 0.0,
            sum_mid: 0.0,
            sum_high: 0.0,
            chroma: [0.0; 12],
        }
    }

    fn push_window(
        &mut self,
        window: &[f32],
        hann: &[f32],
        fft: &dyn rustfft::Fft<f32>,
        fft_buf: &mut [Complex<f32>],
        prev_mag: &mut [f32],
        sample_rate: f32,
    ) {
        let mut sq = 0.0f64;
        let mut zc = 0u32;
        for i in 0..FFT_SIZE {
            let s = window[i];
            sq += (s * s) as f64;
            if i > 0 && ((window[i - 1] >= 0.0) != (s >= 0.0)) {
                zc += 1;
            }
            fft_buf[i] = Complex::new(s * hann[i], 0.0);
        }
        let rms = (sq / FFT_SIZE as f64).sqrt();
        let zcr = zc as f64 / (FFT_SIZE - 1) as f64;

        fft.process(fft_buf);
        let bins = FFT_SIZE / 2;
        let nyquist = sample_rate * 0.5;
        let bin_hz = sample_rate / FFT_SIZE as f32;

        let mut mag_sum = 0.0f64;
        let mut weighted_hz = 0.0f64;
        let mut log_sum = 0.0f64;
        let mut flux = 0.0f64;
        let mut low = 0.0f64;
        let mut mid = 0.0f64;
        let mut high = 0.0f64;
        let mut frame_chroma = [0.0f64; 12];

        for k in 1..bins {
            let re = fft_buf[k].re;
            let im = fft_buf[k].im;
            let mag = (re * re + im * im).sqrt();
            let hz = k as f32 * bin_hz;
            let mag64 = mag as f64;

            mag_sum += mag64;
            weighted_hz += mag64 * hz as f64;
            log_sum += (mag64 + 1e-12).ln();
            let diff = mag - prev_mag[k];
            if diff > 0.0 {
                flux += diff as f64;
            }
            prev_mag[k] = mag;

            if hz < 250.0 {
                low += mag64;
            } else if hz < 4000.0 {
                mid += mag64;
            } else {
                high += mag64;
            }

            if (55.0..=5000.0).contains(&hz) {
                let midi = 69.0 + 12.0 * (hz / 440.0).log2();
                let pc = (midi.round() as i32).rem_euclid(12) as usize;
                frame_chroma[pc] += mag64;
            }
        }

        let norm = mag_sum.max(1e-12);
        let centroid = (weighted_hz / norm) / nyquist.max(1.0) as f64;
        let target = mag_sum * 0.85;
        let mut acc = 0.0f64;
        let mut rolloff_bin = bins - 1;
        for k in 1..bins {
            acc += prev_mag[k] as f64;
            if acc >= target {
                rolloff_bin = k;
                break;
            }
        }
        let rolloff = rolloff_bin as f64 / bins as f64;
        let geo_mean = (log_sum / (bins - 1) as f64).exp();
        let arith_mean = mag_sum / (bins - 1) as f64;
        let flatness = (geo_mean / arith_mean.max(1e-12)).clamp(0.0, 1.0);
        let flux_norm = (flux / norm).clamp(0.0, 2.0);

        let chroma_sum = frame_chroma.iter().sum::<f64>().max(1e-12);
        for (dst, val) in self.chroma.iter_mut().zip(frame_chroma) {
            *dst += val / chroma_sum;
        }

        self.n += 1.0;
        self.sum_rms += rms;
        self.sq_rms += rms * rms;
        self.sum_zcr += zcr;
        self.sq_zcr += zcr * zcr;
        self.sum_centroid += centroid;
        self.sum_rolloff += rolloff;
        self.sum_flatness += flatness;
        self.sum_flux += flux_norm;
        self.sum_low += low / norm;
        self.sum_mid += mid / norm;
        self.sum_high += high / norm;
    }

    fn finalize(self) -> Vec<f32> {
        if self.n < 1.0 {
            return vec![0.0; ACOUSTIC_DIMS];
        }
        let n = self.n;
        let mean_rms = self.sum_rms / n;
        let var_rms = (self.sq_rms / n - mean_rms * mean_rms).max(0.0).sqrt();
        let mean_zcr = self.sum_zcr / n;
        let var_zcr = (self.sq_zcr / n - mean_zcr * mean_zcr).max(0.0).sqrt();

        let mut v = Vec::with_capacity(ACOUSTIC_DIMS);
        v.push(mean_rms as f32);
        v.push(var_rms as f32);
        v.push(mean_zcr as f32);
        v.push(var_zcr as f32);
        v.push((self.sum_centroid / n) as f32);
        v.push((self.sum_rolloff / n) as f32);
        v.push((self.sum_flatness / n) as f32);
        v.push((self.sum_flux / n) as f32);
        v.push((self.sum_low / n) as f32);
        v.push((self.sum_mid / n) as f32);
        v.push((self.sum_high / n) as f32);
        for c in self.chroma {
            v.push((c / n) as f32);
        }
        for x in &mut v {
            if !x.is_finite() {
                *x = 0.0;
            }
        }
        v
    }
}
