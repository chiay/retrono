use crate::decoder::dsd::pack_dop_v11;
use crate::decoder::open_decoder;
use crate::signal_path::build_signal_path_full;
use retrono_core::{
    AudioDecoder, AudioFormat, DecodedChunk, DsdStrategy, OutputBackend, OutputConfig,
    PlaybackState, RepeatMode, SampleEncoding, SignalPath, SignalStage, SrcMode, TrackMeta,
};
use retrono_dsp::{
    DspHandle, DspProcessor,
    src::{DsdToPcmDecimator, SrcStage},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::collections::VecDeque;
use std::f64::consts::FRAC_PI_2;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

struct RingWake {
    mu: Mutex<()>,
    data_ready: Condvar,
    space_ready: Condvar,
}

fn repeat_mode_to_u8(mode: RepeatMode) -> u8 {
    match mode {
        RepeatMode::Off => 0,
        RepeatMode::All => 1,
        RepeatMode::One => 2,
    }
}

fn repeat_mode_from_u8(val: u8) -> RepeatMode {
    match val {
        1 => RepeatMode::All,
        2 => RepeatMode::One,
        _ => RepeatMode::Off,
    }
}

impl RingWake {
    fn new() -> Self {
        Self {
            mu: Mutex::new(()),
            data_ready: Condvar::new(),
            space_ready: Condvar::new(),
        }
    }

    #[inline]
    fn notify_data(&self) {
        self.data_ready.notify_one();
    }

    #[inline]
    fn notify_space(&self) {
        self.space_ready.notify_one();
    }

    #[inline]
    fn wait_data(&self, max: Duration) {
        let guard = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.data_ready.wait_timeout(guard, max);
    }

    #[inline]
    fn wait_space(&self, max: Duration) {
        let guard = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.space_ready.wait_timeout(guard, max);
    }
}

const INV_I32_SCALE: f64 = 1.0 / (i32::MAX as f64 + 1.0);

pub type LevelingResolver = Arc<dyn Fn(&Path) -> f32 + Send + Sync>;

#[derive(Debug, Clone)]
pub struct PipelineQueueState {
    pub current_path: PathBuf,
    pub queue: VecDeque<PathBuf>,
    pub history: Vec<PathBuf>,
}

const RING_CAPACITY_SAMPLES: usize = 524_288;
const DSD_RING_CAPACITY_BYTES: usize = 524_288;
const CONSUME_BUF_SAMPLES: usize = 32_768;
const CONSUME_DSD_BUF_BYTES: usize = 32_768;
const FLUSH_MIN_FRAMES: usize = 2048;
const DRAIN_MAX_STALL_ITERS: u32 = 2500; // ~5 s of zero progress while unpaused

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlushResult {
    Wrote(usize),
    WouldBlock,
    Fatal,
}

#[derive(Debug)]
pub enum EngineCtrl {
    Pause,
    Resume,
    Stop,
    Seek(f64),
    SetVolume(f32),
    SetMuted(bool),
    QueueNext(PathBuf),
    ReplaceQueue(VecDeque<PathBuf>),
    SetRepeatMode(RepeatMode),
    SetShuffle(bool),
    SetRepeatCycle(Vec<PathBuf>),
    SetCrossfadeSecs(f32),
    SetLevelingGainDb(f32),
    RefreshDsp,
}

enum OutCtrl {
    DrainAndOpen {
        out_fmt: AudioFormat,
        config: OutputConfig,
        is_dop: bool,
        resync_delay_ms: u32,
        ack: flume::Sender<Option<(SignalStage, AudioFormat, bool, bool, u8, u32)>>,
    },
    MarkTrackBoundary {
        frames: u64,
    },
    ClearRing {
        reset_frame: u64,
        ack: flume::Sender<()>,
    },
    Pause,
    Resume,
    DrainAndStop(flume::Sender<()>),
    Stop,
}

pub struct ActivePipeline {
    ctrl_tx: flume::Sender<EngineCtrl>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    wake: Arc<RingWake>,
    played_frames: Arc<AtomicU64>,
    active_out_rate: Arc<AtomicU32>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    dsp_handle: DspHandle,
    state: Arc<Mutex<PlaybackState>>,
    queue_state: Arc<Mutex<PipelineQueueState>>,
    join: Option<JoinHandle<()>>,
}

impl ActivePipeline {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        initial_path: PathBuf,
        initial_queue: VecDeque<PathBuf>,
        output_config: OutputConfig,
        backend: Box<dyn OutputBackend>,
        initial_volume: f32,
        initial_muted: bool,
        initial_crossfade_secs: f32,
        initial_leveling_db: f32,
        initial_repeat_one: bool,
        dsp_handle: DspHandle,
        on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
    ) -> Self {
        Self::spawn_at(
            initial_path,
            initial_queue,
            output_config,
            backend,
            initial_volume,
            initial_muted,
            initial_crossfade_secs,
            initial_leveling_db,
            initial_repeat_one,
            dsp_handle,
            on_update,
            0.0,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_at(
        initial_path: PathBuf,
        initial_queue: VecDeque<PathBuf>,
        output_config: OutputConfig,
        backend: Box<dyn OutputBackend>,
        initial_volume: f32,
        initial_muted: bool,
        initial_crossfade_secs: f32,
        initial_leveling_db: f32,
        initial_repeat_one: bool,
        dsp_handle: DspHandle,
        on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
        initial_seek_secs: f64,
        start_paused: bool,
    ) -> Self {
        let mut repeat_cycle = Vec::with_capacity(1 + initial_queue.len());
        repeat_cycle.push(initial_path.clone());
        repeat_cycle.extend(initial_queue.iter().cloned());
        Self::spawn_full(
            initial_path,
            initial_queue,
            Vec::new(),
            output_config,
            backend,
            initial_volume,
            initial_muted,
            initial_crossfade_secs,
            initial_leveling_db,
            if initial_repeat_one {
                RepeatMode::One
            } else {
                RepeatMode::Off
            },
            false,
            repeat_cycle,
            dsp_handle,
            on_update,
            None,
            None,
            initial_seek_secs,
            start_paused,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_full(
        initial_path: PathBuf,
        initial_queue: VecDeque<PathBuf>,
        initial_history: Vec<PathBuf>,
        output_config: OutputConfig,
        backend: Box<dyn OutputBackend>,
        initial_volume: f32,
        initial_muted: bool,
        initial_crossfade_secs: f32,
        initial_leveling_db: f32,
        initial_repeat: RepeatMode,
        initial_shuffle: bool,
        initial_repeat_cycle: Vec<PathBuf>,
        dsp_handle: DspHandle,
        on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
        leveling_resolver: Option<LevelingResolver>,
        initial_decoder: Option<Box<dyn AudioDecoder>>,
        initial_seek_secs: f64,
        start_paused: bool,
        on_error: Option<Arc<dyn Fn(String) + Send + Sync>>,
    ) -> Self {
        let (ctrl_tx, ctrl_rx) = flume::unbounded();
        let paused = Arc::new(AtomicBool::new(start_paused));
        let stopped = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(RingWake::new());
        let played_frames = Arc::new(AtomicU64::new(0));
        let active_out_rate = Arc::new(AtomicU32::new(44_100));
        let volume_bits = Arc::new(AtomicU32::new(initial_volume.to_bits()));
        let muted = Arc::new(AtomicBool::new(initial_muted));
        let crossfade_bits = Arc::new(AtomicU32::new(initial_crossfade_secs.max(0.0).to_bits()));
        let leveling_bits = Arc::new(AtomicU32::new(initial_leveling_db.to_bits()));
        let repeat_mode = Arc::new(AtomicU8::new(repeat_mode_to_u8(initial_repeat)));
        let shuffle_flag = Arc::new(AtomicBool::new(initial_shuffle));

        let initial_state = PlaybackState {
            playing: !start_paused,
            position_secs: initial_seek_secs.max(0.0),
            volume: initial_volume,
            muted: initial_muted,
            volume_leveling_db: if initial_leveling_db.abs() > 0.01 {
                Some(initial_leveling_db)
            } else {
                None
            },
            crossfade_secs: initial_crossfade_secs.max(0.0),
            output_config: output_config.clone(),
            queue_len: initial_queue.len(),
            ..Default::default()
        };
        let state = Arc::new(Mutex::new(initial_state));
        let queue_state = Arc::new(Mutex::new(PipelineQueueState {
            current_path: initial_path.clone(),
            queue: initial_queue.clone(),
            history: initial_history,
        }));

        let paused_c = paused.clone();
        let stopped_c = stopped.clone();
        let finished_c = finished.clone();
        let wake_c = wake.clone();
        let played_c = played_frames.clone();
        let rate_c = active_out_rate.clone();
        let vol_c = volume_bits.clone();
        let muted_c = muted.clone();
        let xf_c = crossfade_bits.clone();
        let lvl_c = leveling_bits.clone();
        let rep_c = repeat_mode.clone();
        let shuf_c = shuffle_flag.clone();
        let dsp_c = dsp_handle.clone();
        let state_c = state.clone();
        let qstate_c = queue_state.clone();

        let join = std::thread::Builder::new()
            .name("retrono-decode".into())
            .spawn(move || {
                run_pipeline(
                    initial_path,
                    initial_queue,
                    initial_repeat_cycle,
                    output_config,
                    backend,
                    ctrl_rx,
                    paused_c,
                    stopped_c,
                    finished_c,
                    wake_c,
                    played_c,
                    rate_c,
                    vol_c,
                    muted_c,
                    xf_c,
                    lvl_c,
                    rep_c,
                    shuf_c,
                    dsp_c,
                    state_c,
                    qstate_c,
                    on_update,
                    on_error,
                    leveling_resolver,
                    initial_decoder,
                    initial_seek_secs,
                );
            })
            .expect("failed to spawn decode thread");

        Self {
            ctrl_tx,
            paused,
            stopped,
            finished,
            wake,
            played_frames,
            active_out_rate,
            volume_bits,
            muted,
            dsp_handle,
            state,
            queue_state,
            join: Some(join),
        }
    }

    pub fn queue_state(&self) -> PipelineQueueState {
        self.queue_state.lock().unwrap().clone()
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
            || self.join.as_ref().is_none_or(|j| j.is_finished())
    }

    pub fn send(&self, cmd: EngineCtrl) -> bool {
        match cmd {
            EngineCtrl::Pause => {
                self.paused.store(true, Ordering::Release);
                self.state.lock().unwrap().playing = false;
                self.wake.notify_data();
                self.wake.notify_space();
            }
            EngineCtrl::Resume => {
                self.paused.store(false, Ordering::Release);
                if !self.finished.load(Ordering::Acquire) && !self.stopped.load(Ordering::Acquire) {
                    self.state.lock().unwrap().playing = true;
                }
                self.wake.notify_data();
                self.wake.notify_space();
            }
            EngineCtrl::SetMuted(m) => {
                self.muted.store(m, Ordering::Release);
                self.state.lock().unwrap().muted = m;
                self.wake.notify_data();
                self.wake.notify_space();
            }
            EngineCtrl::SetVolume(v) => {
                let v = v.clamp(0.0, 1.0);
                self.volume_bits.store(v.to_bits(), Ordering::Release);
                {
                    let mut s = self.state.lock().unwrap();
                    s.volume = v;
                    if v > 0.0 && self.muted.swap(false, Ordering::AcqRel) {
                        s.muted = false;
                    }
                }
                self.wake.notify_data();
                self.wake.notify_space();
            }
            EngineCtrl::Stop => {
                self.stopped.store(true, Ordering::Release);
                self.state.lock().unwrap().playing = false;
                self.wake.notify_data();
                self.wake.notify_space();
            }
            EngineCtrl::QueueNext(ref p) => {
                let len = {
                    let mut qs = self.queue_state.lock().unwrap();
                    qs.queue.push_back(p.clone());
                    qs.queue.len()
                };
                self.state.lock().unwrap().queue_len = len;
                self.wake.notify_space();
            }
            EngineCtrl::ReplaceQueue(ref next_q) => {
                self.queue_state.lock().unwrap().queue = next_q.clone();
                self.state.lock().unwrap().queue_len = next_q.len();
                self.wake.notify_space();
            }
            _ => {
                self.wake.notify_space();
            }
        }
        self.ctrl_tx.send(cmd).is_ok()
    }

    pub fn snapshot(&self) -> PlaybackState {
        let mut s = self.state.lock().unwrap().clone();
        s.muted = self.muted.load(Ordering::Acquire);
        s.volume = f32::from_bits(self.volume_bits.load(Ordering::Acquire));
        s.playing = !self.finished.load(Ordering::Acquire)
            && !self.stopped.load(Ordering::Acquire)
            && !self.paused.load(Ordering::Acquire);
        if s.current_track.is_some() {
            let div = self.active_out_rate.load(Ordering::Relaxed).max(1) as f64;
            let pos = self.played_frames.load(Ordering::Relaxed) as f64 / div;
            s.position_secs = if s.duration_secs > 0.0 {
                pos.min(s.duration_secs)
            } else {
                pos
            };
        }
        s.signal_path.processing_speed = self.dsp_handle.processing_speed();
        s.signal_path.clipping = self.dsp_handle.clipping();
        s
    }

    pub fn stop(mut self) {
        self.stopped.store(true, Ordering::Release);
        self.wake.notify_data();
        self.wake.notify_space();
        let _ = self.ctrl_tx.send(EngineCtrl::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for ActivePipeline {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.wake.notify_data();
        self.wake.notify_space();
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

fn stream_format_for_output(
    source: AudioFormat,
    dsd_strategy: DsdStrategy,
    dsp_active: bool,
) -> AudioFormat {
    if matches!(source.encoding, SampleEncoding::Dsd { .. }) {
        if !dsp_active && dsd_strategy == DsdStrategy::Native {
            return source;
        }
        AudioFormat {
            encoding: SampleEncoding::PcmInt,
            sample_rate: (source.sample_rate / 16).max(44_100),
            bit_depth: if !dsp_active && dsd_strategy == DsdStrategy::DoP {
                24
            } else {
                32
            },
            ..source
        }
    } else {
        source
    }
}

fn clamp_rate_to_family(rate: u32, max_device_rate: u32) -> u32 {
    let max_sr = max_device_rate.max(44_100);
    if rate <= max_sr {
        return rate;
    }
    let family = if rate.is_multiple_of(44_100) {
        &[352_800u32, 176_400, 88_200, 44_100][..]
    } else {
        &[384_000u32, 192_000, 96_000, 48_000][..]
    };
    family.iter().copied().find(|&r| r <= max_sr).unwrap_or(max_sr)
}

fn compute_target_output(
    src_fmt: AudioFormat,
    config: &OutputConfig,
    dsp_cfg: &retrono_core::DspConfig,
    leveling_gain: Option<f32>,
    max_device_rate: u32,
) -> (AudioFormat, u32, bool) {
    let is_dsd = matches!(src_fmt.encoding, SampleEncoding::Dsd { .. });
    let dsp_active = dsp_cfg.is_effectively_active() || leveling_gain.is_some();
    let base_fmt = stream_format_for_output(src_fmt, config.dsd_strategy, dsp_active);
    let pcm_equiv_rate = if is_dsd {
        (src_fmt.sample_rate / 16).max(44_100)
    } else {
        base_fmt.sample_rate
    };
    let want_dop = is_dsd
        && !dsp_active
        && matches!(config.dsd_strategy, DsdStrategy::DoP | DsdStrategy::Native);
    let max_sr = max_device_rate.max(44_100);
    let target_sr = if dsp_cfg.enabled && dsp_cfg.src.enabled && (!is_dsd || dsp_active) {
        if is_dsd && dsp_cfg.src.mode == SrcMode::Disabled && dsp_cfg.src.dsd_to_pcm_rate > 0 {
            dsp_cfg.src.dsd_to_pcm_rate.clamp(44_100, max_sr)
        } else {
            dsp_cfg.target_sample_rate(pcm_equiv_rate, max_sr)
        }
    } else if is_dsd && !want_dop {
        clamp_rate_to_family(pcm_equiv_rate, max_sr)
    } else {
        pcm_equiv_rate
    };
    let out_fmt = if is_dsd && (dsp_active || !want_dop) {
        AudioFormat {
            encoding: SampleEncoding::PcmInt,
            sample_rate: target_sr,
            bit_depth: 32,
            ..base_fmt
        }
    } else if !is_dsd && target_sr != base_fmt.sample_rate {
        AudioFormat {
            sample_rate: target_sr,
            ..base_fmt
        }
    } else {
        base_fmt
    };
    (out_fmt, pcm_equiv_rate, want_dop)
}

fn effective_dsd_strategy(native_dsd: bool, is_dop: bool) -> DsdStrategy {
    if native_dsd {
        DsdStrategy::Native
    } else if is_dop {
        DsdStrategy::DoP
    } else {
        DsdStrategy::ConvertToPcm
    }
}

fn leveling_opt(bits: &AtomicU32) -> Option<f32> {
    let g = f32::from_bits(bits.load(Ordering::Relaxed));
    if g.is_finite() && g.abs() > 0.01 {
        Some(g)
    } else {
        None
    }
}

fn recv_out_ack<T>(ack_rx: &flume::Receiver<T>, out_tx: &flume::Sender<OutCtrl>) -> Option<T> {
    loop {
        match ack_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(val) => return Some(val),
            Err(flume::RecvTimeoutError::Timeout) => {
                if out_tx.is_disconnected() {
                    return None;
                }
            }
            Err(flume::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_output_consumer(
    mut backend: Box<dyn OutputBackend>,
    mut cons: Consumer<i32>,
    mut dsd_cons: Consumer<u8>,
    out_rx: flume::Receiver<OutCtrl>,
    wake: Arc<RingWake>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    played_frames: Arc<AtomicU64>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
) {
    let _rt_guard = crate::rt_thread::enter_audio_realtime();
    let mut consume_buf = vec![0i32; CONSUME_BUF_SAMPLES];
    let mut consume_dsd_buf = vec![0u8; CONSUME_DSD_BUF_BYTES];
    let mut channels = 2usize;
    let mut is_dop = false;
    let mut is_native_dsd = false;
    let mut opened = false;
    let mut was_paused = false;
    let mut was_muted = false;
    let mut dop_mute_toggle = false;
    let mut track_boundaries: VecDeque<u64> = VecDeque::new();
    let mut local_played: u64 = 0;

    let advance_played = |delta: u64,
                          local: &mut u64,
                          bounds: &mut VecDeque<u64>,
                          pf: &AtomicU64| {
        *local = local.saturating_add(delta);
        while let Some(&b) = bounds.front() {
            if *local >= b {
                *local -= b;
                bounds.pop_front();
            } else {
                break;
            }
        }
        pf.store(*local, Ordering::Relaxed);
    };

    loop {
        while let Ok(ctrl) = out_rx.try_recv() {
            match ctrl {
                OutCtrl::Stop => {
                    backend.close();
                    wake.notify_space();
                    return;
                }
                OutCtrl::Pause => {
                    if opened && !was_paused {
                        backend.pause();
                        was_paused = true;
                    }
                }
                OutCtrl::Resume => {
                    if opened && was_paused {
                        backend.resume();
                        was_paused = false;
                    }
                }
                OutCtrl::MarkTrackBoundary { frames } => {
                    if frames > 0 {
                        track_boundaries.push_back(frames);
                    }
                }
                OutCtrl::ClearRing { reset_frame, ack } => {
                    let avail = cons.slots();
                    if avail > 0 {
                        if let Ok(chunk) = cons.read_chunk(avail) {
                            chunk.commit_all();
                        }
                    }
                    let dsd_avail = dsd_cons.slots();
                    if dsd_avail > 0 {
                        if let Ok(chunk) = dsd_cons.read_chunk(dsd_avail) {
                            chunk.commit_all();
                        }
                    }
                    track_boundaries.clear();
                    local_played = reset_frame;
                    played_frames.store(reset_frame, Ordering::Relaxed);
                    wake.notify_space();
                    let _ = ack.send(());
                }
                OutCtrl::DrainAndOpen {
                    out_fmt,
                    config,
                    is_dop: dop,
                    resync_delay_ms,
                    ack,
                } => {
                    if opened {
                        let ok = drain_ring(
                            &mut cons,
                            &mut dsd_cons,
                            &mut *backend,
                            channels,
                            &mut consume_buf,
                            &mut consume_dsd_buf,
                            &volume_bits,
                            &muted,
                            is_dop,
                            is_native_dsd,
                            &mut dop_mute_toggle,
                            &paused,
                            &stopped,
                        );
                        if ok {
                            backend.drain();
                        }
                        if resync_delay_ms > 0 && !stopped.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(resync_delay_ms as u64));
                        }
                    }
                    if stopped.load(Ordering::Acquire) {
                        let _ = ack.send(None);
                        backend.close();
                        wake.notify_space();
                        return;
                    }
                    let want_native = matches!(out_fmt.encoding, SampleEncoding::Dsd { .. });

                    let open_res = if want_native {
                        backend.set_dop_mode(false);
                        match backend.open(out_fmt, &config) {
                            Ok(stage) if backend.supports_native_dsd() => {
                                Ok((stage, out_fmt, true, false))
                            }
                            _ => {
                                // Native DSD unsupported or rejected: fall back to DoP, then safe PCM.
                                let dop_fmt = AudioFormat {
                                    encoding: SampleEncoding::PcmInt,
                                    sample_rate: (out_fmt.sample_rate / 16).max(44_100),
                                    bit_depth: 24,
                                    ..out_fmt
                                };
                                backend.set_dop_mode(true);
                                match backend.open(dop_fmt, &config) {
                                    Ok(stage) => Ok((stage, dop_fmt, false, true)),
                                    Err(_) => {
                                        let pcm_fmt = AudioFormat {
                                            sample_rate: clamp_rate_to_family(
                                                dop_fmt.sample_rate,
                                                backend.max_sample_rate(),
                                            ),
                                            bit_depth: 32,
                                            ..dop_fmt
                                        };
                                        backend.set_dop_mode(false);
                                        backend
                                            .open(pcm_fmt, &config)
                                            .map(|s| (s, pcm_fmt, false, false))
                                    }
                                }
                            }
                        }
                    } else if dop {
                        backend.set_dop_mode(true);
                        match backend.open(out_fmt, &config) {
                            Ok(stage) => Ok((stage, out_fmt, false, true)),
                            Err(_) => {
                                // Never fall back to Shared float for DoP; switch safely to DSD-to-PCM.
                                let pcm_fmt = AudioFormat {
                                    sample_rate: clamp_rate_to_family(
                                        out_fmt.sample_rate,
                                        backend.max_sample_rate(),
                                    ),
                                    bit_depth: 32,
                                    ..out_fmt
                                };
                                backend.set_dop_mode(false);
                                backend
                                    .open(pcm_fmt, &config)
                                    .map(|s| (s, pcm_fmt, false, false))
                            }
                        }
                    } else {
                        backend.set_dop_mode(false);
                        match backend.open(out_fmt, &config) {
                            Ok(stage) => Ok((stage, out_fmt, false, false)),
                            Err(e) if out_fmt.sample_rate > backend.max_sample_rate() => {
                                let clamped = AudioFormat {
                                    sample_rate: clamp_rate_to_family(
                                        out_fmt.sample_rate,
                                        backend.max_sample_rate(),
                                    ),
                                    ..out_fmt
                                };
                                backend
                                    .open(clamped, &config)
                                    .map(|s| (s, clamped, false, false))
                                    .map_err(|_| e)
                            }
                            Err(e) => Err(e),
                        }
                    };

                    match open_res {
                        Ok((stage, actual_fmt, native_dsd, active_dop)) => {
                            opened = true;
                            channels = actual_fmt.channels.max(1) as usize;
                            is_native_dsd = native_dsd;
                            is_dop = active_dop;
                            track_boundaries.clear();
                            local_played = 0;
                            played_frames.store(0, Ordering::Relaxed);
                            let m = muted.load(Ordering::Acquire);
                            backend.set_muted(m);
                            was_muted = m;
                            let p = paused.load(Ordering::Acquire);
                            if p {
                                backend.pause();
                            }
                            was_paused = p;
                            let neg_bits = backend
                                .negotiated_valid_bits()
                                .unwrap_or(actual_fmt.bit_depth);
                            let max_sr = backend.max_sample_rate();
                            let _ = ack.send(Some((
                                stage,
                                actual_fmt,
                                native_dsd,
                                active_dop,
                                neg_bits,
                                max_sr,
                            )));
                        }
                        Err(_) => {
                            let _ = ack.send(None);
                            backend.close();
                            wake.notify_space();
                            return;
                        }
                    }
                }
                OutCtrl::DrainAndStop(ack) => {
                    if opened && !stopped.load(Ordering::Acquire) {
                        let ok = drain_ring(
                            &mut cons,
                            &mut dsd_cons,
                            &mut *backend,
                            channels,
                            &mut consume_buf,
                            &mut consume_dsd_buf,
                            &volume_bits,
                            &muted,
                            is_dop,
                            is_native_dsd,
                            &mut dop_mute_toggle,
                            &paused,
                            &stopped,
                        );
                        if ok {
                            backend.drain();
                        }
                    }
                    backend.close();
                    let _ = ack.send(());
                    wake.notify_space();
                    return;
                }
            }
        }

        if stopped.load(Ordering::Acquire) {
            backend.close();
            wake.notify_space();
            return;
        }
        if opened {
            let cur_muted = muted.load(Ordering::Acquire);
            if cur_muted != was_muted {
                backend.set_muted(cur_muted);
                was_muted = cur_muted;
            }
            let cur_paused = paused.load(Ordering::Acquire);
            if cur_paused != was_paused {
                if cur_paused {
                    backend.pause();
                } else {
                    backend.resume();
                }
                was_paused = cur_paused;
            }
        }
        if !opened || was_paused {
            wake.wait_data(Duration::from_millis(5));
            continue;
        }

        if is_native_dsd {
            let pair_stride = channels * 2;
            let avail = dsd_cons.slots();
            if avail >= pair_stride {
                match flush_some_dsd(
                    &mut dsd_cons,
                    &mut *backend,
                    channels,
                    &mut consume_dsd_buf,
                    &muted,
                ) {
                    FlushResult::Wrote(written_bytes) => {
                        wake.notify_space();
                        advance_played(
                            (written_bytes / (channels.max(1) * 2)) as u64,
                            &mut local_played,
                            &mut track_boundaries,
                            &played_frames,
                        );
                    }
                    FlushResult::WouldBlock => {
                        if !stopped.load(Ordering::Acquire) {
                            wake.wait_data(Duration::from_millis(1));
                        }
                    }
                    FlushResult::Fatal => {
                        stopped.store(true, Ordering::Release);
                        backend.close();
                        wake.notify_space();
                        return;
                    }
                }
            } else {
                wake.wait_data(Duration::from_millis(2));
            }
            continue;
        }

        let avail = cons.slots();
        if avail >= channels * FLUSH_MIN_FRAMES {
            match flush_some(
                &mut cons,
                &mut *backend,
                channels,
                &mut consume_buf,
                &volume_bits,
                &muted,
                is_dop,
                &mut dop_mute_toggle,
            ) {
                FlushResult::Wrote(written_frames) => {
                    wake.notify_space();
                    advance_played(
                        written_frames as u64,
                        &mut local_played,
                        &mut track_boundaries,
                        &played_frames,
                    );
                }
                FlushResult::WouldBlock => {
                    if !stopped.load(Ordering::Acquire) {
                        wake.wait_data(Duration::from_millis(1));
                    }
                }
                FlushResult::Fatal => {
                    stopped.store(true, Ordering::Release);
                    backend.close();
                    wake.notify_space();
                    return;
                }
            }
        } else {
            wake.wait_data(Duration::from_millis(2));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_pipeline(
    first_path: PathBuf,
    mut queue: VecDeque<PathBuf>,
    mut repeat_cycle: Vec<PathBuf>,
    config: OutputConfig,
    backend: Box<dyn OutputBackend>,
    ctrl_rx: flume::Receiver<EngineCtrl>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    wake: Arc<RingWake>,
    played_frames: Arc<AtomicU64>,
    active_out_rate: Arc<AtomicU32>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    crossfade_bits: Arc<AtomicU32>,
    leveling_bits: Arc<AtomicU32>,
    repeat_mode: Arc<AtomicU8>,
    shuffle_flag: Arc<AtomicBool>,
    dsp_handle: DspHandle,
    state: Arc<Mutex<PlaybackState>>,
    queue_state: Arc<Mutex<PipelineQueueState>>,
    on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
    on_error: Option<Arc<dyn Fn(String) + Send + Sync>>,
    leveling_resolver: Option<LevelingResolver>,
    mut initial_decoder: Option<Box<dyn AudioDecoder>>,
    mut pending_initial_seek_secs: f64,
) {
    let backend_name = backend.name();
    let (mut prod, cons): (Producer<i32>, Consumer<i32>) = RingBuffer::new(RING_CAPACITY_SAMPLES);
    let (mut dsd_prod, dsd_cons): (Producer<u8>, Consumer<u8>) =
        RingBuffer::new(DSD_RING_CAPACITY_BYTES);
    let (out_tx, out_rx) = flume::unbounded::<OutCtrl>();

    let out_wake = wake.clone();
    let out_paused = paused.clone();
    let out_stopped = stopped.clone();
    let out_played = played_frames.clone();
    let out_vol = volume_bits.clone();
    let out_muted = muted.clone();
    let out_handle = std::thread::Builder::new()
        .name("retrono-audio-out".into())
        .spawn(move || {
            run_output_consumer(
                backend,
                cons,
                dsd_cons,
                out_rx,
                out_wake,
                out_paused,
                out_stopped,
                out_played,
                out_vol,
                out_muted,
            );
        })
        .expect("failed to spawn audio output thread");

    let send_out = |msg: OutCtrl| -> bool {
        let ok = out_tx.send(msg).is_ok();
        if ok {
            wake.notify_data();
        }
        ok
    };

    let mut current_path = first_path;
    let mut preopened: Option<(PathBuf, Box<dyn AudioDecoder>, Vec<f64>)> = None;
    let mut active_out_fmt: Option<AudioFormat> = None;
    let mut active_native_dsd = false;
    let mut active_is_dop = false;
    let mut negotiated_bits: u8 = 32;
    let mut max_device_rate: u32 = 384_000;
    let mut scratch_pcm = Vec::with_capacity(8192);
    let mut f64_buf = Vec::with_capacity(8192);
    let mut chunk_buf = DecodedChunk::PcmI32(Vec::with_capacity(8192));
    let mut pending_pcm: Vec<i32> = Vec::new();
    let mut pending_pcm_pos: usize;
    let mut pending_dsd: Vec<u8> = Vec::new();
    let mut pending_dsd_pos: usize;
    let mut dsd_leftover: Vec<u8> = Vec::new();
    let mut dsd_combined: Vec<u8> = Vec::new();
    let mut dsp_proc = DspProcessor::new(dsp_handle.clone());
    let mut dsd_dec = DsdToPcmDecimator::new();
    let mut dsd_src = SrcStage::new();
    let mut dop_toggle = false;
    let mut first_track = true;
    let mut output_dead = false;

    loop {
        if stopped.load(Ordering::Acquire) {
            break;
        }

        let (mut decoder, mut decoded_frames, mut initial_tail): (
            Box<dyn AudioDecoder>,
            u64,
            Vec<f64>,
        ) = if let Some(d) = initial_decoder.take() {
            (d, 0, Vec::new())
        } else if let Some((p, d, tail)) = preopened.take() {
            current_path = p;
            (d, 0, tail)
        } else {
            match open_decoder(&current_path) {
                Ok(d) => (d, 0, Vec::new()),
                Err(_) => break,
            }
        };

        // Resolve volume leveling gain synchronously BEFORE opening/decoding so DSD/PCM mode & gain start exact.
        if let Some(ref resolver) = leveling_resolver {
            let db = resolver(&current_path);
            if db.is_finite() {
                leveling_bits.store(db.clamp(-24.0, 12.0).to_bits(), Ordering::Relaxed);
            }
        }
        {
            let mut qs = queue_state.lock().unwrap();
            if first_track {
                // `spawn_full` already seeded `queue_state`, and callers may have sent
                // `ReplaceQueue` / `QueueNext` before this thread reached the first track.
                // Never clobber `qs.queue` with the stale `initial_queue` snapshot.
                first_track = false;
                if qs.queue != queue {
                    queue = qs.queue.clone();
                }
            } else {
                qs.current_path = current_path.clone();
                qs.queue = queue.clone();
                if qs.history.last() != Some(&current_path) {
                    qs.history.push(current_path.clone());
                }
            }
        }

        let mut src_fmt = decoder.format();
        let dsp_cfg_init = dsp_handle.load();
        let mut is_dsd = matches!(src_fmt.encoding, SampleEncoding::Dsd { .. });
        let (mut out_fmt, mut pcm_equiv_rate, want_dop) = compute_target_output(
            src_fmt,
            &config,
            &dsp_cfg_init,
            leveling_opt(&leveling_bits),
            max_device_rate,
        );
        let mut base_fmt = stream_format_for_output(
            src_fmt,
            config.dsd_strategy,
            dsp_cfg_init.is_effectively_active() || leveling_opt(&leveling_bits).is_some(),
        );
        active_out_rate.store(out_fmt.sample_rate, Ordering::Relaxed);
        let duration_secs = decoder.duration_secs();
        let mut total_est_frames = (duration_secs * pcm_equiv_rate as f64) as u64;
        pending_pcm.clear();
        pending_pcm_pos = 0;
        pending_dsd.clear();
        pending_dsd_pos = 0;
        dsd_leftover.clear();
        dsd_src.reset();

        let rebuild_path = |src_fmt: AudioFormat,
                            native_dsd: bool,
                            is_dop: bool,
                            dsp_names: &[String],
                            lvl: Option<f32>,
                            vol: f32,
                            xf: f32,
                            out_stage: SignalStage|
         -> SignalPath {
            build_signal_path_full(
                src_fmt,
                effective_dsd_strategy(native_dsd, is_dop),
                dsp_names,
                lvl,
                vol,
                xf,
                out_stage,
                dsp_handle.processing_speed(),
                dsp_handle.clipping(),
            )
        };

        let mut reopened_hardware = false;
        // Drain and reopen hardware only when output format changes (same-format tracks splice gaplessly).
        if active_out_fmt != Some(out_fmt) || want_dop != (active_is_dop || active_native_dsd) {
            reopened_hardware = true;
            let (ack_tx, ack_rx) = flume::bounded(1);
            let resync = if active_out_fmt.is_some() {
                config.resync_delay_ms
            } else {
                0
            };
            if !send_out(OutCtrl::DrainAndOpen {
                    out_fmt,
                    config: config.clone(),
                    is_dop: want_dop,
                    resync_delay_ms: resync,
                    ack: ack_tx,
                })
            {
                output_dead = true;
                break;
            }
            let Some((out_stage, actual_fmt, native_dsd, actual_dop, neg_bits, max_sr)) =
                recv_out_ack(&ack_rx, &out_tx).flatten()
            else {
                output_dead = true;
                break;
            };
            active_native_dsd = native_dsd;
            active_is_dop = actual_dop;
            negotiated_bits = neg_bits;
            max_device_rate = max_sr.max(44_100);
            out_fmt = actual_fmt;
            active_out_rate.store(actual_fmt.sample_rate, Ordering::Relaxed);
            let dsp_names = dsp_cfg_init.active_stage_names();
            let path = rebuild_path(
                src_fmt,
                active_native_dsd,
                active_is_dop,
                &dsp_names,
                leveling_opt(&leveling_bits),
                f32::from_bits(volume_bits.load(Ordering::Relaxed)),
                f32::from_bits(crossfade_bits.load(Ordering::Relaxed)),
                out_stage.clone(),
            );
            {
                let mut s = state.lock().unwrap();
                s.active_device = Some(out_stage.name);
                s.signal_path = path;
            }
            active_out_fmt = Some(actual_fmt);
        } else {
            let dsp_names = dsp_cfg_init.active_stage_names();
            let mut s = state.lock().unwrap();
            let out_stage = s
                .signal_path
                .stages
                .last()
                .cloned()
                .unwrap_or_else(|| SignalStage {
                    name: backend_name.into(),
                    detail: "Output".into(),
                    quality: retrono_core::SignalQuality::Lossless,
                });
            s.signal_path = rebuild_path(
                src_fmt,
                active_native_dsd,
                active_is_dop,
                &dsp_names,
                leveling_opt(&leveling_bits),
                f32::from_bits(volume_bits.load(Ordering::Relaxed)),
                f32::from_bits(crossfade_bits.load(Ordering::Relaxed)),
                out_stage,
            );
        }

        let mut fade_ctx: Option<CrossfadeState> = None;
        let mut xf_handed_off = false;
        let mut emitted_out_frames: u64 = 0;

        let init_pos = if pending_initial_seek_secs > 0.05 {
            let clamped = pending_initial_seek_secs.clamp(0.0, duration_secs.max(0.0));
            let _ = decoder.seek(clamped);
            let target_frame = (clamped * out_fmt.sample_rate as f64) as u64;
            played_frames.store(target_frame, Ordering::Relaxed);
            decoded_frames = (clamped * pcm_equiv_rate as f64) as u64;
            pending_initial_seek_secs = 0.0;
            clamped
        } else {
            pending_initial_seek_secs = 0.0;
            if reopened_hardware {
                played_frames.store(0, Ordering::Relaxed);
            }
            0.0
        };
        {
            let mut s = state.lock().unwrap();
            s.playing = !paused.load(Ordering::Relaxed);
            s.duration_secs = duration_secs;
            s.position_secs = init_pos;
            s.queue_len = queue.len();
            s.volume_leveling_db = leveling_opt(&leveling_bits);
            s.crossfade_secs = f32::from_bits(crossfade_bits.load(Ordering::Relaxed));
            s.current_track = Some(TrackMeta {
                path: current_path.clone(),
                title: title_from_path(&current_path),
                artist: None,
                album: None,
                artwork_path: None,
                track_id: None,
                lufs: None,
                true_peak_db: None,
                dynamic_range: None,
                waveform: Arc::from([]),
                format: src_fmt,
                duration_secs,
            });
            on_update(s.clone());
        }

        let mut channels = out_fmt.channels.max(1) as usize;
        if !initial_tail.is_empty() {
            let dsp_cfg_now = dsp_handle.load();
            let lvl_gain_db = f32::from_bits(leveling_bits.load(Ordering::Relaxed));
            let apply_lvl = lvl_gain_db.is_finite() && lvl_gain_db.abs() > 0.01;
            let dsp_active = dsp_cfg_now.is_effectively_active();
            let tail_in_frames = (initial_tail.len() / channels) as u64;
            if dsp_active {
                let (new_rate, _) = dsp_proc.process_block(
                    &mut initial_tail,
                    channels,
                    pcm_equiv_rate,
                    max_device_rate,
                );
                active_out_rate.store(new_rate, Ordering::Relaxed);
            }
            if apply_lvl {
                let lin = 10_f64.powf(lvl_gain_db as f64 / 20.0);
                for s in &mut initial_tail {
                    *s *= lin;
                }
            }
            let quant_bits = negotiated_bits.min(out_fmt.bit_depth);
            dsp_proc.quantize_to_i32(
                &initial_tail,
                channels,
                quant_bits,
                dsp_cfg_now.dither_enabled && (dsp_active || apply_lvl),
                &mut scratch_pcm,
            );
            decoded_frames += tail_in_frames;
            emitted_out_frames += (scratch_pcm.len() / channels) as u64;
            enqueue_pcm(
                &mut prod,
                &scratch_pcm,
                &mut pending_pcm,
                &mut pending_pcm_pos,
                &wake,
            );
            initial_tail.clear();
        }
        let mut eof = false;

        while (!eof || pending_pcm_pos < pending_pcm.len() || pending_dsd_pos < pending_dsd.len())
            && !stopped.load(Ordering::Acquire)
        {
            while let Ok(cmd) = ctrl_rx.try_recv() {
                match cmd {
                    EngineCtrl::Stop => {
                        stopped.store(true, Ordering::Release);
                        wake.notify_data();
                    }
                    EngineCtrl::Pause => {
                        paused.store(true, Ordering::Release);
                        let _ = send_out(OutCtrl::Pause);
                        let mut s = state.lock().unwrap();
                        s.playing = false;
                        on_update(s.clone());
                    }
                    EngineCtrl::Resume => {
                        paused.store(false, Ordering::Release);
                        let _ = send_out(OutCtrl::Resume);
                        let mut s = state.lock().unwrap();
                        s.playing = true;
                        on_update(s.clone());
                    }
                    EngineCtrl::Seek(pos) => {
                        if decoder.seek(pos).is_ok() {
                            let div = active_out_rate.load(Ordering::Relaxed).max(1) as f64;
                            let target_frame = (pos.max(0.0) * div) as u64;
                            let (ack_tx, ack_rx) = flume::bounded(1);
                            if send_out(OutCtrl::ClearRing {
                                reset_frame: target_frame,
                                ack: ack_tx,
                            }) {
                                if recv_out_ack(&ack_rx, &out_tx).is_none() {
                                    output_dead = true;
                                }
                            } else {
                                output_dead = true;
                            }
                            pending_pcm.clear();
                            pending_pcm_pos = 0;
                            pending_dsd.clear();
                            pending_dsd_pos = 0;
                            eof = false;
                            dsd_leftover.clear();
                            dsp_proc.reset_state();
                            dsd_dec.reset();
                            dsd_src.reset();
                            decoded_frames = (pos.max(0.0) * pcm_equiv_rate as f64) as u64;
                            emitted_out_frames = target_frame;
                            fade_ctx = None;
                            let mut s = state.lock().unwrap();
                            s.position_secs = pos.clamp(0.0, s.duration_secs);
                            on_update(s.clone());
                        }
                    }
                    EngineCtrl::SetVolume(v) => {
                        let v = v.clamp(0.0, 1.0);
                        volume_bits.store(v.to_bits(), Ordering::Relaxed);
                        if v > 0.0 {
                            muted.store(false, Ordering::Release);
                        }
                        let mut s = state.lock().unwrap();
                        s.volume = v;
                        if v > 0.0 {
                            s.muted = false;
                        }
                        if let Some(out_stage) = s.signal_path.stages.last().cloned() {
                            let dsp_names = dsp_handle.load().active_stage_names();
                            s.signal_path = rebuild_path(
                                src_fmt,
                                active_native_dsd,
                                active_is_dop,
                                &dsp_names,
                                s.volume_leveling_db,
                                v,
                                s.crossfade_secs,
                                out_stage,
                            );
                        }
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
                        queue_state.lock().unwrap().queue = queue.clone();
                        let mut s = state.lock().unwrap();
                        s.queue_len = queue.len();
                        on_update(s.clone());
                    }
                    EngineCtrl::ReplaceQueue(next_q) => {
                        queue = next_q.clone();
                        queue_state.lock().unwrap().queue = next_q;
                        fade_ctx = None;
                        let mut s = state.lock().unwrap();
                        s.queue_len = queue.len();
                        on_update(s.clone());
                    }
                    EngineCtrl::SetRepeatMode(mode) => {
                        repeat_mode.store(repeat_mode_to_u8(mode), Ordering::Relaxed);
                        if mode == RepeatMode::One {
                            fade_ctx = None;
                        }
                    }
                    EngineCtrl::SetShuffle(enabled) => {
                        shuffle_flag.store(enabled, Ordering::Relaxed);
                    }
                    EngineCtrl::SetRepeatCycle(cycle) => {
                        repeat_cycle = cycle;
                    }
                    EngineCtrl::SetCrossfadeSecs(secs) => {
                        let clamped = secs.max(0.0);
                        crossfade_bits.store(clamped.to_bits(), Ordering::Relaxed);
                        let mut s = state.lock().unwrap();
                        s.crossfade_secs = clamped;
                        if let Some(out_stage) = s.signal_path.stages.last().cloned() {
                            let dsp_names = dsp_handle.load().active_stage_names();
                            s.signal_path = rebuild_path(
                                src_fmt,
                                active_native_dsd,
                                active_is_dop,
                                &dsp_names,
                                s.volume_leveling_db,
                                s.volume,
                                clamped,
                                out_stage,
                            );
                        }
                        on_update(s.clone());
                    }
                    EngineCtrl::SetLevelingGainDb(db) => {
                        leveling_bits.store(db.to_bits(), Ordering::Relaxed);
                        let cfg_now = dsp_handle.load();
                        let dsp_names = cfg_now.active_stage_names();
                        let lvl_opt = leveling_opt(&leveling_bits);
                        if is_dsd {
                            let (new_out, _, want_dop) = compute_target_output(
                                src_fmt,
                                &config,
                                &cfg_now,
                                lvl_opt,
                                max_device_rate,
                            );
                            let want_native = matches!(new_out.encoding, SampleEncoding::Dsd { .. });
                            let mode_changed = (want_native != active_native_dsd)
                                || (want_dop != (active_is_dop || active_native_dsd))
                                || (new_out != out_fmt);
                            if mode_changed {
                                let (ack_tx, ack_rx) = flume::bounded(1);
                                if send_out(OutCtrl::DrainAndOpen {
                                    out_fmt: new_out,
                                    config: config.clone(),
                                    is_dop: want_dop,
                                    resync_delay_ms: 0,
                                    ack: ack_tx,
                                }) {
                                    if let Some((out_stage, actual_fmt, native_dsd, actual_dop, neg_bits, max_sr)) =
                                        recv_out_ack(&ack_rx, &out_tx).flatten()
                                    {
                                        active_native_dsd = native_dsd;
                                        active_is_dop = actual_dop;
                                        negotiated_bits = neg_bits;
                                        max_device_rate = max_sr.max(44_100);
                                        out_fmt = actual_fmt;
                                        channels = actual_fmt.channels.max(1) as usize;
                                        active_out_fmt = Some(actual_fmt);
                                        active_out_rate.store(actual_fmt.sample_rate, Ordering::Relaxed);
                                        let mut s = state.lock().unwrap();
                                        s.volume_leveling_db = lvl_opt;
                                        s.active_device = Some(out_stage.name.clone());
                                        s.signal_path = rebuild_path(
                                            src_fmt,
                                            active_native_dsd,
                                            active_is_dop,
                                            &dsp_names,
                                            lvl_opt,
                                            s.volume,
                                            s.crossfade_secs,
                                            out_stage,
                                        );
                                        on_update(s.clone());
                                        continue;
                                    }
                                }
                            }
                        }
                        let mut s = state.lock().unwrap();
                        s.volume_leveling_db = lvl_opt;
                        if let Some(out_stage) = s.signal_path.stages.last().cloned() {
                            s.signal_path = rebuild_path(
                                src_fmt,
                                active_native_dsd,
                                active_is_dop,
                                &dsp_names,
                                s.volume_leveling_db,
                                s.volume,
                                s.crossfade_secs,
                                out_stage,
                            );
                        }
                        on_update(s.clone());
                    }
                    EngineCtrl::RefreshDsp => {
                        let cfg_now = dsp_handle.load();
                        let dsp_names = cfg_now.active_stage_names();
                        let lvl_opt = leveling_opt(&leveling_bits);
                        let (new_out, _, want_dop) = compute_target_output(
                            src_fmt,
                            &config,
                            &cfg_now,
                            lvl_opt,
                            max_device_rate,
                        );
                        let want_native = matches!(new_out.encoding, SampleEncoding::Dsd { .. });
                        let mode_changed = if is_dsd {
                            (want_native != active_native_dsd)
                                || (want_dop != (active_is_dop || active_native_dsd))
                        } else {
                            false
                        };
                        let rate_changed = !active_native_dsd && new_out.sample_rate != out_fmt.sample_rate;
                        if mode_changed || rate_changed {
                            if rate_changed {
                                dsp_proc.reset_state();
                            }
                            let (ack_tx, ack_rx) = flume::bounded(1);
                            if send_out(OutCtrl::DrainAndOpen {
                                out_fmt: new_out,
                                config: config.clone(),
                                is_dop: want_dop,
                                resync_delay_ms: 0,
                                ack: ack_tx,
                            }) {
                                if let Some((out_stage, actual_fmt, native_dsd, actual_dop, neg_bits, max_sr)) =
                                    recv_out_ack(&ack_rx, &out_tx).flatten()
                                {
                                    active_native_dsd = native_dsd;
                                    active_is_dop = actual_dop;
                                    negotiated_bits = neg_bits;
                                    max_device_rate = max_sr.max(44_100);
                                    out_fmt = actual_fmt;
                                    channels = actual_fmt.channels.max(1) as usize;
                                    active_out_fmt = Some(actual_fmt);
                                    active_out_rate.store(actual_fmt.sample_rate, Ordering::Relaxed);
                                    let mut s = state.lock().unwrap();
                                    s.active_device = Some(out_stage.name.clone());
                                    s.signal_path = rebuild_path(
                                        src_fmt,
                                        active_native_dsd,
                                        active_is_dop,
                                        &dsp_names,
                                        s.volume_leveling_db,
                                        s.volume,
                                        s.crossfade_secs,
                                        out_stage,
                                    );
                                    on_update(s.clone());
                                    continue;
                                }
                            }
                        }

                        let mut s = state.lock().unwrap();
                        if let Some(out_stage) = s.signal_path.stages.last().cloned() {
                            s.signal_path = rebuild_path(
                                src_fmt,
                                active_native_dsd,
                                active_is_dop,
                                &dsp_names,
                                s.volume_leveling_db,
                                s.volume,
                                s.crossfade_secs,
                                out_stage,
                            );
                        }
                        on_update(s.clone());
                    }
                }
            }
            if stopped.load(Ordering::Acquire) {
                break;
            }
            if paused.load(Ordering::Acquire) {
                wake.wait_space(Duration::from_millis(10));
                continue;
            }
            if pending_dsd_pos < pending_dsd.len() {
                let wrote = push_some_bulk_u8(&mut dsd_prod, &pending_dsd[pending_dsd_pos..], &wake);
                pending_dsd_pos += wrote;
                if pending_dsd_pos >= pending_dsd.len() {
                    pending_dsd.clear();
                    pending_dsd_pos = 0;
                } else {
                    wake.wait_space(Duration::from_millis(5));
                    continue;
                }
            }
            if pending_pcm_pos < pending_pcm.len() {
                let wrote = push_some_bulk(&mut prod, &pending_pcm[pending_pcm_pos..], &wake);
                pending_pcm_pos += wrote;
                if pending_pcm_pos >= pending_pcm.len() {
                    pending_pcm.clear();
                    pending_pcm_pos = 0;
                } else {
                    wake.wait_space(Duration::from_millis(5));
                    continue;
                }
            }
            if eof {
                break;
            }

            let can_decode = if active_native_dsd {
                dsd_prod.slots() >= channels * 512
            } else {
                prod.slots() >= channels * 512
            };
            if can_decode {
                match decoder.next_chunk_into(&mut chunk_buf) {
                    Ok(true) => {
                        let dsp_cfg_now = dsp_handle.load();
                        let lvl_gain_db = f32::from_bits(leveling_bits.load(Ordering::Relaxed));
                        let apply_lvl = lvl_gain_db.is_finite() && lvl_gain_db.abs() > 0.01;
                        let dsp_active = dsp_cfg_now.is_effectively_active();

                        // Handle mid-stream sample-rate/channel changes (e.g., chained live radio streams).
                        let dec_fmt = decoder.format();
                        if dec_fmt.sample_rate != src_fmt.sample_rate
                            || dec_fmt.channels != src_fmt.channels
                        {
                            src_fmt = dec_fmt;
                            is_dsd = matches!(src_fmt.encoding, SampleEncoding::Dsd { .. });
                            let (new_out, new_pcm_equiv, new_want_dop) = compute_target_output(
                                src_fmt,
                                &config,
                                &dsp_cfg_now,
                                leveling_opt(&leveling_bits),
                                max_device_rate,
                            );
                            pcm_equiv_rate = new_pcm_equiv;
                            total_est_frames = (duration_secs * pcm_equiv_rate as f64) as u64;
                            base_fmt = stream_format_for_output(
                                src_fmt,
                                config.dsd_strategy,
                                dsp_active || apply_lvl,
                            );
                            dsp_proc.reset_state();
                            dsd_src.reset();
                            let (ack_tx, ack_rx) = flume::bounded(1);
                            if send_out(OutCtrl::DrainAndOpen {
                                out_fmt: new_out,
                                config: config.clone(),
                                is_dop: new_want_dop,
                                resync_delay_ms: 0,
                                ack: ack_tx,
                            }) {
                                if let Some((out_stage, actual_fmt, native_dsd, actual_dop, neg_bits, max_sr)) =
                                    recv_out_ack(&ack_rx, &out_tx).flatten()
                                {
                                    active_native_dsd = native_dsd;
                                    active_is_dop = actual_dop;
                                    negotiated_bits = neg_bits;
                                    max_device_rate = max_sr.max(44_100);
                                    out_fmt = actual_fmt;
                                    channels = actual_fmt.channels.max(1) as usize;
                                    active_out_fmt = Some(actual_fmt);
                                    active_out_rate.store(actual_fmt.sample_rate, Ordering::Relaxed);
                                    let dsp_names = dsp_cfg_now.active_stage_names();
                                    let mut s = state.lock().unwrap();
                                    s.active_device = Some(out_stage.name.clone());
                                    if let Some(ref mut tm) = s.current_track {
                                        tm.format = src_fmt;
                                    }
                                    s.signal_path = rebuild_path(
                                        src_fmt,
                                        active_native_dsd,
                                        active_is_dop,
                                        &dsp_names,
                                        s.volume_leveling_db,
                                        s.volume,
                                        s.crossfade_secs,
                                        out_stage,
                                    );
                                    on_update(s.clone());
                                }
                            }
                        }

                        let quant_bits = negotiated_bits.min(out_fmt.bit_depth);

                        let mut is_float_chunk = false;
                        match &chunk_buf {
                            DecodedChunk::PcmI32(pcm) => {
                                scratch_pcm.clear();
                                scratch_pcm.extend_from_slice(pcm);
                            }
                            DecodedChunk::PcmF64(pcm_f) => {
                                is_float_chunk = true;
                                f64_buf.clear();
                                f64_buf.extend_from_slice(pcm_f);
                            }
                            DecodedChunk::DsdBytes(dsd) => {
                                if active_native_dsd && !dsp_active && !apply_lvl {
                                    let f = (dsd.len() / (channels * 2)) as u64;
                                    decoded_frames += f;
                                    emitted_out_frames += f;
                                    enqueue_dsd(
                                        &mut dsd_prod,
                                        dsd,
                                        &mut pending_dsd,
                                        &mut pending_dsd_pos,
                                        &wake,
                                    );
                                    continue;
                                }
                                // Carry any odd leftover DSD byte per channel across chunk boundaries.
                                let pair_stride = channels * 2;
                                dsd_combined.clear();
                                dsd_combined.extend_from_slice(&dsd_leftover);
                                dsd_combined.extend_from_slice(dsd);
                                let usable = (dsd_combined.len() / pair_stride) * pair_stride;
                                dsd_leftover.clear();
                                if usable < dsd_combined.len() {
                                    dsd_leftover.extend_from_slice(&dsd_combined[usable..]);
                                }
                                if usable == 0 {
                                    continue;
                                }
                                if !active_is_dop || dsp_active || apply_lvl {
                                    dsd_dec.decimate_to_f64(&dsd_combined[..usable], channels, &mut f64_buf);
                                    let dec_rate = if pcm_equiv_rate != out_fmt.sample_rate
                                        && !(dsp_active && dsp_cfg_now.src.enabled)
                                    {
                                        dsd_src.process(
                                            &mut f64_buf,
                                            channels,
                                            pcm_equiv_rate,
                                            out_fmt.sample_rate,
                                            &retrono_core::SrcConfig::default(),
                                        );
                                        out_fmt.sample_rate
                                    } else {
                                        pcm_equiv_rate
                                    };
                                    if dsp_active && !f64_buf.is_empty() {
                                        let (new_rate, _) = dsp_proc.process_block(
                                            &mut f64_buf,
                                            channels,
                                            dec_rate,
                                            max_device_rate,
                                        );
                                        active_out_rate.store(new_rate, Ordering::Relaxed);
                                    }
                                    if !f64_buf.is_empty() {
                                        if apply_lvl {
                                            let lin = 10_f64.powf(lvl_gain_db as f64 / 20.0);
                                            for s in &mut f64_buf {
                                                *s *= lin;
                                            }
                                        }
                                        dsp_proc.quantize_to_i32(
                                            &f64_buf,
                                            channels,
                                            quant_bits,
                                            dsp_cfg_now.dither_enabled,
                                            &mut scratch_pcm,
                                        );
                                        let f = (scratch_pcm.len() / channels) as u64;
                                        emitted_out_frames += f;
                                        enqueue_pcm(
                                            &mut prod,
                                            &scratch_pcm,
                                            &mut pending_pcm,
                                            &mut pending_pcm_pos,
                                            &wake,
                                        );
                                    }
                                    decoded_frames += (usable / pair_stride) as u64;
                                    continue;
                                }
                                pack_dop_v11(&dsd_combined[..usable], channels, &mut dop_toggle, &mut scratch_pcm);
                            }
                        }

                        if is_float_chunk {
                            let chunk_frames = (f64_buf.len() / channels) as u64;
                            let xf_secs = f32::from_bits(crossfade_bits.load(Ordering::Relaxed));
                            if fade_ctx.is_none()
                                && xf_secs > 0.01
                                && repeat_mode_from_u8(repeat_mode.load(Ordering::Relaxed))
                                    != RepeatMode::One
                                && !queue.is_empty()
                                && duration_secs > (xf_secs as f64) * 1.5
                                && total_est_frames > decoded_frames
                            {
                                let fade_frames = (xf_secs as f64 * pcm_equiv_rate as f64) as u64;
                                let rem = total_est_frames.saturating_sub(decoded_frames);
                                if rem <= fade_frames.saturating_add(chunk_frames) {
                                    if let Some(next_path) = queue.front().cloned() {
                                        if let Ok(next_dec) = open_decoder(&next_path) {
                                            let next_out = stream_format_for_output(
                                                next_dec.format(),
                                                config.dsd_strategy,
                                                dsp_active,
                                            );
                                            if !matches!(next_dec.format().encoding, SampleEncoding::Dsd { .. })
                                                && next_out.sample_rate == base_fmt.sample_rate
                                                && next_out.channels == out_fmt.channels
                                            {
                                                queue.pop_front();
                                                queue_state.lock().unwrap().queue = queue.clone();
                                                fade_ctx = Some(CrossfadeState {
                                                    next_path,
                                                    decoder: next_dec,
                                                    pending: Vec::new(),
                                                    pending_pos: 0,
                                                    fade_frames: rem.max(1),
                                                    frames_mixed: 0,
                                                });
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(xf) = fade_ctx.as_mut() {
                                xf.mix_equal_power_f64(&mut f64_buf, channels);
                            }
                            decoded_frames += chunk_frames;
                            // Process DSP and leveling strictly in f64 BEFORE quantizing so >0 dBFS peaks retain headroom!
                            if dsp_active {
                                let (new_rate, _) = dsp_proc.process_block(
                                    &mut f64_buf,
                                    channels,
                                    pcm_equiv_rate,
                                    max_device_rate,
                                );
                                active_out_rate.store(new_rate, Ordering::Relaxed);
                            }
                            if apply_lvl {
                                let lin = 10_f64.powf(lvl_gain_db as f64 / 20.0);
                                for s in &mut f64_buf {
                                    *s *= lin;
                                }
                            }
                            dsp_proc.quantize_to_i32(
                                &f64_buf,
                                channels,
                                quant_bits,
                                dsp_cfg_now.dither_enabled
                                    && (dsp_active || apply_lvl || quant_bits < src_fmt.bit_depth),
                                &mut scratch_pcm,
                            );
                            emitted_out_frames += (scratch_pcm.len() / channels) as u64;
                            enqueue_pcm(
                                &mut prod,
                                &scratch_pcm,
                                &mut pending_pcm,
                                &mut pending_pcm_pos,
                                &wake,
                            );
                            continue;
                        }

                        let samples = &mut scratch_pcm;
                        let chunk_frames = (samples.len() / channels) as u64;
                        let xf_secs = f32::from_bits(crossfade_bits.load(Ordering::Relaxed));
                        if !is_dsd
                            && fade_ctx.is_none()
                            && xf_secs > 0.01
                            && repeat_mode_from_u8(repeat_mode.load(Ordering::Relaxed))
                                != RepeatMode::One
                            && !queue.is_empty()
                            && duration_secs > (xf_secs as f64) * 1.5
                            && total_est_frames > decoded_frames
                        {
                            let fade_frames = (xf_secs as f64 * pcm_equiv_rate as f64) as u64;
                            let rem = total_est_frames.saturating_sub(decoded_frames);
                            // Trigger with one chunk of lookahead so coarse decoder buffers never skip the fade window.
                            if rem <= fade_frames.saturating_add(chunk_frames) {
                                if let Some(next_path) = queue.front().cloned() {
                                    if let Ok(next_dec) = open_decoder(&next_path) {
                                        let next_out = stream_format_for_output(
                                            next_dec.format(),
                                            config.dsd_strategy,
                                            dsp_active,
                                        );
                                        if !matches!(next_dec.format().encoding, SampleEncoding::Dsd { .. })
                                            && next_out.sample_rate == base_fmt.sample_rate
                                            && next_out.channels == out_fmt.channels
                                            && next_out.bit_depth == base_fmt.bit_depth
                                        {
                                            queue.pop_front();
                                            queue_state.lock().unwrap().queue = queue.clone();
                                            fade_ctx = Some(CrossfadeState {
                                                next_path,
                                                decoder: next_dec,
                                                pending: Vec::new(),
                                                pending_pos: 0,
                                                fade_frames: rem.max(1),
                                                frames_mixed: 0,
                                            });
                                        }
                                    }
                                }
                            }
                        }

                        if let Some(xf) = fade_ctx.as_mut() {
                            xf.mix_equal_power(samples, channels);
                        }

                        decoded_frames += chunk_frames;

                        // Leave integer samples untouched when DSP and volume leveling are bypassed or in DoP mode.
                        let cur_is_dop = is_dsd && active_is_dop && !dsp_active && !apply_lvl;
                        if !cur_is_dop && (dsp_active || apply_lvl) {
                            f64_buf.clear();
                            f64_buf.extend(samples.iter().map(|&s| s as f64 * INV_I32_SCALE));
                            if dsp_active {
                                let (new_rate, _) = dsp_proc.process_block(
                                    &mut f64_buf,
                                    channels,
                                    pcm_equiv_rate,
                                    max_device_rate,
                                );
                                active_out_rate.store(new_rate, Ordering::Relaxed);
                            }
                            if apply_lvl {
                                let lin = 10_f64.powf(lvl_gain_db as f64 / 20.0);
                                for s in &mut f64_buf {
                                    *s *= lin;
                                }
                            }
                            dsp_proc.quantize_to_i32(
                                &f64_buf,
                                channels,
                                quant_bits,
                                dsp_cfg_now.dither_enabled,
                                samples,
                            );
                        }

                        emitted_out_frames += (samples.len() / channels) as u64;
                        enqueue_pcm(
                            &mut prod,
                            samples,
                            &mut pending_pcm,
                            &mut pending_pcm_pos,
                            &wake,
                        );
                    }
                    chunk_res @ (Ok(false) | Err(_)) => {
                        if let Err(err) = chunk_res {
                            if !stopped.load(Ordering::Acquire) {
                                if let Some(ref cb) = on_error {
                                    cb(err.to_string());
                                }
                            }
                        }
                        // Flush any odd final DSD byte per channel padded with 0x69 silence so no note is lost.
                        let dsp_cfg_now = dsp_handle.load();
                        let lvl_gain_db = f32::from_bits(leveling_bits.load(Ordering::Relaxed));
                        let apply_lvl = lvl_gain_db.is_finite() && lvl_gain_db.abs() > 0.01;
                        let dsp_active = dsp_cfg_now.is_effectively_active();
                        if is_dsd && !active_native_dsd && !dsd_leftover.is_empty() {
                            let pair_stride = channels * 2;
                            dsd_leftover.resize(pair_stride, 0x69);
                            scratch_pcm.clear();
                            if active_is_dop && !dsp_active && !apply_lvl {
                                pack_dop_v11(&dsd_leftover, channels, &mut dop_toggle, &mut scratch_pcm);
                            } else {
                                dsd_dec.decimate_to_f64(&dsd_leftover, channels, &mut f64_buf);
                                let dec_rate = if pcm_equiv_rate != out_fmt.sample_rate
                                    && !(dsp_active && dsp_cfg_now.src.enabled)
                                {
                                    dsd_src.process(
                                        &mut f64_buf,
                                        channels,
                                        pcm_equiv_rate,
                                        out_fmt.sample_rate,
                                        &retrono_core::SrcConfig::default(),
                                    );
                                    out_fmt.sample_rate
                                } else {
                                    pcm_equiv_rate
                                };
                                if dsp_active && !f64_buf.is_empty() {
                                    let (new_rate, _) = dsp_proc.process_block(
                                        &mut f64_buf,
                                        channels,
                                        dec_rate,
                                        max_device_rate,
                                    );
                                    active_out_rate.store(new_rate, Ordering::Relaxed);
                                }
                                if !f64_buf.is_empty() {
                                    if apply_lvl {
                                        let lin = 10_f64.powf(lvl_gain_db as f64 / 20.0);
                                        for s in &mut f64_buf {
                                            *s *= lin;
                                        }
                                    }
                                    dsp_proc.quantize_to_i32(
                                        &f64_buf,
                                        channels,
                                        negotiated_bits.min(out_fmt.bit_depth),
                                        dsp_cfg_now.dither_enabled,
                                        &mut scratch_pcm,
                                    );
                                }
                            }
                            if !scratch_pcm.is_empty() {
                                emitted_out_frames += (scratch_pcm.len() / channels) as u64;
                                enqueue_pcm(
                                    &mut prod,
                                    &scratch_pcm,
                                    &mut pending_pcm,
                                    &mut pending_pcm_pos,
                                    &wake,
                                );
                            }
                            dsd_leftover.clear();
                        }
                        if is_dsd && !active_native_dsd && (!active_is_dop || dsp_active || apply_lvl) {
                            f64_buf.clear();
                            dsd_src.flush_all(&mut f64_buf);
                            if !f64_buf.is_empty() {
                                if dsp_active {
                                    let (new_rate, _) = dsp_proc.process_block(
                                        &mut f64_buf,
                                        channels,
                                        out_fmt.sample_rate,
                                        max_device_rate,
                                    );
                                    active_out_rate.store(new_rate, Ordering::Relaxed);
                                }
                                if apply_lvl {
                                    let lin = 10_f64.powf(lvl_gain_db as f64 / 20.0);
                                    for s in &mut f64_buf {
                                        *s *= lin;
                                    }
                                }
                                dsp_proc.quantize_to_i32(
                                    &f64_buf,
                                    channels,
                                    negotiated_bits.min(out_fmt.bit_depth),
                                    dsp_cfg_now.dither_enabled,
                                    &mut scratch_pcm,
                                );
                                emitted_out_frames += (scratch_pcm.len() / channels) as u64;
                                enqueue_pcm(
                                    &mut prod,
                                    &scratch_pcm,
                                    &mut pending_pcm,
                                    &mut pending_pcm_pos,
                                    &wake,
                                );
                            }
                        }
                        if let Some(xf) = fade_ctx.take() {
                            let tail = if xf.pending_pos < xf.pending.len() {
                                xf.pending[xf.pending_pos..].to_vec()
                            } else {
                                Vec::new()
                            };
                            preopened = Some((xf.next_path, xf.decoder, tail));
                            xf_handed_off = true;
                        } else if !active_native_dsd && !active_is_dop && dsp_active {
                            dsp_proc.flush_tail(
                                channels,
                                active_out_rate.load(Ordering::Relaxed),
                                leveling_opt(&leveling_bits),
                                &mut f64_buf,
                            );
                            if !f64_buf.is_empty() {
                                dsp_proc.quantize_to_i32(
                                    &f64_buf,
                                    channels,
                                    negotiated_bits.min(out_fmt.bit_depth),
                                    dsp_cfg_now.dither_enabled,
                                    &mut scratch_pcm,
                                );
                                emitted_out_frames += (scratch_pcm.len() / channels) as u64;
                                enqueue_pcm(
                                    &mut prod,
                                    &scratch_pcm,
                                    &mut pending_pcm,
                                    &mut pending_pcm_pos,
                                    &wake,
                                );
                            }
                        }
                        eof = true;
                    }
                }
            } else {
                wake.wait_space(Duration::from_millis(5));
            }
        }

        if stopped.load(Ordering::Acquire) {
            break;
        }
        if emitted_out_frames > 0 {
            let _ = send_out(OutCtrl::MarkTrackBoundary {
                frames: emitted_out_frames,
            });
        }
        if xf_handed_off {
            continue;
        }
        if repeat_mode_from_u8(repeat_mode.load(Ordering::Relaxed)) == RepeatMode::One {
            continue;
        }
        if let Some(next) = queue.pop_front() {
            current_path = next;
        } else if repeat_mode_from_u8(repeat_mode.load(Ordering::Relaxed)) == RepeatMode::All {
            let mut cycle = if repeat_cycle.is_empty() {
                vec![current_path.clone()]
            } else {
                repeat_cycle.clone()
            };
            if shuffle_flag.load(Ordering::Relaxed) && cycle.len() > 1 {
                crate::shuffle_slice(&mut cycle);
                if cycle.first() == Some(&current_path) {
                    cycle.rotate_left(1);
                }
            }
            let mut iter = cycle.into_iter();
            if let Some(first) = iter.next() {
                current_path = first;
                queue.clear();
                queue.extend(iter);
                queue_state.lock().unwrap().queue = queue.clone();
            } else {
                break;
            }
        } else {
            break;
        }
    }

    if !output_dead {
        if stopped.load(Ordering::Acquire) {
            let _ = send_out(OutCtrl::Stop);
        } else {
            let (ack_tx, ack_rx) = flume::bounded(1);
            if send_out(OutCtrl::DrainAndStop(ack_tx)) {
                let _ = recv_out_ack(&ack_rx, &out_tx);
            }
        }
    }
    drop(out_tx);
    let _ = out_handle.join();

    finished.store(true, Ordering::Release);
    let mut s = state.lock().unwrap();
    s.playing = false;
    s.queue_len = queue.len();
    on_update(s.clone());
}

struct CrossfadeState {
    next_path: PathBuf,
    decoder: Box<dyn AudioDecoder>,
    pending: Vec<f64>,
    pending_pos: usize,
    fade_frames: u64,
    frames_mixed: u64,
}

impl CrossfadeState {
    fn next_sample(&mut self) -> f64 {
        while self.pending_pos >= self.pending.len() {
            self.pending.clear();
            self.pending_pos = 0;
            match self.decoder.next_chunk() {
                Ok(Some(DecodedChunk::PcmI32(pcm))) if !pcm.is_empty() => {
                    self.pending.extend(pcm.into_iter().map(|s| s as f64 * INV_I32_SCALE));
                }
                Ok(Some(DecodedChunk::PcmF64(pcm))) if !pcm.is_empty() => {
                    self.pending = pcm;
                }
                _ => return 0.0,
            }
        }
        let s = self.pending[self.pending_pos];
        self.pending_pos += 1;
        s
    }

    fn mix_equal_power(&mut self, samples: &mut [i32], channels: usize) {
        let scale = i32::MAX as f64 + 1.0;
        let frames = samples.len() / channels;
        for f in 0..frames {
            let t = (self.frames_mixed as f64 / self.fade_frames as f64).clamp(0.0, 1.0);
            let gain_a = (t * FRAC_PI_2).cos();
            let gain_b = (t * FRAC_PI_2).sin();
            let base = f * channels;
            for ch in 0..channels {
                let a = samples[base + ch] as f64 * INV_I32_SCALE;
                let b = self.next_sample();
                samples[base + ch] = ((a * gain_a + b * gain_b) * scale)
                    .clamp(i32::MIN as f64, i32::MAX as f64) as i32;
            }
            self.frames_mixed += 1;
        }
    }

    fn mix_equal_power_f64(&mut self, samples: &mut [f64], channels: usize) {
        let frames = samples.len() / channels;
        for f in 0..frames {
            let t = (self.frames_mixed as f64 / self.fade_frames as f64).clamp(0.0, 1.0);
            let gain_a = (t * FRAC_PI_2).cos();
            let gain_b = (t * FRAC_PI_2).sin();
            let base = f * channels;
            for ch in 0..channels {
                let a = samples[base + ch];
                let b = self.next_sample();
                samples[base + ch] = a * gain_a + b * gain_b;
            }
            self.frames_mixed += 1;
        }
    }
}

fn push_some_bulk(prod: &mut Producer<i32>, samples: &[i32], wake: &RingWake) -> usize {
    let slots = prod.slots();
    if slots == 0 || samples.is_empty() {
        return 0;
    }
    let take = slots.min(samples.len());
    if let Ok(mut chunk) = prod.write_chunk(take) {
        let (first, second) = chunk.as_mut_slices();
        let n1 = first.len();
        first.copy_from_slice(&samples[..n1]);
        if !second.is_empty() {
            second.copy_from_slice(&samples[n1..take]);
        }
        chunk.commit_all();
        wake.notify_data();
        take
    } else {
        0
    }
}

fn push_some_bulk_u8(prod: &mut Producer<u8>, bytes: &[u8], wake: &RingWake) -> usize {
    let slots = prod.slots();
    if slots == 0 || bytes.is_empty() {
        return 0;
    }
    let take = slots.min(bytes.len());
    if let Ok(mut chunk) = prod.write_chunk(take) {
        let (first, second) = chunk.as_mut_slices();
        let n1 = first.len();
        first.copy_from_slice(&bytes[..n1]);
        if !second.is_empty() {
            second.copy_from_slice(&bytes[n1..take]);
        }
        chunk.commit_all();
        wake.notify_data();
        take
    } else {
        0
    }
}

fn enqueue_pcm(
    prod: &mut Producer<i32>,
    samples: &[i32],
    pending: &mut Vec<i32>,
    pending_pos: &mut usize,
    wake: &RingWake,
) {
    if samples.is_empty() {
        return;
    }
    if *pending_pos < pending.len() {
        pending.extend_from_slice(samples);
        return;
    }
    let wrote = push_some_bulk(prod, samples, wake);
    if wrote < samples.len() {
        pending.clear();
        pending.extend_from_slice(&samples[wrote..]);
        *pending_pos = 0;
    }
}

fn enqueue_dsd(
    prod: &mut Producer<u8>,
    bytes: &[u8],
    pending: &mut Vec<u8>,
    pending_pos: &mut usize,
    wake: &RingWake,
) {
    if bytes.is_empty() {
        return;
    }
    if *pending_pos < pending.len() {
        pending.extend_from_slice(bytes);
        return;
    }
    let wrote = push_some_bulk_u8(prod, bytes, wake);
    if wrote < bytes.len() {
        pending.clear();
        pending.extend_from_slice(&bytes[wrote..]);
        *pending_pos = 0;
    }
}

fn flush_some_dsd(
    cons: &mut Consumer<u8>,
    backend: &mut dyn OutputBackend,
    channels: usize,
    consume_buf: &mut [u8],
    muted: &AtomicBool,
) -> FlushResult {
    let ch = channels.max(1);
    let pair_stride = ch * 2;
    let available = cons.slots();
    let max_bytes = (consume_buf.len() / pair_stride) * pair_stride;
    let take = (available.min(max_bytes) / pair_stride) * pair_stride;
    if take == 0 {
        return FlushResult::WouldBlock;
    }
    let Ok(chunk) = cons.read_chunk(take) else {
        return FlushResult::WouldBlock;
    };
    if muted.load(Ordering::Relaxed) {
        consume_buf[..take].fill(0x69);
    } else {
        let (first, second) = chunk.as_slices();
        let n1 = first.len();
        consume_buf[..n1].copy_from_slice(first);
        if !second.is_empty() {
            consume_buf[n1..take].copy_from_slice(second);
        }
    }
    match backend.write_dsd_bytes(&consume_buf[..take], ch) {
        Ok(written_bytes) if written_bytes > 0 => {
            let consumed = written_bytes.min(take);
            chunk.commit(consumed);
            FlushResult::Wrote(consumed)
        }
        Ok(_) => {
            chunk.commit(0);
            FlushResult::WouldBlock
        }
        Err(_) => {
            chunk.commit(0);
            FlushResult::Fatal
        }
    }
}

/// Zero-allocation transfer from lock-free ring buffer to the output backend.
/// Preserves DoP marker bytes untouched when volume != 1.0 and emits valid `0x69` silence on mute.
#[allow(clippy::too_many_arguments)]
fn flush_some(
    cons: &mut Consumer<i32>,
    backend: &mut dyn OutputBackend,
    channels: usize,
    consume_buf: &mut [i32],
    volume_bits: &AtomicU32,
    muted: &AtomicBool,
    is_dop: bool,
    dop_mute_toggle: &mut bool,
) -> FlushResult {
    let available = cons.slots();
    let max_samples = (consume_buf.len() / channels) * channels;
    let take = (available.min(max_samples) / channels) * channels;
    if take == 0 {
        return FlushResult::WouldBlock;
    }

    let Ok(chunk) = cons.read_chunk(take) else {
        return FlushResult::WouldBlock;
    };
    let (first, second) = chunk.as_slices();

    let is_muted = muted.load(Ordering::Relaxed);
    let vol = f32::from_bits(volume_bits.load(Ordering::Relaxed));
    let unity = !is_muted && (vol - 1.0).abs() < 1e-6;

    if is_dop {
        if is_muted {
            // DoP silence uses valid 0x05/0xFA markers with 0x6969 payload instead of PCM zeroing.
            let frames = take / channels;
            for f in 0..frames {
                let marker: u32 = if *dop_mute_toggle { 0xFA } else { 0x05 };
                *dop_mute_toggle = !*dop_mute_toggle;
                let word = (((marker << 16) | 0x6969) << 8) as i32;
                let base = f * channels;
                consume_buf[base..base + channels].fill(word);
            }
        } else {
            let n1 = first.len();
            consume_buf[..n1].copy_from_slice(first);
            if !second.is_empty() {
                consume_buf[n1..take].copy_from_slice(second);
            }
            let frames = take / channels;
            if frames > 0 {
                let last_word = consume_buf[(frames - 1) * channels];
                *dop_mute_toggle = ((last_word as u32) >> 24) == 0x05;
            }
        }
    } else if is_muted {
        consume_buf[..take].fill(0);
    } else if unity {
        let n1 = first.len();
        consume_buf[..n1].copy_from_slice(first);
        if !second.is_empty() {
            consume_buf[n1..take].copy_from_slice(second);
        }
    } else {
        let scale = vol as f64;
        let n1 = first.len();
        for (dst, &s) in consume_buf[..n1].iter_mut().zip(first.iter()) {
            *dst = (s as f64 * scale).clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        }
        if !second.is_empty() {
            for (dst, &s) in consume_buf[n1..take].iter_mut().zip(second.iter()) {
                *dst = (s as f64 * scale).clamp(i32::MIN as f64, i32::MAX as f64) as i32;
            }
        }
    }

    match backend.write_i32(&consume_buf[..take], channels) {
        Ok(written_frames) if written_frames > 0 => {
            let consumed = (written_frames * channels).min(take);
            chunk.commit(consumed);
            FlushResult::Wrote(written_frames)
        }
        Ok(_) => {
            chunk.commit(0);
            FlushResult::WouldBlock
        }
        Err(_) => {
            chunk.commit(0);
            FlushResult::Fatal
        }
    }
}

/// Drains remaining ring buffer audio to the backend. Returns `true` if drained cleanly, `false` on fatal error or stop.
#[allow(clippy::too_many_arguments)]
fn drain_ring(
    cons: &mut Consumer<i32>,
    dsd_cons: &mut Consumer<u8>,
    backend: &mut dyn OutputBackend,
    channels: usize,
    consume_buf: &mut [i32],
    consume_dsd_buf: &mut [u8],
    volume_bits: &AtomicU32,
    muted: &AtomicBool,
    is_dop: bool,
    is_native_dsd: bool,
    dop_mute_toggle: &mut bool,
    paused: &AtomicBool,
    stopped: &AtomicBool,
) -> bool {
    let ch = channels.max(1);
    let pair_stride = ch * 2;
    let mut stalled = 0u32;
    if is_native_dsd {
        while dsd_cons.slots() >= pair_stride && !stopped.load(Ordering::Acquire) {
            if paused.load(Ordering::Acquire) {
                backend.set_muted(muted.load(Ordering::Acquire));
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            backend.set_muted(muted.load(Ordering::Acquire));
            match flush_some_dsd(dsd_cons, backend, ch, consume_dsd_buf, muted) {
                FlushResult::Wrote(_) => stalled = 0,
                FlushResult::WouldBlock => {
                    stalled += 1;
                    if stalled > DRAIN_MAX_STALL_ITERS {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                FlushResult::Fatal => return false,
            }
        }
        return !stopped.load(Ordering::Acquire);
    }

    while cons.slots() >= ch && !stopped.load(Ordering::Acquire) {
        if paused.load(Ordering::Acquire) {
            backend.set_muted(muted.load(Ordering::Acquire));
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        backend.set_muted(muted.load(Ordering::Acquire));
        match flush_some(
            cons,
            backend,
            ch,
            consume_buf,
            volume_bits,
            muted,
            is_dop,
            dop_mute_toggle,
        ) {
            FlushResult::Wrote(_) => stalled = 0,
            FlushResult::WouldBlock => {
                stalled += 1;
                if stalled > DRAIN_MAX_STALL_ITERS {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            FlushResult::Fatal => return false,
        }
    }
    !stopped.load(Ordering::Acquire)
}
