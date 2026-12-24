pub mod decoder;
pub mod output;
pub mod pipeline;
pub mod signal_path;

use output::default_backend;
use pipeline::{ActivePipeline, EngineCtrl};
use retrono_core::{
    CoreResult, DeviceInfo, OutputBackend, OutputConfig, PlaybackState,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

pub type BackendFactory = Arc<dyn Fn() -> Box<dyn OutputBackend> + Send + Sync>;

pub struct AudioEngine {
    pipeline: Option<ActivePipeline>,
    history: Vec<PathBuf>,
    queue: VecDeque<PathBuf>,
    config: OutputConfig,
    volume: f32,
    muted: bool,
    backend_factory: BackendFactory,
    on_update: Arc<dyn Fn(PlaybackState) + Send + Sync>,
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
            queue: VecDeque::new(),
            config: OutputConfig::default(),
            volume: 1.0,
            muted: false,
            backend_factory,
            on_update,
        }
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
        self.start_track(first);
    }

    pub fn queue_next(&mut self, path: PathBuf) {
        self.queue.push_back(path.clone());
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::QueueNext(path));
        }
    }

    fn start_track(&mut self, path: PathBuf) {
        if let Some(old) = self.pipeline.take() {
            old.stop();
        }
        self.history.push(path.clone());
        let backend = (self.backend_factory)();
        self.pipeline = Some(ActivePipeline::spawn(
            path,
            self.queue.clone(),
            self.config.clone(),
            backend,
            self.volume,
            self.muted,
            self.on_update.clone(),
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
        (self.on_update)(self.state());
    }

    pub fn seek(&mut self, secs: f64) {
        if let Some(pipeline) = &self.pipeline {
            pipeline.send(EngineCtrl::Seek(secs));
        }
    }

    pub fn next_track(&mut self) {
        if let Some(next) = self.queue.pop_front() {
            self.start_track(next);
        } else {
            self.stop();
        }
    }

    pub fn prev_track(&mut self) {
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
        if let Some(current) = self.history.last().cloned() {
            self.start_track(current);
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
                output_config: self.config.clone(),
                queue_len: self.queue.len(),
                ..Default::default()
            }
        }
    }
}
