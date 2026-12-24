use retrono_audio::AudioEngine;
use retrono_core::{CoreCommand, CoreEvent, PlaybackState};
use retrono_db::SqliteStore;
use retrono_library::LibraryManager;
use retrono_metadata::Enricher;
use retrono_transport::TransportManager;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone)]
pub struct CoreHandle {
    pub cmd_tx: flume::Sender<CoreCommand>,
    pub evt_rx: flume::Receiver<CoreEvent>,
}

struct CoreRuntime {
    audio: AudioEngine,
    library: LibraryManager,
    scanning: Arc<AtomicBool>,
    _enricher: Enricher,
    _transport: TransportManager,
    evt_tx: flume::Sender<CoreEvent>,
}

impl CoreRuntime {
    fn new(data_dir: PathBuf, evt_tx: flume::Sender<CoreEvent>) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let db = SqliteStore::open(data_dir.join("library.db"))
            .unwrap_or_else(|_| SqliteStore::open_in_memory().expect("sqlite fallback"));
        let mut library = LibraryManager::new(db, data_dir.join("artwork"));

        let watch_db = library.db().clone();
        let watch_tx = evt_tx.clone();
        let _ = library.restart_watcher(Arc::new(move || {
            if let Ok(snap) = watch_db.snapshot() {
                let _ = watch_tx.send(CoreEvent::LibraryUpdated(snap));
            }
        }));

        let cb_tx = evt_tx.clone();
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |state| {
            let _ = cb_tx.send(CoreEvent::PlaybackUpdated(state));
        });

        Self {
            audio: AudioEngine::new(on_update),
            library,
            scanning: Arc::new(AtomicBool::new(false)),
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

    fn emit_library(&self) {
        match self.library.db().snapshot() {
            Ok(snap) => {
                let _ = self.evt_tx.send(CoreEvent::LibraryUpdated(snap));
            }
            Err(err) => {
                let _ = self.evt_tx.send(CoreEvent::Error(err.to_string()));
            }
        }
    }

    fn restart_watcher(&mut self) {
        let watch_db = self.library.db().clone();
        let watch_tx = self.evt_tx.clone();
        let _ = self.library.restart_watcher(Arc::new(move || {
            if let Ok(snap) = watch_db.snapshot() {
                let _ = watch_tx.send(CoreEvent::LibraryUpdated(snap));
            }
        }));
    }

    fn spawn_scan(&self) {
        if self.scanning.swap(true, Ordering::AcqRel) {
            return;
        }
        let db = self.library.db().clone();
        let artwork = self.library.artwork();
        let tx = self.evt_tx.clone();
        let flag = self.scanning.clone();

        let _ = std::thread::Builder::new()
            .name("retrono-scan".into())
            .spawn(move || {
                let _ = tx.send(CoreEvent::ScanProgress {
                    scanning: true,
                    scanned_files: 0,
                });
                let roots = db.list_roots().unwrap_or_default();
                let mut total = 0u64;
                for root in &roots {
                    let res = retrono_library::scanner::scan_root(root, &db, &artwork, &|n| {
                        let _ = tx.send(CoreEvent::ScanProgress {
                            scanning: true,
                            scanned_files: total + n,
                        });
                    });
                    match res {
                        Ok(n) => total += n,
                        Err(e) => {
                            let _ = tx.send(CoreEvent::Error(e.to_string()));
                        }
                    }
                }
                flag.store(false, Ordering::Release);
                let _ = tx.send(CoreEvent::ScanProgress {
                    scanning: false,
                    scanned_files: total,
                });
                if let Ok(snap) = db.snapshot() {
                    let _ = tx.send(CoreEvent::LibraryUpdated(snap));
                }
            });
    }

    fn handle(&mut self, cmd: CoreCommand) {
        match cmd {
            CoreCommand::OpenFiles(paths) => self.audio.open_files(paths),
            CoreCommand::QueueNext(path) => self.audio.queue_next(path),
            CoreCommand::PlayTracks { paths, start_index } => {
                if start_index < paths.len() {
                    self.audio.open_files(paths[start_index..].to_vec());
                }
            }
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
            CoreCommand::AddWatchedFolder(path) => match self.library.db().add_root(path) {
                Ok(_) => {
                    self.restart_watcher();
                    self.emit_library();
                    self.spawn_scan();
                }
                Err(e) => {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                }
            },
            CoreCommand::RemoveWatchedFolder(id) => match self.library.db().remove_root(id) {
                Ok(()) => {
                    self.restart_watcher();
                    self.emit_library();
                }
                Err(e) => {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                }
            },
            CoreCommand::RescanLibrary => self.spawn_scan(),
            CoreCommand::LoadLibrary => self.emit_library(),
            CoreCommand::LoadAlbumDetail {
                album_id,
                version_id,
            } => match self.library.db().album_detail(album_id, version_id) {
                Ok(detail) => {
                    let _ = self.evt_tx.send(CoreEvent::AlbumDetailLoaded(detail));
                }
                Err(e) => {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                }
            },
            CoreCommand::SetPrimaryVersion {
                album_id,
                version_id,
            } => {
                if let Err(e) = self.library.db().set_primary_version(album_id, version_id) {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                    return;
                }
                if let Ok(detail) = self.library.db().album_detail(album_id, Some(version_id)) {
                    let _ = self.evt_tx.send(CoreEvent::AlbumDetailLoaded(detail));
                }
                self.emit_library();
            }
            CoreCommand::LoadArtistDetail(artist_id) => {
                match self.library.db().artist_detail(artist_id) {
                    Ok(detail) => {
                        let _ = self.evt_tx.send(CoreEvent::ArtistDetailLoaded(detail));
                    }
                    Err(e) => {
                        let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                    }
                }
            }
            CoreCommand::LoadFolder(current) => {
                match self.library.db().folder_entries(current.as_deref()) {
                    Ok(entries) => {
                        let _ = self.evt_tx.send(CoreEvent::FolderLoaded { current, entries });
                    }
                    Err(e) => {
                        let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                    }
                }
            }
            CoreCommand::SearchLibrary(query) => match self.library.db().search(&query, 20) {
                Ok(results) => {
                    let _ = self.evt_tx.send(CoreEvent::SearchResultsLoaded(results));
                }
                Err(e) => {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                }
            },
        }
    }
}

