use crate::decoder::dsd::{dsd_to_pcm_decimate, pack_dop_v11};
use crate::decoder::open_decoder;
use crate::signal_path::build_signal_path;
use retrono_core::{
    AudioDecoder, AudioFormat, DecodedChunk, DsdStrategy, DspStage, OutputBackend, OutputConfig,
    PlaybackState, SampleEncoding, SignalPath, TrackMeta,
};
use retrono_dsp::DspChain;
use rtrb::{Consumer, Producer, RingBuffer};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const RING_CAPACITY_SAMPLES: usize = 65_536;
const CONSUME_BUF_SAMPLES: usize = 4096;

#[derive(Debug)]
pub enum EngineCtrl {
    Pause,
    Resume,
    Stop,
    Seek(f64),
    SetVolume(f32),
    SetMuted(bool),
    QueueNext(PathBuf),
}

pub struct ActivePipeline {
    ctrl_tx: flume::Sender<EngineCtrl>,
    paused: Arc<AtomicBool>,
    played_frames: Arc<AtomicU64>,
    state: Arc<Mutex<PlaybackState>>,
    join: Option<JoinHandle<()>>,
}

impl ActivePipeline {
    pub fn spawn(
        initial_path: PathBuf,
        initial_queue: VecDeque<PathBuf>,
        output_config: OutputConfig,
        mut backend: Box<dyn OutputBackend>,
        initial_volume: f32,
        initial_muted: bool,
        on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
    ) -> Self {
        let (ctrl_tx, ctrl_rx) = flume::unbounded();
        let paused = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let played_frames = Arc::new(AtomicU64::new(0));
        let volume_bits = Arc::new(AtomicU32::new(initial_volume.to_bits()));
        let muted = Arc::new(AtomicBool::new(initial_muted));

        let initial_state = PlaybackState {
            playing: true,
            volume: initial_volume,
            muted: initial_muted,
            output_config: output_config.clone(),
            queue_len: initial_queue.len(),
            ..Default::default()
        };
        let state = Arc::new(Mutex::new(initial_state));

        let paused_c = paused.clone();
        let stopped_c = stopped.clone();
        let played_c = played_frames.clone();
        let vol_c = volume_bits.clone();
        let muted_c = muted.clone();
        let state_c = state.clone();

        let join = std::thread::Builder::new()
            .name("retrono-audio".into())
            .spawn(move || {
                run_pipeline(
                    initial_path,
                    initial_queue,
                    output_config,
                    &mut *backend,
                    ctrl_rx,
                    paused_c,
                    stopped_c,
                    played_c,
                    vol_c,
                    muted_c,
                    state_c,
                    on_update,
                );
            })
            .expect("failed to spawn audio thread");

        Self {
            ctrl_tx,
            paused,
            played_frames,
            state,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: EngineCtrl) {
        match cmd {
            EngineCtrl::Pause => self.paused.store(true, Ordering::Release),
            EngineCtrl::Resume => self.paused.store(false, Ordering::Release),
            _ => {}
        }
        let _ = self.ctrl_tx.send(cmd);
    }

    pub fn snapshot(&self) -> PlaybackState {
        let mut s = self.state.lock().unwrap().clone();
        if let Some(track) = s.current_track.as_ref() {
            let sr = track.format.sample_rate.max(1) as f64;
            let div = if matches!(track.format.encoding, SampleEncoding::Dsd { .. }) {
                sr / 16.0
            } else {
                sr
            };
            s.position_secs = (self.played_frames.load(Ordering::Relaxed) as f64 / div)
                .min(s.duration_secs.max(0.0));
        }
        s
    }

    pub fn stop(mut self) {
        let _ = self.ctrl_tx.send(EngineCtrl::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for ActivePipeline {
    fn drop(&mut self) {
        let _ = self.ctrl_tx.send(EngineCtrl::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn title_from_path(path: &PathBuf) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track")
        .to_string()
}

fn stream_format_for_output(source: AudioFormat, dsd_strategy: DsdStrategy) -> AudioFormat {
    if matches!(source.encoding, SampleEncoding::Dsd { .. }) {
        AudioFormat {
            encoding: SampleEncoding::PcmInt,
            sample_rate: (source.sample_rate / 16).max(44_100),
            bit_depth: if dsd_strategy == DsdStrategy::DoP { 24 } else { 32 },
            ..source
        }
    } else {
        source
    }
}

#[allow(clippy::too_many_arguments)]
fn run_pipeline(
    first_path: PathBuf,
    mut queue: VecDeque<PathBuf>,
    config: OutputConfig,
    backend: &mut dyn OutputBackend,
    ctrl_rx: flume::Receiver<EngineCtrl>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    played_frames: Arc<AtomicU64>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    state: Arc<Mutex<PlaybackState>>,
    on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
) {
    let mut current_path = first_path;
    let mut active_out_fmt: Option<AudioFormat> = None;

    let (mut prod, mut cons): (Producer<i32>, Consumer<i32>) =
        RingBuffer::new(RING_CAPACITY_SAMPLES);
    let mut consume_buf = [0i32; CONSUME_BUF_SAMPLES];
    let mut scratch_pcm = Vec::with_capacity(8192);
    let mut dsp = DspChain::new();
    let mut dop_toggle = false;

    loop {
        if stopped.load(Ordering::Acquire) {
            break;
        }

        let mut decoder: Box<dyn AudioDecoder> = match open_decoder(&current_path) {
            Ok(d) => d,
            Err(_) => break,
        };
        let src_fmt = decoder.format();
        let out_fmt = stream_format_for_output(src_fmt, config.dsd_strategy);

        // Only drain/reopen hardware when the format changes (same-format tracks splice gaplessly).
        if active_out_fmt != Some(out_fmt) {
            drain_ring(&mut cons, backend, active_out_fmt.map(|f| f.channels as usize).unwrap_or(2), &mut consume_buf);
            if active_out_fmt.is_some() && config.resync_delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(config.resync_delay_ms as u64));
            }
            let out_stage = match backend.open(out_fmt, &config) {
                Ok(stage) => stage,
                Err(_) => break,
            };
            let dsp_names = if dsp.is_empty() { Vec::new() } else { vec!["Retrono DSP".into()] };
            let path: SignalPath = build_signal_path(
                src_fmt,
                config.dsd_strategy,
                &dsp_names,
                out_stage.clone(),
                None,
                false,
            );
            {
                let mut s = state.lock().unwrap();
                s.active_device = Some(out_stage.name);
                s.signal_path = path;
            }
            active_out_fmt = Some(out_fmt);
        } else {
            let dsp_names = if dsp.is_empty() { Vec::new() } else { vec!["Retrono DSP".into()] };
            let mut s = state.lock().unwrap();
            let out_stage = s
                .signal_path
                .stages
                .last()
                .cloned()
                .unwrap_or_else(|| retrono_core::SignalStage {
                    name: backend.name().into(),
                    detail: "Output".into(),
                    quality: retrono_core::SignalQuality::Lossless,
                });
            s.signal_path = build_signal_path(
                src_fmt,
                config.dsd_strategy,
                &dsp_names,
                out_stage,
                None,
                false,
            );
        }

        played_frames.store(0, Ordering::Relaxed);
        {
            let mut s = state.lock().unwrap();
            s.playing = !paused.load(Ordering::Relaxed);
            s.duration_secs = decoder.duration_secs();
            s.position_secs = 0.0;
            s.queue_len = queue.len();
            s.current_track = Some(TrackMeta {
                path: current_path.clone(),
                title: title_from_path(&current_path),
                artist: None,
                album: None,
                artwork_path: None,
                format: src_fmt,
                duration_secs: decoder.duration_secs(),
            });
            on_update(s.clone());
        }

        let channels = out_fmt.channels.max(1) as usize;
        let mut eof = false;

        while !eof && !stopped.load(Ordering::Acquire) {
            while let Ok(cmd) = ctrl_rx.try_recv() {
                match cmd {
                    EngineCtrl::Stop => {
                        stopped.store(true, Ordering::Release);
                    }
                    EngineCtrl::Pause => {
                        paused.store(true, Ordering::Release);
                        let mut s = state.lock().unwrap();
                        s.playing = false;
                        on_update(s.clone());
                    }
                    EngineCtrl::Resume => {
                        paused.store(false, Ordering::Release);
                        let mut s = state.lock().unwrap();
                        s.playing = true;
                        on_update(s.clone());
                    }
                    EngineCtrl::Seek(pos) => {
                        if decoder.seek(pos).is_ok() {
                            while cons.pop().is_ok() {}
                            let div = out_fmt.sample_rate as f64;
                            played_frames.store((pos.max(0.0) * div) as u64, Ordering::Relaxed);
                            let mut s = state.lock().unwrap();
                            s.position_secs = pos.clamp(0.0, s.duration_secs);
                            on_update(s.clone());
                        }
                    }
                    EngineCtrl::SetVolume(v) => {
                        let v = v.clamp(0.0, 1.0);
                        volume_bits.store(v.to_bits(), Ordering::Relaxed);
                        let mut s = state.lock().unwrap();
                        s.volume = v;
                        on_update(s.clone());
                    }
                    EngineCtrl::SetMuted(m) => {
                        muted.store(m, Ordering::Relaxed);
                        let mut s = state.lock().unwrap();
                        s.muted = m;
                        on_update(s.clone());
                    }
                    EngineCtrl::QueueNext(p) => {
                        queue.push_back(p);
                        let mut s = state.lock().unwrap();
                        s.queue_len = queue.len();
                        on_update(s.clone());
                    }
                }
            }
            if stopped.load(Ordering::Acquire) {
                break;
            }
            if paused.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }

            if prod.slots() >= channels * 512 {
                match decoder.next_chunk() {
                    Ok(Some(chunk)) => {
                        let samples = match chunk {
                            DecodedChunk::PcmI32(pcm) => {
                                scratch_pcm.clear();
                                scratch_pcm.extend_from_slice(&pcm);
                                &mut scratch_pcm
                            }
                            DecodedChunk::DsdBytes(dsd) => {
                                match config.dsd_strategy {
                                    DsdStrategy::ConvertToPcm => {
                                        dsd_to_pcm_decimate(&dsd, channels, &mut scratch_pcm);
                                    }
                                    DsdStrategy::DoP | DsdStrategy::Native => {
                                        pack_dop_v11(&dsd, channels, &mut dop_toggle, &mut scratch_pcm);
                                    }
                                }
                                &mut scratch_pcm
                            }
                        };

                        // Leave integer samples untouched when DSP is bypassed and volume is unity.
                        if !dsp.is_empty() {
                            let mut f64_buf: Vec<f64> =
                                samples.iter().map(|&s| s as f64 / i32::MAX as f64).collect();
                            dsp.process(&mut f64_buf, channels);
                            for (dst, src) in samples.iter_mut().zip(f64_buf) {
                                *dst = (src.clamp(-1.0, 1.0) * i32::MAX as f64) as i32;
                            }
                        }

                        push_all(&mut prod, samples, &mut cons, backend, channels, &mut consume_buf, &played_frames, &volume_bits, &muted);
                    }
                    Ok(None) | Err(_) => {
                        eof = true;
                    }
                }
            } else {
                flush_some(&mut cons, backend, channels, &mut consume_buf, &played_frames, &volume_bits, &muted);
            }
        }

        if stopped.load(Ordering::Acquire) {
            break;
        }
        if let Some(next) = queue.pop_front() {
            current_path = next;
        } else {
            drain_ring(&mut cons, backend, channels, &mut consume_buf);
            break;
        }
    }

    backend.drain();
    backend.close();
    let mut s = state.lock().unwrap();
    s.playing = false;
    s.queue_len = queue.len();
    on_update(s.clone());
}

#[allow(clippy::too_many_arguments)]
fn push_all(
    prod: &mut Producer<i32>,
    samples: &[i32],
    cons: &mut Consumer<i32>,
    backend: &mut dyn OutputBackend,
    channels: usize,
    consume_buf: &mut [i32; CONSUME_BUF_SAMPLES],
    played_frames: &AtomicU64,
    volume_bits: &AtomicU32,
    muted: &AtomicBool,
) {
    let mut idx = 0;
    while idx < samples.len() {
        let slots = prod.slots();
        if slots == 0 {
            flush_some(cons, backend, channels, consume_buf, played_frames, volume_bits, muted);
            continue;
        }
        let n = slots.min(samples.len() - idx);
        for &sample in &samples[idx..idx + n] {
            let _ = prod.push(sample);
        }
        idx += n;
        if cons.slots() >= channels * 256 {
            flush_some(cons, backend, channels, consume_buf, played_frames, volume_bits, muted);
        }
    }
}

/// Zero-allocation transfer from lock-free ring buffer to the output backend.
fn flush_some(
    cons: &mut Consumer<i32>,
    backend: &mut dyn OutputBackend,
    channels: usize,
    consume_buf: &mut [i32; CONSUME_BUF_SAMPLES],
    played_frames: &AtomicU64,
    volume_bits: &AtomicU32,
    muted: &AtomicBool,
) {
    let avail = cons.slots();
    let aligned_max = (consume_buf.len() / channels) * channels;
    let to_read = (avail.min(aligned_max) / channels) * channels;
    if to_read == 0 {
        return;
    }
    let mut read = 0;
    while read < to_read {
        match cons.pop() {
            Ok(sample) => {
                consume_buf[read] = sample;
                read += 1;
            }
            Err(_) => break,
        }
    }
    let frame_aligned = (read / channels) * channels;
    if frame_aligned == 0 {
        return;
    }

    let is_muted = muted.load(Ordering::Relaxed);
    let vol = f32::from_bits(volume_bits.load(Ordering::Relaxed));
    if is_muted {
        consume_buf[..frame_aligned].fill(0);
    } else if (vol - 1.0).abs() > f32::EPSILON {
        for s in &mut consume_buf[..frame_aligned] {
            *s = (*s as f32 * vol) as i32;
        }
    }

    let mut sent = 0;
    while sent < frame_aligned {
        match backend.write_i32(&consume_buf[sent..frame_aligned], channels) {
            Ok(0) => std::thread::yield_now(),
            Ok(frames) => {
                sent += frames * channels;
                played_frames.fetch_add(frames as u64, Ordering::Relaxed);
            }
            Err(_) => break,
        }
    }
}

fn drain_ring(
    cons: &mut Consumer<i32>,
    backend: &mut dyn OutputBackend,
    channels: usize,
    consume_buf: &mut [i32; CONSUME_BUF_SAMPLES],
) {
    let ch = channels.max(1);
    let max_aligned = (consume_buf.len() / ch) * ch;
    loop {
        let mut read = 0;
        while read < max_aligned {
            match cons.pop() {
                Ok(s) => {
                    consume_buf[read] = s;
                    read += 1;
                }
                Err(_) => break,
            }
        }
        let aligned = (read / ch) * ch;
        if aligned == 0 {
            break;
        }
        let mut sent = 0;
        while sent < aligned {
            match backend.write_i32(&consume_buf[sent..aligned], ch) {
                Ok(0) => std::thread::yield_now(),
                Ok(frames) => sent += frames * ch,
                Err(_) => return,
            }
        }
    }
}
