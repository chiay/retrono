pub mod decoder;
pub mod output;
pub mod pipeline;
mod rt_thread;
pub mod signal_path;

use output::default_backend;
use pipeline::{ActivePipeline, EngineCtrl, LevelingResolver};
use retrono_core::{
    CoreResult, DeviceInfo, DspConfig, OutputBackend, OutputConfig, PlaybackState, RepeatMode,
};
use retrono_dsp::DspHandle;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

pub type BackendFactory = Arc<dyn Fn() -> Box<dyn OutputBackend> + Send + Sync>;

#[derive(Debug, Clone)]
pub struct TransferSnapshot {
    pub current_path: Option<PathBuf>,
    pub position_secs: f64,
    pub playing: bool,
    pub history: Vec<PathBuf>,
    pub queue: VecDeque<PathBuf>,
    pub repeat_cycle: Vec<PathBuf>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub crossfade_secs: f32,
}

pub struct AudioEngine {
    pipeline: Option<ActivePipeline>,
    history: Vec<PathBuf>,
    current_path: Option<PathBuf>,
    queue: VecDeque<PathBuf>,
    repeat_cycle: Vec<PathBuf>,
    unshuffled_queue: Option<VecDeque<PathBuf>>,
    shuffle: bool,
    repeat: RepeatMode,
    crossfade_secs: f32,
    leveling_gain_db: f32,
    leveling_resolver: Option<LevelingResolver>,
    dsp_handle: DspHandle,
    config: OutputConfig,
    volume: f32,
    muted: bool,
    backend_factory: BackendFactory,
    on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
    on_error: Option<Arc<dyn Fn(String) + Send + Sync>>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new(Arc::new(|_| {}))
    }
}

impl AudioEngine {
    pub fn new(on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>) -> Self {
        Self::with_backend_factory(Arc::new(default_backend), on_update)
    }

    pub fn with_backend_factory(
        backend_factory: BackendFactory,
        on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
    ) -> Self {
        Self {
            pipeline: None,
            history: Vec::new(),
            current_path: None,
            queue: VecDeque::new(),
            repeat_cycle: Vec::new(),
            unshuffled_queue: None,
            shuffle: false,
            repeat: RepeatMode::Off,
            crossfade_secs: 0.0,
            leveling_gain_db: 0.0,
            leveling_resolver: None,
            dsp_handle: DspHandle::default(),
            config: OutputConfig::default(),
            volume: 1.0,
            muted: false,
            backend_factory,
            on_update,
            on_error: None,
        }
    }

    pub fn set_on_error(&mut self, cb: Arc<dyn Fn(String) + Send + Sync>) {
        self.on_error = Some(cb);
    }

    pub fn dsp_handle(&self) -> DspHandle {
        self.dsp_handle.clone()
    }

    pub fn dsp_config(&self) -> DspConfig {
        (*self.dsp_handle.load()).clone()
    }

