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
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub crossfade_secs: f32,
}

pub struct AudioEngine {
    pipeline: Option<ActivePipeline>,
    history: Vec<PathBuf>,
    current_path: Option<PathBuf>,
    queue: VecDeque<PathBuf>,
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
        let mut iter = paths.into_iter();
        let Some(first) = iter.next() else {
            return;
        };
        self.queue.clear();
        self.queue.extend(iter);
        self.unshuffled_queue = None;
        if self.shuffle {
            let orig = self.queue.clone();
            shuffle_deque(&mut self.queue);
            self.unshuffled_queue = Some(orig);
        }
        self.start_track(first);
    }

    pub fn open_slice(&mut self, paths: &[PathBuf]) {
        let Some((first, rest)) = paths.split_first() else {
            return;
        };
        self.queue.clear();
        self.queue.extend(rest.iter().cloned());
        self.unshuffled_queue = None;
        if self.shuffle {
            let orig = self.queue.clone();
            shuffle_deque(&mut self.queue);
            self.unshuffled_queue = Some(orig);
        }
        self.start_track(first.clone());
    }

    pub fn queue_next(&mut self, path: PathBuf) {
        self.queue.push_back(path.clone());
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::QueueNext(path));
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
        for p in paths.into_iter().rev() {
            self.queue.push_front(p);
        }
        self.sync_pipeline_queue();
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
        self.sync_pipeline_queue();
    }

    pub fn toggle_shuffle(&mut self) -> bool {
        self.sync_from_pipeline();
        self.shuffle = !self.shuffle;
        if self.shuffle {
            self.unshuffled_queue = Some(self.queue.clone());
            shuffle_deque(&mut self.queue);
        } else if let Some(orig) = self.unshuffled_queue.take() {
            self.queue = orig;
        }
        self.sync_pipeline_queue();
        self.shuffle
    }

    pub fn cycle_repeat(&mut self) -> RepeatMode {
        self.repeat = self.repeat.next();
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::SetRepeatOne(self.repeat == RepeatMode::One));
        }
        self.repeat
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
            self.repeat == RepeatMode::One,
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
            false,
            self.dsp_handle.clone(),
            self.on_update.clone(),
            None,
            Some(decoder),
            0.0,
            false,
            self.on_error.clone(),
        ));
    }

    pub fn toggle_play_pause(&mut self) -> PlaybackState {
        if let Some(pipeline) = &self.pipeline {
            let snap = pipeline.snapshot();
            if snap.playing {
                pipeline.send(EngineCtrl::Pause);
            } else {
                pipeline.send(EngineCtrl::Resume);
            }
            return pipeline.snapshot();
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
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::Seek(secs));
        }
    }

    pub fn next_track(&mut self) {
        self.sync_from_pipeline();
        if let Some(next) = self.queue.pop_front() {
            self.start_track(next);
        } else if self.repeat == RepeatMode::All && !self.history.is_empty() {
            let mut all = std::mem::take(&mut self.history);
            let first = all.remove(0);
            self.queue.extend(all);
            self.start_track(first);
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

    pub fn set_volume(&mut self, vol: f32) {
        self.volume = vol.clamp(0.0, 1.0);
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::SetVolume(self.volume));
        } else {
            (self.on_update)(self.state());
        }
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::SetMuted(self.muted));
        } else {
            (self.on_update)(self.state());
        }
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
                self.repeat == RepeatMode::One,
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
