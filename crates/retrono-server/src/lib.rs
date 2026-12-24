use retrono_audio::AudioEngine;
use retrono_core::{CoreCommand, CoreEvent, PlaybackState};
use retrono_db::SqliteStore;
use retrono_library::Scanner;
use retrono_metadata::Enricher;
use retrono_transport::TransportManager;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct CoreHandle {
    pub cmd_tx: flume::Sender<CoreCommand>,
    pub evt_rx: flume::Receiver<CoreEvent>,
}

struct CoreRuntime {
    audio: AudioEngine,
    _db: SqliteStore,
    _scanner: Scanner,
    _enricher: Enricher,
    _transport: TransportManager,
    evt_tx: flume::Sender<CoreEvent>,
}

impl CoreRuntime {
    fn new(evt_tx: flume::Sender<CoreEvent>) -> Self {
        let cb_tx = evt_tx.clone();
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |state| {
            let _ = cb_tx.send(CoreEvent::PlaybackUpdated(state));
        });
        Self {
            audio: AudioEngine::new(on_update),
            _db: SqliteStore::new(),
            _scanner: Scanner::new(),
            _enricher: Enricher::new(),
            _transport: TransportManager::new(),
            evt_tx,
        }
    }

    fn emit_devices(&self) {
        match self.audio.list_devices() {
            Ok(devices) => {
                let _ = self.evt_tx.send(CoreEvent::DevicesUpdated(devices));
            }
            Err(err) => {
                let _ = self.evt_tx.send(CoreEvent::Error(err.to_string()));
            }
        }
    }

    fn handle(&mut self, cmd: CoreCommand) {
        match cmd {
            CoreCommand::OpenFiles(paths) => self.audio.open_files(paths),
            CoreCommand::QueueNext(path) => self.audio.queue_next(path),
            CoreCommand::TogglePlayPause => {
                let state = self.audio.toggle_play_pause();
                let _ = self.evt_tx.send(CoreEvent::PlaybackUpdated(state));
            }
            CoreCommand::Stop => self.audio.stop(),
            CoreCommand::Seek(secs) => self.audio.seek(secs),
            CoreCommand::NextTrack => self.audio.next_track(),
            CoreCommand::PrevTrack => self.audio.prev_track(),
            CoreCommand::SetVolume(vol) => self.audio.set_volume(vol),
            CoreCommand::ToggleMute => self.audio.toggle_mute(),
            CoreCommand::SelectDevice(cfg) => self.audio.set_output_config(cfg),
            CoreCommand::RefreshDevices => self.emit_devices(),
        }
    }
}

pub fn start_embedded() -> CoreHandle {
    let (cmd_tx, cmd_rx) = flume::unbounded();
    let (evt_tx, evt_rx) = flume::unbounded();

    // Keep tokio isolated inside backend crates; retrono-ui talks only through flume.
    std::thread::Builder::new()
        .name("retrono-core".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("failed to start core runtime");

            rt.block_on(async move {
                let mut core = CoreRuntime::new(evt_tx.clone());
                core.emit_devices();
                let _ = evt_tx.send(CoreEvent::PlaybackUpdated(core.audio.state()));

                let mut tick = tokio::time::interval(Duration::from_millis(250));
                loop {
                    tokio::select! {
                        cmd = cmd_rx.recv_async() => match cmd {
                            Ok(cmd) => core.handle(cmd),
                            Err(_) => break,
                        },
                        _ = tick.tick() => {
                            let state = core.audio.state();
                            if state.playing {
                                if evt_tx.send(CoreEvent::PlaybackUpdated(state)).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }
            });
        })
        .expect("failed to spawn core thread");

    CoreHandle { cmd_tx, evt_rx }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_emits_initial_state_and_commands_roundtrip() {
        let handle = start_embedded();
        let mut saw_playback = false;
        for _ in 0..4 {
            match handle.evt_rx.recv().unwrap() {
                CoreEvent::PlaybackUpdated(_) => {
                    saw_playback = true;
                    break;
                }
                CoreEvent::DevicesUpdated(_) | CoreEvent::Error(_) => {}
            }
        }
        assert!(saw_playback);

        handle.cmd_tx.send(CoreCommand::SetVolume(0.5)).unwrap();
        loop {
            if let CoreEvent::PlaybackUpdated(state) = handle.evt_rx.recv().unwrap() {
                if (state.volume - 0.5).abs() < 1e-4 {
                    break;
                }
            }
        }
    }
}