    pub fn set_dsp_config(&mut self, cfg: DspConfig) {
        self.dsp_handle.update(cfg);
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::RefreshDsp);
        } else {
            (self.on_update)(self.state());
        }
    }

    pub fn open_control_panel(&self, device_id: Option<&str>) -> CoreResult<()> {
        (self.backend_factory)().open_control_panel(device_id)
    }

    pub fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        (self.backend_factory)().list_devices()
    }

    pub fn open_files(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.open_tracks_at(&paths, 0);
    }

    pub fn open_slice(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        self.open_tracks_at(paths, 0);
    }

    pub fn open_tracks_at(&mut self, paths: &[PathBuf], start_index: usize) {
        if start_index >= paths.len() {
            return;
        }
        self.repeat_cycle = paths.to_vec();
        let first = paths[start_index].clone();
        self.queue.clear();
        if self.shuffle {
            let orig: VecDeque<PathBuf> = paths[..start_index]
                .iter()
                .chain(paths[start_index + 1..].iter())
                .cloned()
                .collect();
            self.queue = orig.clone();
            shuffle_deque(&mut self.queue);
            self.unshuffled_queue = Some(orig);
        } else {
            self.queue.extend(paths[start_index + 1..].iter().cloned());
            self.unshuffled_queue = None;
        }
        self.start_track(first);
    }

    pub fn open_shuffled(&mut self, paths: &[PathBuf], start_index: Option<usize>) {
        if paths.is_empty() {
            return;
        }
        self.repeat_cycle = paths.to_vec();
        let (first, mut deque, mut orig) = if let Some(idx) = start_index.filter(|&i| i < paths.len()) {
            let first = paths[idx].clone();
            let rest: VecDeque<PathBuf> = paths[..idx]
                .iter()
                .chain(paths[idx + 1..].iter())
                .cloned()
                .collect();
            let orig = rest.clone();
            (first, rest, orig)
        } else {
            let deque: VecDeque<PathBuf> = paths.iter().cloned().collect();
            let orig = deque.clone();
            (PathBuf::new(), deque, orig)
        };
        shuffle_deque(&mut deque);
        let start_track = if start_index.is_some_and(|i| i < paths.len()) {
            first
        } else {
            let Some(picked) = deque.pop_front() else {
                return;
            };
            if let Some(pos) = orig.iter().position(|p| p == &picked) {
                orig.remove(pos);
            }
            picked
        };
        self.shuffle = true;
        self.queue = deque;
        self.unshuffled_queue = Some(orig);
        self.start_track(start_track);
    }

    pub fn queue_next(&mut self, path: PathBuf) {
        self.queue.push_back(path.clone());
        self.repeat_cycle.push(path.clone());
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::QueueNext(path));
            pipeline.send(EngineCtrl::SetRepeatCycle(self.repeat_cycle.clone()));
        }
    }

    pub fn play_next(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.sync_from_pipeline();
        if self.current_path.is_none() {
            self.open_files(paths);
            return;
        }
        self.repeat_cycle.extend(paths.iter().cloned());
        for p in paths.into_iter().rev() {
            self.queue.push_front(p);
        }
        self.sync_pipeline_queue();
        self.sync_pipeline_repeat_cycle();
    }

    pub fn add_to_queue(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.sync_from_pipeline();
        if self.current_path.is_none() {
            self.open_files(paths);
            return;
        }
        self.repeat_cycle.extend(paths.iter().cloned());
        self.queue.extend(paths);
        self.sync_pipeline_queue();
        self.sync_pipeline_repeat_cycle();
    }

    /// Appends continuation tracks (e.g. Play Across Albums or Local Radio)
    /// without growing `repeat_cycle`.
    pub fn append_continuation(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.current_path.is_none() {
            return;
        }
        self.sync_from_pipeline();
        self.queue.extend(paths);
        self.sync_pipeline_queue();
    }

    pub fn jump_to(&mut self, idx: usize) {
        self.sync_from_pipeline();
        if idx >= self.queue.len() {
            return;
        }
        let target = self.queue[idx].clone();
        for _ in 0..=idx {
            self.queue.pop_front();
        }
        self.start_track(target);
    }

    pub fn remove_upcoming(&mut self, idx: usize) {
        self.sync_from_pipeline();
        if idx < self.queue.len() {
            self.queue.remove(idx);
            self.sync_pipeline_queue();
        }
    }

    pub fn move_upcoming(&mut self, from: usize, to: usize) {
        self.sync_from_pipeline();
        if from >= self.queue.len() || to >= self.queue.len() || from == to {
            return;
        }
        if let Some(item) = self.queue.remove(from) {
            self.queue.insert(to, item);
            self.sync_pipeline_queue();
        }
    }

    pub fn clear_upcoming(&mut self) {
        self.sync_from_pipeline();
        self.queue.clear();
        self.unshuffled_queue = None;
        self.repeat_cycle = self.current_path.iter().cloned().collect();
        self.sync_pipeline_queue();
        self.sync_pipeline_repeat_cycle();
    }

    pub fn set_shuffle(&mut self, enabled: bool) -> bool {
        self.sync_from_pipeline();
        if self.shuffle == enabled {
            if let Some(pipeline) = &self.pipeline {
                pipeline.send(EngineCtrl::SetShuffle(self.shuffle));
            }
            return self.shuffle;
        }
        self.shuffle = enabled;
        if self.shuffle {
            self.unshuffled_queue = Some(self.queue.clone());
            shuffle_deque(&mut self.queue);
        } else if let Some(orig) = self.unshuffled_queue.take() {
            self.queue = orig;
        }
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::SetShuffle(self.shuffle));
        }
        self.sync_pipeline_queue();
        self.shuffle
    }

    pub fn toggle_shuffle(&mut self) -> bool {
        self.set_shuffle(!self.shuffle)
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) -> RepeatMode {
        self.repeat = mode;
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::SetRepeatMode(self.repeat));
        }
        self.repeat
    }

    pub fn cycle_repeat(&mut self) -> RepeatMode {
        self.set_repeat(self.repeat.next())
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn crossfade_secs(&self) -> f32 {
        self.crossfade_secs
    }

    pub fn set_crossfade_secs(&mut self, secs: f32) {
        self.crossfade_secs = secs.clamp(0.0, 12.0);
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::SetCrossfadeSecs(self.crossfade_secs));
        }
    }

    pub fn set_leveling_gain_db(&mut self, gain_db: f32) {
        self.leveling_gain_db = gain_db.clamp(-24.0, 12.0);
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::SetLevelingGainDb(self.leveling_gain_db));
        }
    }

    pub fn set_leveling_resolver(&mut self, resolver: LevelingResolver) {
        self.leveling_resolver = Some(resolver);
    }

    fn sync_from_pipeline(&mut self) {
        if let Some(pipeline) = &self.pipeline {
            let qs = pipeline.queue_state();
            self.current_path = Some(qs.current_path);
            self.queue = qs.queue;
            self.history = qs.history;
        }
    }

    pub fn queue_paths(&self) -> (Vec<PathBuf>, Option<PathBuf>, Vec<PathBuf>) {
        if let Some(pipeline) = &self.pipeline {
            let qs = pipeline.queue_state();
            let cur = qs.current_path;
            let past = if qs.history.last() == Some(&cur) {
                qs.history[..qs.history.len().saturating_sub(1)].to_vec()
            } else {
                qs.history
            };
            return (past, Some(cur), qs.queue.into_iter().collect());
        }
        let past = if let Some(cur) = self.current_path.as_ref() {
            if self.history.last() == Some(cur) {
                self.history[..self.history.len().saturating_sub(1)].to_vec()
            } else {
                self.history.clone()
            }
        } else {
            self.history.clone()
        };
        (past, self.current_path.clone(), self.queue.iter().cloned().collect())
    }

    fn sync_pipeline_queue(&self) {
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::ReplaceQueue(self.queue.clone()));
        }
    }

    fn sync_pipeline_repeat_cycle(&self) {
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::SetRepeatCycle(self.repeat_cycle.clone()));
        }
    }

    fn start_track(&mut self, path: PathBuf) {
        if let Some(old) = self.pipeline.take() {
            old.stop();
        }
        self.current_path = Some(path.clone());
        self.history.push(path.clone());
        let backend = (self.backend_factory)();
        self.pipeline = Some(ActivePipeline::spawn_full(
            path,
            self.queue.clone(),
            self.history.clone(),
            self.config.clone(),
            backend,
            self.volume,
            self.muted,
            self.crossfade_secs,
            self.leveling_gain_db,
            self.repeat,
            self.shuffle,
            self.repeat_cycle.clone(),
            self.dsp_handle.clone(),
            self.on_update.clone(),
            self.leveling_resolver.clone(),
            None,
            0.0,
            false,
            self.on_error.clone(),
        ));
    }

    pub fn open_stream(&mut self, display_path: PathBuf, decoder: Box<dyn retrono_core::AudioDecoder>) {
        if let Some(old) = self.pipeline.take() {
            old.stop();
        }
        self.queue.clear();
        self.repeat_cycle.clear();
        self.unshuffled_queue = None;
        self.current_path = Some(display_path.clone());
        if !display_path.to_str().is_some_and(|s| s.starts_with("radio://")) {
            self.history.push(display_path.clone());
        }
        let backend = (self.backend_factory)();
        self.pipeline = Some(ActivePipeline::spawn_full(
            display_path,
            VecDeque::new(),
            self.history.clone(),
            self.config.clone(),
            backend,
            self.volume,
            self.muted,
            0.0,
            0.0,
            RepeatMode::Off,
            false,
            Vec::new(),
            self.dsp_handle.clone(),
            self.on_update.clone(),
            None,
            Some(decoder),
            0.0,
            false,
            self.on_error.clone(),
        ));
    }

    pub fn play(&mut self) -> PlaybackState {
        if self.pipeline.as_ref().is_some_and(|p| p.is_finished()) {
            self.pipeline = None;
        }
        if let Some(pipeline) = &self.pipeline {
            let snap = pipeline.snapshot();
            if snap.playing {
                return snap;
            }
            if pipeline.send(EngineCtrl::Resume) {
                return pipeline.snapshot();
            }
            self.pipeline = None;
        }
        if let Some(path) = self
            .current_path
            .clone()
            .filter(|p| !p.to_str().is_some_and(|s| s.starts_with("radio://")))
        {
            self.start_track(path);
        }
        self.state()
    }

    pub fn pause(&mut self) -> PlaybackState {
        if self.pipeline.as_ref().is_some_and(|p| p.is_finished()) {
            self.pipeline = None;
        }
        if let Some(pipeline) = &self.pipeline {
            let snap = pipeline.snapshot();
            if !snap.playing {
                return snap;
            }
            if pipeline.send(EngineCtrl::Pause) {
                return pipeline.snapshot();
            }
            self.pipeline = None;
        }
        self.state()
    }

    pub fn toggle_play_pause(&mut self) -> PlaybackState {
        if self.pipeline.as_ref().is_some_and(|p| p.is_finished()) {
            self.pipeline = None;
        }
        if let Some(pipeline) = &self.pipeline {
            let snap = pipeline.snapshot();
            let sent = if snap.playing {
                pipeline.send(EngineCtrl::Pause)
            } else {
                pipeline.send(EngineCtrl::Resume)
            };
            if sent {
                return pipeline.snapshot();
            }
            self.pipeline = None;
        }
        if let Some(path) = self
            .current_path
            .clone()
            .filter(|p| !p.to_str().is_some_and(|s| s.starts_with("radio://")))
        {
            self.start_track(path);
        }
        self.state()
    }

    pub fn stop(&mut self) {
        if let Some(pipeline) = self.pipeline.take() {
            pipeline.stop();
        }
        self.current_path = None;
        (self.on_update)(self.state());
    }

    pub fn seek(&mut self, secs: f64) {
        if self.pipeline.as_ref().is_some_and(|p| p.is_finished()) {
            self.pipeline = None;
        }
        if let Some(pipeline) = &self.pipeline {
            if pipeline.send(EngineCtrl::Seek(secs)) {
                return;
            }
            self.pipeline = None;
        }
        if self
            .current_path
            .as_ref()
            .is_some_and(|p| !p.to_str().is_some_and(|s| s.starts_with("radio://")))
        {
            let mut snap = self.capture_transfer();
            snap.position_secs = secs.max(0.0);
            snap.playing = false;
            self.restore_transfer(snap);
        }
    }

    pub fn next_track(&mut self) {
        self.sync_from_pipeline();
        if let Some(next) = self.queue.pop_front() {
            self.start_track(next);
        } else if self.repeat == RepeatMode::All {
            let mut cycle = if !self.repeat_cycle.is_empty() {
                self.repeat_cycle.clone()
            } else if let Some(cur) = self.current_path.clone() {
                vec![cur]
            } else {
                Vec::new()
            };
            if self.shuffle && cycle.len() > 1 {
                shuffle_slice(&mut cycle);
                if self.current_path.as_ref().is_some_and(|c| cycle.first() == Some(c)) {
                    cycle.rotate_left(1);
                }
            }
            if let Some((first, rest)) = cycle.split_first() {
                let first = first.clone();
                self.queue = rest.iter().cloned().collect();
                self.start_track(first);
            } else {
                self.stop();
            }
        } else {
            self.stop();
        }
    }

    pub fn prev_track(&mut self) {
        self.sync_from_pipeline();
        if self.history.len() >= 2 {
            let _current = self.history.pop();
            if let Some(prev) = self.history.pop() {
                self.start_track(prev);
            }
        } else if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::Seek(0.0));
        }
    }

    pub fn set_volume(&mut self, vol: f32) -> PlaybackState {
        self.volume = vol.clamp(0.0, 1.0);
        if self.volume > 0.0 {
            self.muted = false;
        }
        if self.pipeline.as_ref().is_some_and(|p| p.is_finished()) {
            self.pipeline = None;
        }
        if let Some(pipeline) = &self.pipeline {
            if pipeline.send(EngineCtrl::SetVolume(self.volume)) {
                return pipeline.snapshot();
            }
            self.pipeline = None;
        }
        let st = self.state();
        (self.on_update)(st.clone());
        st
    }

    pub fn toggle_mute(&mut self) -> PlaybackState {
        self.muted = !self.muted;
        if self.pipeline.as_ref().is_some_and(|p| p.is_finished()) {
            self.pipeline = None;
        }
        if let Some(pipeline) = &self.pipeline {
            if pipeline.send(EngineCtrl::SetMuted(self.muted)) {
                return pipeline.snapshot();
            }
            self.pipeline = None;
        }
        let st = self.state();
        (self.on_update)(st.clone());
        st
    }

    pub fn set_output_config(&mut self, config: OutputConfig) {
        self.config = config;
        if let Some(current) = self.current_path.clone() {
            if current.to_str().is_some_and(|s| s.starts_with("radio://")) {
                self.stop();
            } else {
                let snap = self.capture_transfer();
                self.restore_transfer(snap);
            }
        } else {
            (self.on_update)(self.state());
        }
    }

    pub fn set_backend_factory(&mut self, factory: BackendFactory) {
        self.backend_factory = factory;
        if let Some(current) = self.current_path.as_ref() {
            if current.to_str().is_some_and(|s| s.starts_with("radio://")) {
                self.stop();
            } else {
                let snap = self.capture_transfer();
                self.restore_transfer(snap);
            }
        }
    }

    pub fn capture_transfer(&mut self) -> TransferSnapshot {
        self.sync_from_pipeline();
        let st = self.state();
        let current_path = self
            .current_path
            .clone()
            .filter(|p| !p.to_str().is_some_and(|s| s.starts_with("radio://")));
        TransferSnapshot {
            current_path,
            position_secs: st.position_secs,
            playing: st.playing,
            history: self.history.clone(),
            queue: self.queue.clone(),
            repeat_cycle: self.repeat_cycle.clone(),
            shuffle: self.shuffle,
            repeat: self.repeat,
            crossfade_secs: self.crossfade_secs,
        }
    }

    pub fn restore_transfer(&mut self, snap: TransferSnapshot) {
        if let Some(old) = self.pipeline.take() {
            old.stop();
        }
        self.history = snap.history;
        self.queue = snap.queue;
        self.repeat_cycle = snap.repeat_cycle;
        self.unshuffled_queue = None;
        self.shuffle = snap.shuffle;
        self.repeat = snap.repeat;
        self.crossfade_secs = snap.crossfade_secs.clamp(0.0, 12.0);
        let target = snap
            .current_path
            .filter(|p| !p.to_str().is_some_and(|s| s.starts_with("radio://")));
        self.current_path = target.clone();
        if let Some(path) = target {
            let backend = (self.backend_factory)();
            self.pipeline = Some(ActivePipeline::spawn_full(
                path,
                self.queue.clone(),
                self.history.clone(),
                self.config.clone(),
                backend,
                self.volume,
                self.muted,
                self.crossfade_secs,
                self.leveling_gain_db,
                self.repeat,
                self.shuffle,
                self.repeat_cycle.clone(),
                self.dsp_handle.clone(),
                self.on_update.clone(),
                self.leveling_resolver.clone(),
                None,
                snap.position_secs,
                !snap.playing,
                self.on_error.clone(),
            ));
        } else {
            (self.on_update)(self.state());
        }
    }

    pub fn state(&self) -> PlaybackState {
        if let Some(pipeline) = &self.pipeline {
            pipeline.snapshot()
        } else {
            PlaybackState {
                volume: self.volume,
                muted: self.muted,
                crossfade_secs: self.crossfade_secs,
                volume_leveling_db: if self.leveling_gain_db.abs() > 0.01 {
                    Some(self.leveling_gain_db)
                } else {
                    None
                },
                output_config: self.config.clone(),
                queue_len: self.queue.len(),
                ..Default::default()
            }
        }
    }
}

