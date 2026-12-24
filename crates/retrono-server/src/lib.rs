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
    scan_pending: Arc<AtomicBool>,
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
            scan_pending: Arc::new(AtomicBool::new(false)),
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
            self.scan_pending.store(true, Ordering::Release);
            return;
        }
        let db = self.library.db().clone();
        let artwork = self.library.artwork();
        let tx = self.evt_tx.clone();
        let flag = self.scanning.clone();
        let pending = self.scan_pending.clone();

        let _ = std::thread::Builder::new()
            .name("retrono-scan".into())
            .spawn(move || {
                let mut base_done = 0u64;
                let mut base_total = 0u64;
                loop {
                    pending.store(false, Ordering::Release);
                    let _ = tx.send(CoreEvent::ScanProgress {
                        scanning: true,
                        scanned_files: base_done,
                        total_files: base_total,
                    });
                    let last_emit = std::sync::Mutex::new(std::time::Instant::now());
                    let last_snapshot = std::sync::Mutex::new(
                        std::time::Instant::now() - Duration::from_secs(2),
                    );
                    let roots = db.list_roots().unwrap_or_default();
                    for root in &roots {
                        let total_cell = std::sync::atomic::AtomicU64::new(0);
                        let res = retrono_library::scanner::scan_root(
                            root,
                            &db,
                            &artwork,
                            &|done, total| {
                                total_cell.store(total, Ordering::Relaxed);
                                let should_emit = done == 0
                                    || done == total
                                    || last_emit
                                        .lock()
                                        .map(|mut t| {
                                            if t.elapsed() >= Duration::from_millis(80) {
                                                *t = std::time::Instant::now();
                                                true
                                            } else {
                                                false
                                            }
                                        })
                                        .unwrap_or(true);
                                if should_emit {
                                    let _ = tx.send(CoreEvent::ScanProgress {
                                        scanning: true,
                                        scanned_files: base_done + done,
                                        total_files: base_total + total,
                                    });
                                }
                            },
                            &|| {
                                let should_snap = last_snapshot
                                    .lock()
                                    .map(|mut t| {
                                        if t.elapsed() >= Duration::from_secs(1) {
                                            *t = std::time::Instant::now();
                                            true
                                        } else {
                                            false
                                        }
                                    })
                                    .unwrap_or(false);
                                if should_snap {
                                    if let Ok(snap) = db.snapshot() {
                                        let _ = tx.send(CoreEvent::LibraryUpdated(snap));
                                    }
                                }
                            },
                        );
                        base_total += total_cell.load(Ordering::Relaxed);
                        match res {
                            Ok(n) => base_done += n,
                            Err(e) => {
                                let _ = tx.send(CoreEvent::Error(e.to_string()));
                            }
                        }
                    }
                    if pending.swap(false, Ordering::AcqRel) {
                        continue;
                    }
                    flag.store(false, Ordering::Release);
                    // Re-check after releasing `flag` to avoid missing a concurrent trigger.
                    if pending.swap(false, Ordering::AcqRel)
                        && !flag.swap(true, Ordering::AcqRel)
                    {
                        continue;
                    }
                    break;
                }
                let _ = tx.send(CoreEvent::ScanProgress {
                    scanning: false,
                    scanned_files: base_done,
                    total_files: base_total,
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
            CoreCommand::AddWatchedFolders(paths) => {
                let mut added_any = false;
                for path in paths {
                    match self.library.db().add_root(path) {
                        Ok(_) => added_any = true,
                        Err(e) => {
                            let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                        }
                    }
                }
                if added_any {
                    self.restart_watcher();
                    self.emit_library();
                    self.spawn_scan();
                }
            }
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

    fn write_minimal_wav(path: &std::path::Path) {
        let sample_rate: u32 = 44_100;
        let channels: u16 = 2;
        let bits: u16 = 16;
        let frames: u32 = 441;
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
        buf.resize(44 + data_bytes as usize, 0);
        std::fs::write(path, buf).unwrap();
    }

    #[test]
    fn add_multiple_subfolders_indexes_all_roots() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_multi_root_{nanos}"));
        let data_dir = dir.join("data");
        let sub_a = dir.join("music").join("SubA");
        let sub_b = dir.join("music").join("SubB");
        std::fs::create_dir_all(&sub_a).unwrap();
        std::fs::create_dir_all(&sub_b).unwrap();
        write_minimal_wav(&sub_a.join("track_a.wav"));
        write_minimal_wav(&sub_b.join("track_b.wav"));

        let handle = start_embedded_in(data_dir);
        handle
            .cmd_tx
            .send(CoreCommand::AddWatchedFolders(vec![sub_a, sub_b]))
            .unwrap();

        let mut scan_done = false;
        let mut last_snapshot = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            match handle.evt_rx.recv_timeout(Duration::from_millis(200)) {
                Ok(CoreEvent::ScanProgress { scanning: false, .. }) => {
                    scan_done = true;
                }
                Ok(CoreEvent::LibraryUpdated(snap)) => {
                    last_snapshot = Some(snap);
                    if scan_done {
                        break;
                    }
                }
                Ok(_) => {}
                Err(_) => {
                    if scan_done && last_snapshot.is_some() {
                        break;
                    }
                }
            }
        }

        let snap = last_snapshot.expect("expected LibraryUpdated snapshot");
        assert!(scan_done, "scan did not finish in time");
        assert_eq!(snap.roots.len(), 2);
        assert_eq!(snap.tracks.len(), 2);

        drop(handle);
        let _ = std::fs::remove_dir_all(dir);
    }
}
