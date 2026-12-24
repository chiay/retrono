use retrono_audio::AudioEngine;
use retrono_core::{CoreCommand, CoreEvent};
use retrono_db::SqliteStore;
use retrono_library::Scanner;
use retrono_metadata::Enricher;
use retrono_transport::TransportManager;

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
}

impl CoreRuntime {
    fn new() -> Self {
        Self {
            audio: AudioEngine::new(),
            _db: SqliteStore::new(),
            _scanner: Scanner::new(),
            _enricher: Enricher::new(),
            _transport: TransportManager::new(),
        }
    }

    fn handle(&mut self, cmd: CoreCommand) -> Option<CoreEvent> {
        match cmd {
            CoreCommand::TogglePlayPause => {
                let playing = self.audio.toggle_play_pause();
                Some(CoreEvent::PlaybackChanged { playing })
            }
            CoreCommand::NextTrack | CoreCommand::PrevTrack => {
                Some(CoreEvent::SignalPathChanged(self.audio.signal_path()))
            }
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
                let mut core = CoreRuntime::new();
                let _ = evt_tx.send(CoreEvent::SignalPathChanged(core.audio.signal_path()));
                while let Ok(cmd) = cmd_rx.recv_async().await {
                    if let Some(evt) = core.handle(cmd) {
                        if evt_tx.send(evt).is_err() {
                            break;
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
    fn toggle_play_pause_emits_playback_event() {
        let handle = start_embedded();

        // Initial idle signal path event
        let first = handle.evt_rx.recv().unwrap();
        assert!(matches!(first, CoreEvent::SignalPathChanged(_)));

        handle.cmd_tx.send(CoreCommand::TogglePlayPause).unwrap();
        assert_eq!(
            handle.evt_rx.recv().unwrap(),
            CoreEvent::PlaybackChanged { playing: true }
        );

        handle.cmd_tx.send(CoreCommand::TogglePlayPause).unwrap();
        assert_eq!(
            handle.evt_rx.recv().unwrap(),
            CoreEvent::PlaybackChanged { playing: false }
        );
    }
}