pub(crate) fn shuffle_slice<T>(slice: &mut [T]) {
    let n = slice.len();
    if n < 2 {
        return;
    }
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
        | 1;
    for i in (1..n).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let j = (seed >> 33) as usize % (i + 1);
        slice.swap(i, j);
    }
}

fn shuffle_deque<T>(q: &mut VecDeque<T>) {
    let n = q.len();
    if n < 2 {
        return;
    }
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
        | 1;
    for i in (1..n).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let j = (seed >> 33) as usize % (i + 1);
        q.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrono_core::{AudioFormat, SignalQuality, SignalStage};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn write_test_wav(path: &std::path::Path, frames: u32, sample_val: i16) {
        let sample_rate: u32 = 44_100;
        let channels: u16 = 2;
        let bits: u16 = 16;
        let data_bytes = frames * channels as u32 * (bits as u32 / 8);
        let byte_rate = sample_rate * channels as u32 * (bits as u32 / 8);
        let block_align = channels * (bits / 8);
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        buf.extend_from_slice(&block_align.to_le_bytes());
        buf.extend_from_slice(&bits.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        for _ in 0..(frames * channels as u32) {
            buf.extend_from_slice(&sample_val.to_le_bytes());
        }
        std::fs::write(path, buf).unwrap();
    }

    #[derive(Default)]
    struct MockStats {
        frames_written: AtomicUsize,
        nonzero_after_mute: AtomicUsize,
        muted_seen: AtomicBool,
        expect_zero: AtomicBool,
    }

    struct SlowMockBackend {
        stats: Arc<MockStats>,
        write_delay: Duration,
        max_frames_per_write: usize,
    }

    impl OutputBackend for SlowMockBackend {
        fn name(&self) -> &'static str {
            "Mock"
        }

        fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
            Ok(Vec::new())
        }

        fn open(&mut self, _format: AudioFormat, _config: &OutputConfig) -> CoreResult<SignalStage> {
            Ok(SignalStage {
                name: "Mock".into(),
                detail: "Test".into(),
                quality: SignalQuality::Lossless,
            })
        }

        fn set_muted(&mut self, muted: bool) {
            if muted {
                self.stats.muted_seen.store(true, Ordering::Release);
            }
        }

        fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
            if !self.write_delay.is_zero() {
                std::thread::sleep(self.write_delay);
            }
            let ch = channels.max(1);
            let avail_frames = samples.len() / ch;
            let take = avail_frames.min(self.max_frames_per_write.max(1));
            if self.stats.expect_zero.load(Ordering::Acquire) {
                let nz = samples[..take * ch].iter().filter(|&&s| s != 0).count();
                self.stats.nonzero_after_mute.fetch_add(nz, Ordering::Relaxed);
            }
            self.stats.frames_written.fetch_add(take, Ordering::Relaxed);
            Ok(take)
        }

        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    fn temp_wav_path(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("retrono_{prefix}_{nanos}.wav"))
    }

    fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if pred() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        pred()
    }

    #[test]
    fn pause_and_resume_do_not_deadlock_when_ring_buffer_is_full() {
        // 7 seconds stereo 44.1 kHz = ~617k samples > 524,288 ring capacity so decoder hits backpressure.
        let path = temp_wav_path("pause_full");
        write_test_wav(&path, 44_100 * 7, 1000);

        let stats = Arc::new(MockStats::default());
        let updates: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
        let updates_cb = updates.clone();
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |st| {
            updates_cb.lock().unwrap().push(st.playing);
        });
        let stats_fac = stats.clone();
        let factory: BackendFactory = Arc::new(move || {
            Box::new(SlowMockBackend {
                stats: stats_fac.clone(),
                write_delay: Duration::from_millis(5),
                max_frames_per_write: 1024,
            })
        });

        let mut engine = AudioEngine::with_backend_factory(factory, on_update);
        engine.open_files(vec![path.clone()]);
        assert!(wait_until(Duration::from_secs(2), || {
            stats.frames_written.load(Ordering::Acquire) >= 2048
        }));
        // Give decoder time to completely saturate the ring buffer and hit pending backpressure.
        std::thread::sleep(Duration::from_millis(100));

        let paused_snap = engine.toggle_play_pause();
        assert!(!paused_snap.playing, "pause must immediately report playing=false");
        assert!(wait_until(Duration::from_secs(1), || {
            updates.lock().unwrap().contains(&false)
        }), "pipeline thread must process Pause and emit playing=false");

        let frames_at_pause = stats.frames_written.load(Ordering::Acquire);
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(
            stats.frames_written.load(Ordering::Acquire),
            frames_at_pause,
            "consumer must stop writing frames while paused"
        );

        let resumed_snap = engine.toggle_play_pause();
        assert!(resumed_snap.playing, "resume must immediately report playing=true");
        assert!(wait_until(Duration::from_secs(2), || {
            stats.frames_written.load(Ordering::Acquire) > frames_at_pause + 1024
        }), "consumer must resume writing frames after Pause -> Resume");

        engine.stop();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn toggle_mute_works_while_playing_and_paused_and_volume_auto_unmutes() {
        let path = temp_wav_path("mute_vol");
        write_test_wav(&path, 44_100 * 7, 1200);

        let stats = Arc::new(MockStats::default());
        let updates: Arc<Mutex<Vec<PlaybackState>>> = Arc::new(Mutex::new(Vec::new()));
        let updates_cb = updates.clone();
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |st| {
            updates_cb.lock().unwrap().push(st);
        });
        let stats_fac = stats.clone();
        let factory: BackendFactory = Arc::new(move || {
            Box::new(SlowMockBackend {
                stats: stats_fac.clone(),
                write_delay: Duration::from_millis(5),
                max_frames_per_write: 1024,
            })
        });

        let mut engine = AudioEngine::with_backend_factory(factory, on_update);
        engine.open_files(vec![path.clone()]);
        assert!(wait_until(Duration::from_secs(2), || {
            stats.frames_written.load(Ordering::Acquire) >= 2048
        }));

        let muted_snap = engine.toggle_mute();
        assert!(muted_snap.muted, "toggle_mute must immediately report muted=true");
        assert!(wait_until(Duration::from_secs(1), || {
            stats.muted_seen.load(Ordering::Acquire)
        }), "backend.set_muted(true) must be called");

        // Next writes after mute propagates must be silent zeroes.
        stats.nonzero_after_mute.store(0, Ordering::Release);
        stats.expect_zero.store(true, Ordering::Release);
        let before = stats.frames_written.load(Ordering::Acquire);
        assert!(wait_until(Duration::from_secs(1), || {
            stats.frames_written.load(Ordering::Acquire) > before + 2048
        }));
        stats.expect_zero.store(false, Ordering::Release);
        assert_eq!(
            stats.nonzero_after_mute.load(Ordering::Acquire),
            0,
            "PCM samples written while muted must all be zero"
        );

        // Adjusting volume > 0 must auto-unmute.
        let vol_snap = engine.set_volume(0.6);
        assert!(!vol_snap.muted, "set_volume(>0) must auto-unmute");
        assert!((vol_snap.volume - 0.6).abs() < 1e-4);

        // Muting while paused (even with full ring buffer) must report immediately.
        assert!(!engine.toggle_play_pause().playing);
        std::thread::sleep(Duration::from_millis(40));
        assert!(engine.toggle_mute().muted);
        assert!(wait_until(Duration::from_secs(1), || {
            updates.lock().unwrap().iter().any(|s| !s.playing && s.muted)
        }));

        engine.stop();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn eof_dead_pipeline_allows_mute_and_replay() {
        let path = temp_wav_path("eof_replay");
        write_test_wav(&path, 2048, 800);

        let stats = Arc::new(MockStats::default());
        let updates: Arc<Mutex<Vec<PlaybackState>>> = Arc::new(Mutex::new(Vec::new()));
        let updates_cb = updates.clone();
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |st| {
            updates_cb.lock().unwrap().push(st);
        });
        let stats_fac = stats.clone();
        let factory: BackendFactory = Arc::new(move || {
            Box::new(SlowMockBackend {
                stats: stats_fac.clone(),
                write_delay: Duration::ZERO,
                max_frames_per_write: 4096,
            })
        });

        let mut engine = AudioEngine::with_backend_factory(factory, on_update);
        engine.open_files(vec![path.clone()]);
        assert!(wait_until(Duration::from_secs(2), || {
            engine.pipeline.as_ref().is_some_and(|p| p.is_finished())
        }), "short track should reach EOF naturally");

        let before_updates = updates.lock().unwrap().len();
        let muted = engine.toggle_mute();
        assert!(muted.muted, "mute must work after EOF");
        assert!(
            updates.lock().unwrap().len() > before_updates,
            "mute after EOF must emit PlaybackUpdated"
        );

        let before_replay_frames = stats.frames_written.load(Ordering::Acquire);
        let replay = engine.toggle_play_pause();
        assert!(replay.playing, "play after EOF must restart playback");
        assert!(wait_until(Duration::from_secs(2), || {
            stats.frames_written.load(Ordering::Acquire) > before_replay_frames
        }), "restarted track must write frames to backend");

        engine.stop();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn open_shuffled_populates_queue_and_enables_shuffle() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_open_shuf_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<PathBuf> = (0..4)
            .map(|i| {
                let p = dir.join(format!("t{i}.wav"));
                write_test_wav(&p, 4410, 100);
                p
            })
            .collect();

        let stats = Arc::new(MockStats::default());
        let stats_fac = stats.clone();
        let factory: BackendFactory = Arc::new(move || {
            Box::new(SlowMockBackend {
                stats: stats_fac.clone(),
                write_delay: Duration::ZERO,
                max_frames_per_write: 4096,
            })
        });
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(|_| {});
        let mut engine = AudioEngine::with_backend_factory(factory, on_update);

        engine.open_shuffled(&paths, None);
        assert!(engine.shuffle);
        let (_, cur, up) = engine.queue_paths();
        let mut all_seen: Vec<PathBuf> = cur.into_iter().chain(up).collect();
        all_seen.sort();
        let mut expected = paths.clone();
        expected.sort();
        assert_eq!(all_seen, expected);

        engine.open_shuffled(&paths, Some(1));
        assert!(engine.shuffle);
        let (_, cur2, up2) = engine.queue_paths();
        assert_eq!(cur2.as_ref(), Some(&paths[1]));
        let mut all_seen2: Vec<PathBuf> = cur2.into_iter().chain(up2).collect();
        all_seen2.sort();
        assert_eq!(all_seen2, expected);

        engine.stop();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn explicit_play_and_pause_are_idempotent() {
        let path = temp_wav_path("play_pause_idemp");
        write_test_wav(&path, 44_100 * 7, 1000);

        let stats = Arc::new(MockStats::default());
        let stats_fac = stats.clone();
        let factory: BackendFactory = Arc::new(move || {
            Box::new(SlowMockBackend {
                stats: stats_fac.clone(),
                write_delay: Duration::from_millis(5),
                max_frames_per_write: 1024,
            })
        });
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(|_| {});
        let mut engine = AudioEngine::with_backend_factory(factory, on_update);

        engine.open_files(vec![path.clone()]);
        assert!(wait_until(Duration::from_secs(2), || {
            stats.frames_written.load(Ordering::Acquire) >= 1024
        }));

        // Calling play() while already playing must keep playing.
        assert!(engine.play().playing);
        assert!(engine.play().playing);

        // Calling pause() twice must stay paused, never toggling back to play.
        assert!(!engine.pause().playing);
        assert!(!engine.pause().playing);

        // Calling play() twice from paused must resume and stay playing.
        assert!(engine.play().playing);
        assert!(engine.play().playing);

        engine.stop();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn open_tracks_at_shuffle_and_repeat_all_loop_naturally() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_rep_all_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<PathBuf> = (0..3)
            .map(|i| {
                let p = dir.join(format!("t{i}.wav"));
                write_test_wav(&p, 2205, 500);
                p
            })
            .collect();

        // Check open_tracks_at with start_index > 0 + shuffle=true and set_shuffle(false) restore
        {
            let stats = Arc::new(MockStats::default());
            let stats_fac = stats.clone();
            let factory: BackendFactory = Arc::new(move || {
                Box::new(SlowMockBackend {
                    stats: stats_fac.clone(),
                    write_delay: Duration::ZERO,
                    max_frames_per_write: 4096,
                })
            });
            let mut engine = AudioEngine::with_backend_factory(factory, Arc::new(|_| {}));
            assert!(engine.set_shuffle(true));
            engine.open_tracks_at(&paths, 1);
            let (_, cur, up) = engine.queue_paths();
            assert_eq!(cur.as_ref(), Some(&paths[1]));
            assert_eq!(up.len(), 2);
            assert!(!engine.set_shuffle(false));
            let (_, _, up_restored) = engine.queue_paths();
            assert_eq!(up_restored, vec![paths[0].clone(), paths[2].clone()]);
            engine.stop();
        }

        // Check natural EOF RepeatMode::All sequential loop across 3 short WAVs
        {
            let stats = Arc::new(MockStats::default());
            let stats_fac = stats.clone();
            let factory: BackendFactory = Arc::new(move || {
                Box::new(SlowMockBackend {
                    stats: stats_fac.clone(),
                    write_delay: Duration::ZERO,
                    max_frames_per_write: 4096,
                })
            });
            let seen: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
            let seen_cb = seen.clone();
            let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |st| {
                if let Some(t) = st.current_track {
                    let mut guard = seen_cb.lock().unwrap();
                    if guard.last() != Some(&t.path) {
                        guard.push(t.path);
                    }
                }
            });
            let mut engine = AudioEngine::with_backend_factory(factory, on_update);
            engine.set_repeat(RepeatMode::All);
            engine.open_files(paths.clone());

            let ok = wait_until(Duration::from_secs(4), || seen.lock().unwrap().len() >= 4);
            engine.stop();
            let list = seen.lock().unwrap().clone();
            assert!(ok, "expected RepeatMode::All to loop naturally, saw: {list:?}");
            assert_eq!(&list[..4], &[paths[0].clone(), paths[1].clone(), paths[2].clone(), paths[0].clone()]);
        }

        // Check natural EOF RepeatMode::All with shuffle=true loops without immediate repeat
        {
            let stats = Arc::new(MockStats::default());
            let stats_fac = stats.clone();
            let factory: BackendFactory = Arc::new(move || {
                Box::new(SlowMockBackend {
                    stats: stats_fac.clone(),
                    write_delay: Duration::ZERO,
                    max_frames_per_write: 4096,
                })
            });
            let seen: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
            let seen_cb = seen.clone();
            let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |st| {
                if let Some(t) = st.current_track {
                    let mut guard = seen_cb.lock().unwrap();
                    guard.push(t.path);
                }
            });
            let mut engine = AudioEngine::with_backend_factory(factory, on_update);
            engine.set_repeat(RepeatMode::All);
            engine.open_shuffled(&paths, Some(0));

            let ok = wait_until(Duration::from_secs(4), || {
                let g = seen.lock().unwrap();
                let mut dedup = Vec::new();
                for p in g.iter() {
                    if dedup.last() != Some(p) {
                        dedup.push(p.clone());
                    }
                }
                dedup.len() >= 4
            });
            engine.stop();
            assert!(ok, "expected shuffled RepeatMode::All to loop naturally");
        }

        // Check natural EOF RepeatMode::One keeps playing track 0
        {
            let stats = Arc::new(MockStats::default());
            let stats_fac = stats.clone();
            let factory: BackendFactory = Arc::new(move || {
                Box::new(SlowMockBackend {
                    stats: stats_fac.clone(),
                    write_delay: Duration::ZERO,
                    max_frames_per_write: 4096,
                })
            });
            let mut engine = AudioEngine::with_backend_factory(factory, Arc::new(|_| {}));
            engine.set_repeat(RepeatMode::One);
            engine.open_files(paths.clone());

            let ok = wait_until(Duration::from_secs(3), || {
                stats.frames_written.load(Ordering::Acquire) >= 2205 * 2
            });
            let (_, cur, _) = engine.queue_paths();
            engine.stop();
            assert!(ok, "expected RepeatMode::One to keep writing frames past track 0");
            assert_eq!(cur.as_ref(), Some(&paths[0]));
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn append_continuation_survives_failing_backend_open() {
        struct FailingOpenBackend;
        impl OutputBackend for FailingOpenBackend {
            fn name(&self) -> &'static str {
                "Failing"
            }
            fn list_devices(&self) -> retrono_core::CoreResult<Vec<DeviceInfo>> {
                Ok(Vec::new())
            }
            fn open(
                &mut self,
                _format: AudioFormat,
                _config: &OutputConfig,
            ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
                Err(retrono_core::CoreError::Backend("no audio device".into()))
            }
            fn write_i32(&mut self, _samples: &[i32], _channels: usize) -> retrono_core::CoreResult<usize> {
                Ok(0)
            }
            fn pause(&mut self) {}
            fn resume(&mut self) {}
            fn drain(&mut self) {}
            fn close(&mut self) {}
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_fail_open_cont_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let t1 = dir.join("01.wav");
        let t2 = dir.join("02.wav");
        let t3 = dir.join("03.wav");
        write_test_wav(&t1, 4410, 100);
        write_test_wav(&t2, 4410, 200);
        write_test_wav(&t3, 4410, 300);

        for _ in 0..20 {
            let factory: BackendFactory = Arc::new(|| Box::new(FailingOpenBackend));
            let mut engine = AudioEngine::with_backend_factory(factory, Arc::new(|_| {}));
            engine.open_tracks_at(std::slice::from_ref(&t1), 0);
            engine.append_continuation(vec![t2.clone(), t3.clone()]);
            let _ = wait_until(Duration::from_secs(2), || {
                engine.pipeline.as_ref().is_some_and(|p| p.is_finished())
            });
            let (_, cur, up) = engine.queue_paths();
            engine.stop();
            assert_eq!(cur.as_ref(), Some(&t1));
            assert_eq!(up, vec![t2.clone(), t3.clone()]);
        }

        let _ = std::fs::remove_dir_all(dir);
    }
}
