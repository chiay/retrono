use crate::src::resample_offline;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex};
use retrono_core::{CoreError, CoreResult};
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

const BLOCK_SIZE: usize = 1024;
const FFT_SIZE: usize = BLOCK_SIZE * 2;
const COMPLEX_BINS: usize = FFT_SIZE / 2 + 1;

#[derive(Debug, Clone)]
pub struct ImpulseResponse {
    pub sample_rate: u32,
    pub channels: usize,
    /// Matrix entries in `[out_ch][in_ch]`, each storing normalized `f64` taps.
    /// Length 1 = mono shared, 2 = dual mono (L, R), 4 = true stereo (LL, LR, RL, RR).
    pub taps: Vec<Vec<f64>>,
    pub gain_db: f64,
}

pub fn load_ir_from_path(path: &Path, target_rate: u32, true_stereo: bool) -> CoreResult<ImpulseResponse> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "wav" => load_ir_wav_file(path, target_rate, true_stereo),
        "cfg" => load_ir_cfg(path, target_rate, true_stereo),
        "zip" => load_ir_zip(path, target_rate, true_stereo),
        _ => Err(CoreError::Unsupported(format!(
            "unsupported IR file format: .{ext}"
        ))),
    }
}

fn load_ir_wav_bytes(bytes: &[u8], target_rate: u32, true_stereo: bool) -> CoreResult<ImpulseResponse> {
    let mut reader = hound::WavReader::new(std::io::Cursor::new(bytes))
        .map_err(|e| CoreError::Backend(format!("IR wav read: {e}")))?;
    let spec = reader.spec();
    let ch = spec.channels.max(1) as usize;
    let interleaved: Vec<f64> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .map(|s| s.unwrap_or(0.0) as f64)
            .collect(),
        hound::SampleFormat::Int => {
            let max_val = ((1i64 << (spec.bits_per_sample.saturating_sub(1).max(1))) - 1) as f64;
            reader
                .samples::<i32>()
                .map(|s| s.unwrap_or(0) as f64 / max_val)
                .collect()
        }
    };
    let resampled = if target_rate > 0 && spec.sample_rate != target_rate {
        resample_offline(&interleaved, ch, spec.sample_rate, target_rate)
    } else {
        interleaved
    };
    let out_sr = if target_rate > 0 { target_rate } else { spec.sample_rate };
    let frames = resampled.len() / ch;
    let mut deinter = vec![Vec::with_capacity(frames); ch];
    for f in resampled.chunks_exact(ch) {
        for (c, &v) in f.iter().enumerate() {
            deinter[c].push(v);
        }
    }
    let taps = if ch >= 4 && true_stereo {
        deinter.into_iter().take(4).collect()
    } else if ch >= 2 {
        deinter.into_iter().take(2).collect()
    } else {
        deinter
    };
    Ok(ImpulseResponse {
        sample_rate: out_sr,
        channels: taps.len(),
        taps,
        gain_db: 0.0,
    })
}

fn load_ir_wav_file(path: &Path, target_rate: u32, true_stereo: bool) -> CoreResult<ImpulseResponse> {
    let bytes = std::fs::read(path)?;
    load_ir_wav_bytes(&bytes, target_rate, true_stereo)
}

const MAX_IR_ZIP_BYTES: u64 = 64 * 1024 * 1024;