pub fn default_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("retrono")
}

pub fn start_embedded() -> CoreHandle {
    start_embedded_in(default_data_dir())
}

pub fn start_embedded_in(data_dir: PathBuf) -> CoreHandle {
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
                let mut core = CoreRuntime::new(data_dir, evt_tx.clone());
                core.emit_devices();
                core.emit_library();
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
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn startup_emits_initial_state_and_commands_roundtrip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_srv_test_{nanos}"));
        let handle = start_embedded_in(dir.clone());
        let mut saw_playback = false;
        let mut saw_library = false;
        for _ in 0..6 {
            match handle.evt_rx.recv().unwrap() {
                CoreEvent::PlaybackUpdated(_) => saw_playback = true,
                CoreEvent::LibraryUpdated(_) => saw_library = true,
                CoreEvent::DevicesUpdated(_) | CoreEvent::Error(_) => {}
                _ => {}
            }
            if saw_playback && saw_library {
                break;
            }
        }
        assert!(saw_playback);
        assert!(saw_library);

        handle.cmd_tx.send(CoreCommand::SetVolume(0.5)).unwrap();
        loop {
            if let CoreEvent::PlaybackUpdated(state) = handle.evt_rx.recv().unwrap() {
                if (state.volume - 0.5).abs() < 1e-4 {
                    break;
                }
            }
        }
        drop(handle);
        let _ = std::fs::remove_dir_all(dir);
    }
}