fn load_ir_cfg(path: &Path, target_rate: u32, true_stereo: bool) -> CoreResult<ImpulseResponse> {
    let text = std::fs::read_to_string(path)?;
    let base_dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let canon_base = std::fs::canonicalize(base_dir).map_err(|e| {
        CoreError::Unsupported(format!("cannot canonicalize REW .cfg base directory: {e}"))
    })?;
    let mut wav_paths: Vec<PathBuf> = Vec::new();
    let mut gain_db = 0.0f64;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains(".wav") {
            let candidate = line
                .split_whitespace()
                .find(|t| t.to_ascii_lowercase().ends_with(".wav"))
                .unwrap_or(line)
                .trim_matches('"');
            let p = Path::new(candidate);
            if p.is_absolute()
                || p.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                return Err(CoreError::Unsupported(format!(
                    "REW .cfg references disallowed .wav path: {candidate}"
                )));
            }
            let joined = base_dir.join(p);
            let canon_wav = std::fs::canonicalize(&joined).map_err(|e| {
                CoreError::Unsupported(format!(
                    "cannot resolve REW .cfg .wav path '{candidate}': {e}"
                ))
            })?;
            if !canon_wav.starts_with(&canon_base) {
                return Err(CoreError::Unsupported(format!(
                    "REW .cfg .wav path escapes config directory: {candidate}"
                )));
            }
            wav_paths.push(canon_wav);
        } else if let Some(rest) = lower.strip_prefix("gain") {
            if let Some(v) = rest.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()) {
                gain_db = v;
            }
        }
    }
    if wav_paths.is_empty() {
        return Err(CoreError::Unsupported(
            "REW .cfg contains no .wav IR reference".into(),
        ));
    }
    let mut combined_taps: Vec<Vec<f64>> = Vec::new();
    let mut out_sr = target_rate;
    for wp in &wav_paths {
        let ir = load_ir_wav_file(wp, target_rate, true_stereo)?;
        if out_sr == 0 {
            out_sr = ir.sample_rate;
        }
        if combined_taps.len() + ir.taps.len() <= 4 {
            combined_taps.extend(ir.taps);
        } else {
            break;
        }
    }
    let taps = if combined_taps.len() >= 4 && true_stereo {
        combined_taps.into_iter().take(4).collect()
    } else if combined_taps.len() >= 2 {
        combined_taps.into_iter().take(2).collect()
    } else {
        combined_taps
    };
    Ok(ImpulseResponse {
        sample_rate: out_sr,
        channels: taps.len(),
        taps,
        gain_db,
    })
}

fn load_ir_zip(path: &Path, target_rate: u32, true_stereo: bool) -> CoreResult<ImpulseResponse> {
    let file = std::fs::File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| CoreError::Backend(format!("IR zip open: {e}")))?;

    let mut best_idx: Option<usize> = None;
    let mut best_score = u32::MAX;
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        let Ok(raw_name) = entry.name() else {
            continue;
        };
        let name = raw_name.to_ascii_lowercase();
        if !name.ends_with(".wav") {
            continue;
        }
        let mut score = 100_000u32;
        if target_rate > 0 {
            let rate_str = target_rate.to_string();
            let khz_str = format!("{}k", target_rate / 1000);
            if name.contains(&rate_str) || name.contains(&khz_str) {
                score = 0;
            } else {
                score = 10_000;
            }
        }
        if score < best_score {
            best_score = score;
            best_idx = Some(i);
        }
    }

    let idx = best_idx
        .ok_or_else(|| CoreError::Unsupported("IR zip contains no .wav file".into()))?;
    let mut entry = archive
        .by_index(idx)
        .map_err(|e| CoreError::Backend(format!("IR zip entry: {e}")))?;
    if entry.size() > MAX_IR_ZIP_BYTES {
        return Err(CoreError::Unsupported(
            "IR zip entry exceeds 64 MB safety limit".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(entry.size().min(MAX_IR_ZIP_BYTES) as usize);
    entry
        .by_ref()
        .take(MAX_IR_ZIP_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IR_ZIP_BYTES {
        return Err(CoreError::Unsupported(
            "IR zip entry exceeds 64 MB safety limit".into(),
        ));
    }
    load_ir_wav_bytes(&bytes, target_rate, true_stereo)
}

struct PartitionedFilter {
    ir_parts: Vec<Vec<Complex<f64>>>,
    fdl: Vec<Vec<Complex<f64>>>,
    fdl_pos: usize,
}

impl PartitionedFilter {
    fn from_taps(taps: &[f64], fft: &Arc<dyn RealToComplex<f64>>, scratch: &mut [Complex<f64>]) -> Self {
        let n_parts = taps.len().div_ceil(BLOCK_SIZE).max(1);
        let mut ir_parts = Vec::with_capacity(n_parts);
        let mut time_buf = vec![0.0f64; FFT_SIZE];
        for p in 0..n_parts {
            time_buf.fill(0.0);
            let start = p * BLOCK_SIZE;
            if start < taps.len() {
                let end = (start + BLOCK_SIZE).min(taps.len());
                time_buf[..end - start].copy_from_slice(&taps[start..end]);
            }
            let mut spec = vec![Complex::new(0.0, 0.0); COMPLEX_BINS];
            let _ = fft.process_with_scratch(&mut time_buf, &mut spec, scratch);
            ir_parts.push(spec);
        }
        let fdl = vec![vec![Complex::new(0.0, 0.0); COMPLEX_BINS]; n_parts];
        Self {
            ir_parts,
            fdl,
            fdl_pos: 0,
        }
    }

    fn reset(&mut self) {
        for slot in &mut self.fdl {
            slot.fill(Complex::new(0.0, 0.0));
        }
        self.fdl_pos = 0;
    }

    fn process_spectrum(&mut self, in_spec: &[Complex<f64>], accum_spec: &mut [Complex<f64>]) {
        let n_parts = self.ir_parts.len();
        self.fdl[self.fdl_pos].copy_from_slice(in_spec);
        for p in 0..n_parts {
            let fdl_idx = (self.fdl_pos + n_parts - p) % n_parts;
            let x = &self.fdl[fdl_idx];
            let h = &self.ir_parts[p];
            for k in 0..COMPLEX_BINS {
                accum_spec[k] += x[k] * h[k];
            }
        }
        self.fdl_pos = (self.fdl_pos + 1) % n_parts;
    }
}

/// Uniform partitioned overlap-save FFT convolver (zero allocations during `process`).
pub struct PartitionedConvolver {
    fft: Arc<dyn RealToComplex<f64>>,
    ifft: Arc<dyn ComplexToReal<f64>>,
    fft_scratch: Vec<Complex<f64>>,
    ifft_scratch: Vec<Complex<f64>>,
    filters: Vec<PartitionedFilter>, // 2=(L,R independent), 4=(LL,LR,RL,RR)
    in_fifo_l: Vec<f64>,
    in_fifo_r: Vec<f64>,
    in_read: usize,
    prev_l: Vec<f64>,
    prev_r: Vec<f64>,
    time_buf: Vec<f64>,
    spec_l: Vec<Complex<f64>>,
    spec_r: Vec<Complex<f64>>,
    out_spec_l: Vec<Complex<f64>>,
    out_spec_r: Vec<Complex<f64>>,
    out_fifo_l: Vec<f64>,
    out_fifo_r: Vec<f64>,
    out_read: usize,
    extra_ch_fifos: Vec<VecDeque<f64>>,
    inv_fft_scale: f64,
    ir_gain_db: f64,
    gain_lin: f64,
    loaded_path: Option<PathBuf>,
    loaded_rate: u32,
    loaded_true_stereo: bool,
}

impl PartitionedConvolver {
    pub fn from_ir(ir: &ImpulseResponse, extra_gain_db: f64) -> Self {
        let mut planner = RealFftPlanner::<f64>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let ifft = planner.plan_fft_inverse(FFT_SIZE);
        let mut fft_scratch = fft.make_scratch_vec();
        let ifft_scratch = ifft.make_scratch_vec();

        // For mono IRs, instantiate two independent filters (separate FDL per channel) so L and R never collapse.
        let filters: Vec<PartitionedFilter> = if ir.taps.len() == 1 {
            vec![
                PartitionedFilter::from_taps(&ir.taps[0], &fft, &mut fft_scratch),
                PartitionedFilter::from_taps(&ir.taps[0], &fft, &mut fft_scratch),
            ]
        } else {
            ir.taps
                .iter()
                .map(|t| PartitionedFilter::from_taps(t, &fft, &mut fft_scratch))
                .collect()
        };

        Self {
            fft,
            ifft,
            fft_scratch,
            ifft_scratch,
            filters,
            in_fifo_l: Vec::with_capacity(BLOCK_SIZE * 4),
            in_fifo_r: Vec::with_capacity(BLOCK_SIZE * 4),
            in_read: 0,
            prev_l: vec![0.0; BLOCK_SIZE],
            prev_r: vec![0.0; BLOCK_SIZE],
            time_buf: vec![0.0; FFT_SIZE],
            spec_l: vec![Complex::new(0.0, 0.0); COMPLEX_BINS],
            spec_r: vec![Complex::new(0.0, 0.0); COMPLEX_BINS],
            out_spec_l: vec![Complex::new(0.0, 0.0); COMPLEX_BINS],
            out_spec_r: vec![Complex::new(0.0, 0.0); COMPLEX_BINS],
            out_fifo_l: Vec::with_capacity(BLOCK_SIZE * 4),
            out_fifo_r: Vec::with_capacity(BLOCK_SIZE * 4),
            out_read: 0,
            extra_ch_fifos: Vec::new(),
            inv_fft_scale: 1.0 / FFT_SIZE as f64,
            ir_gain_db: ir.gain_db,
            gain_lin: 10_f64.powf((ir.gain_db + extra_gain_db) / 20.0),
            loaded_path: None,
            loaded_rate: ir.sample_rate,
            loaded_true_stereo: ir.channels >= 4,
        }
    }

    pub fn load_file(path: &Path, sample_rate: u32, extra_gain_db: f64, true_stereo: bool) -> CoreResult<Self> {
        let ir = load_ir_from_path(path, sample_rate, true_stereo)?;
        let mut conv = Self::from_ir(&ir, extra_gain_db);
        conv.loaded_path = Some(path.to_path_buf());
        conv.loaded_rate = sample_rate;
        conv.loaded_true_stereo = true_stereo;
        Ok(conv)
    }

    pub fn matches(&self, path: &Path, sample_rate: u32, true_stereo: bool) -> bool {
        self.loaded_path.as_deref() == Some(path)
            && self.loaded_rate == sample_rate
            && self.loaded_true_stereo == true_stereo
    }

    pub fn set_extra_gain_db(&mut self, gain_db: f64) {
        self.gain_lin = 10_f64.powf((self.ir_gain_db + gain_db) / 20.0);
    }

    pub fn ir_gain_db(&self) -> f64 {
        self.ir_gain_db
    }

    pub fn reset(&mut self) {
        self.in_fifo_l.clear();
        self.in_fifo_r.clear();
        self.in_read = 0;
        self.prev_l.fill(0.0);
        self.prev_r.fill(0.0);
        self.out_fifo_l.clear();
        self.out_fifo_r.clear();
        self.out_read = 0;
        for fifo in &mut self.extra_ch_fifos {
            fifo.clear();
            fifo.resize(BLOCK_SIZE, 0.0);
        }
        for f in &mut self.filters {
            f.reset();
        }
    }

    pub fn process(&mut self, samples: &mut [f64], channels: usize) {
        if self.filters.is_empty() {
            return;
        }
        let ch = channels.max(1);
        let extra = ch.saturating_sub(2);
        if self.extra_ch_fifos.len() != extra {
            self.extra_ch_fifos.clear();
            for _ in 0..extra {
                let mut q = VecDeque::with_capacity(BLOCK_SIZE * 4);
                q.resize(BLOCK_SIZE, 0.0);
                self.extra_ch_fifos.push(q);
            }
        }
        for frame in samples.chunks_exact_mut(ch) {
            self.in_fifo_l.push(frame[0]);
            self.in_fifo_r.push(if ch >= 2 { frame[1] } else { frame[0] });
            // Time-align channels 2..ch to match the BLOCK_SIZE convolution latency of L/R.
            for (ei, fifo) in self.extra_ch_fifos.iter_mut().enumerate() {
                fifo.push_back(frame[2 + ei]);
                frame[2 + ei] = fifo.pop_front().unwrap_or(0.0) * self.gain_lin;
            }
        }

        while self.in_fifo_l.len() - self.in_read >= BLOCK_SIZE {
            let r = self.in_read;
            // Forward FFT Left
            self.time_buf[..BLOCK_SIZE].copy_from_slice(&self.prev_l);
            self.time_buf[BLOCK_SIZE..].copy_from_slice(&self.in_fifo_l[r..r + BLOCK_SIZE]);
            self.prev_l.copy_from_slice(&self.in_fifo_l[r..r + BLOCK_SIZE]);
            let _ = self.fft.process_with_scratch(&mut self.time_buf, &mut self.spec_l, &mut self.fft_scratch);

            // Forward FFT Right
            self.time_buf[..BLOCK_SIZE].copy_from_slice(&self.prev_r);
            self.time_buf[BLOCK_SIZE..].copy_from_slice(&self.in_fifo_r[r..r + BLOCK_SIZE]);
            self.prev_r.copy_from_slice(&self.in_fifo_r[r..r + BLOCK_SIZE]);
            let _ = self.fft.process_with_scratch(&mut self.time_buf, &mut self.spec_r, &mut self.fft_scratch);

            self.out_spec_l.fill(Complex::new(0.0, 0.0));
            self.out_spec_r.fill(Complex::new(0.0, 0.0));

            match self.filters.len() {
                1 | 2 | 3 => {
                    self.filters[0].process_spectrum(&self.spec_l, &mut self.out_spec_l);
                    if self.filters.len() >= 2 {
                        self.filters[1].process_spectrum(&self.spec_r, &mut self.out_spec_r);
                    }
                }
                _ => {
                    // True-stereo 4-ch matrix: [LL, LR, RL, RR]
                    self.filters[0].process_spectrum(&self.spec_l, &mut self.out_spec_l);
                    self.filters[1].process_spectrum(&self.spec_l, &mut self.out_spec_r);
                    self.filters[2].process_spectrum(&self.spec_r, &mut self.out_spec_l);
                    self.filters[3].process_spectrum(&self.spec_r, &mut self.out_spec_r);
                }
            }

            // Inverse FFT Left
            let _ = self.ifft.process_with_scratch(&mut self.out_spec_l, &mut self.time_buf, &mut self.ifft_scratch);
            for &v in &self.time_buf[BLOCK_SIZE..] {
                self.out_fifo_l.push(v * self.inv_fft_scale * self.gain_lin);
            }
            // Inverse FFT Right
            let _ = self.ifft.process_with_scratch(&mut self.out_spec_r, &mut self.time_buf, &mut self.ifft_scratch);
            for &v in &self.time_buf[BLOCK_SIZE..] {
                self.out_fifo_r.push(v * self.inv_fft_scale * self.gain_lin);
            }

            self.in_read += BLOCK_SIZE;
            if self.in_read == self.in_fifo_l.len() {
                self.in_fifo_l.clear();
                self.in_fifo_r.clear();
                self.in_read = 0;
            } else if self.in_read >= BLOCK_SIZE * 4 {
                self.in_fifo_l.drain(..self.in_read);
                self.in_fifo_r.drain(..self.in_read);
                self.in_read = 0;
            }
        }

        let avail = (self.out_fifo_l.len() - self.out_read)
            .min(self.out_fifo_r.len() - self.out_read);
        let want_frames = samples.len() / ch;
        let emit = avail.min(want_frames);
        let or = self.out_read;
        for f in 0..emit {
            let base = f * ch;
            samples[base] = self.out_fifo_l[or + f];
            if ch >= 2 {
                samples[base + 1] = self.out_fifo_r[or + f];
            }
        }
        if emit < want_frames {
            for f in emit..want_frames {
                let base = f * ch;
                samples[base] = 0.0;
                if ch >= 2 {
                    samples[base + 1] = 0.0;
                }
            }
        }
        if emit > 0 {
            self.out_read += emit;
            if self.out_read == self.out_fifo_l.len()
                && self.out_read == self.out_fifo_r.len()
            {
                self.out_fifo_l.clear();
                self.out_fifo_r.clear();
                self.out_read = 0;
            } else if self.out_read >= BLOCK_SIZE * 4 {
                self.out_fifo_l.drain(..self.out_read);
                self.out_fifo_r.drain(..self.out_read);
                self.out_read = 0;
            }
        }
    }

    pub fn flush_remaining(&mut self, channels: usize, out: &mut Vec<f64>) {
        let n_parts = self
            .filters
            .iter()
            .map(|f| f.ir_parts.len())
            .max()
            .unwrap_or(1)
            .max(1);
        let ch = channels.max(1);
        let total_frames = n_parts * BLOCK_SIZE;
        let mut block = vec![0.0f64; BLOCK_SIZE * ch];
        let mut flushed = 0usize;
        while flushed < total_frames {
            block.fill(0.0);
            self.process(&mut block, ch);
            out.extend_from_slice(&block);
            flushed += BLOCK_SIZE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "retrono_ir_cfg_{label}_{}_{}",
                std::process::id(),
                id
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_impulse_wav(path: &Path) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        writer.write_sample(1.0f32).unwrap();
        writer.write_sample(0.0f32).unwrap();
        writer.finalize().unwrap();
    }

    #[test]
    fn load_ir_cfg_accepts_valid_relative_wav_and_subdir() {
        let tmp = TempDirGuard::new("valid");
        let sub = tmp.path().join("filters");
        std::fs::create_dir_all(&sub).unwrap();
        write_impulse_wav(&tmp.path().join("left.wav"));
        write_impulse_wav(&sub.join("right.wav"));

        let cfg = tmp.path().join("room.cfg");
        std::fs::write(&cfg, "gain -3.5\nleft.wav\nfilters/right.wav\n").unwrap();

        let ir = load_ir_cfg(&cfg, 48_000, false).unwrap();
        assert_eq!(ir.sample_rate, 48_000);
        assert_eq!(ir.channels, 2);
        assert!((ir.gain_db - -3.5).abs() < 1e-9);
    }

    #[test]
    fn load_ir_cfg_rejects_parent_dir_traversal() {
        let tmp = TempDirGuard::new("traversal");
        let sub = tmp.path().join("cfg_dir");
        std::fs::create_dir_all(&sub).unwrap();
        write_impulse_wav(&tmp.path().join("outside.wav"));
        write_impulse_wav(&sub.join("inside.wav"));

        let cfg_escape = sub.join("escape.cfg");
        std::fs::write(&cfg_escape, "../outside.wav\n").unwrap();
        let err = load_ir_cfg(&cfg_escape, 48_000, false).unwrap_err();
        assert!(matches!(err, CoreError::Unsupported(_)), "unexpected err: {err:?}");

        let cfg_bounce = sub.join("bounce.cfg");
        std::fs::write(&cfg_bounce, "nested/../inside.wav\n").unwrap();
        let err = load_ir_cfg(&cfg_bounce, 48_000, false).unwrap_err();
        assert!(matches!(err, CoreError::Unsupported(_)), "unexpected err: {err:?}");
    }

    #[test]
    fn load_ir_cfg_rejects_absolute_wav_path() {
        let tmp = TempDirGuard::new("abs");
        let wav = tmp.path().join("abs.wav");
        write_impulse_wav(&wav);

        let cfg = tmp.path().join("abs.cfg");
        std::fs::write(&cfg, format!("{}\n", wav.display())).unwrap();
        let err = load_ir_cfg(&cfg, 48_000, false).unwrap_err();
        assert!(matches!(err, CoreError::Unsupported(_)), "unexpected err: {err:?}");
    }

    #[cfg(windows)]
    #[test]
    fn load_ir_cfg_rejects_rooted_and_drive_relative_paths() {
        let tmp = TempDirGuard::new("winpaths");
        let cfg_root = tmp.path().join("root.cfg");
        std::fs::write(&cfg_root, "\\ir.wav\n").unwrap();
        let err = load_ir_cfg(&cfg_root, 48_000, false).unwrap_err();
        assert!(matches!(err, CoreError::Unsupported(_)), "unexpected err: {err:?}");

        let cfg_drive = tmp.path().join("drive.cfg");
        std::fs::write(&cfg_drive, "C:ir.wav\n").unwrap();
        let err = load_ir_cfg(&cfg_drive, 48_000, false).unwrap_err();
        assert!(matches!(err, CoreError::Unsupported(_)), "unexpected err: {err:?}");
    }

    #[test]
    fn load_ir_cfg_rejects_symlink_escape_when_supported() {
        let tmp = TempDirGuard::new("symlink");
        let sub = tmp.path().join("cfg_dir");
        std::fs::create_dir_all(&sub).unwrap();
        let outside = tmp.path().join("outside.wav");
        write_impulse_wav(&outside);
        let link = sub.join("link.wav");

        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link);
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&outside, &link);

        if linked.is_ok() {
            let cfg = sub.join("link.cfg");
            std::fs::write(&cfg, "link.wav\n").unwrap();
            let err = load_ir_cfg(&cfg, 48_000, false).unwrap_err();
            assert!(matches!(err, CoreError::Unsupported(_)), "unexpected err: {err:?}");
        }
    }
}
