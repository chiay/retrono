use retrono_audio::AudioEngine;
use retrono_core::{
    CoreCommand, CoreEvent, DspConfig, DspPreset, GraphStateSnapshot,
    MetadataSettings, OpraProfile, OutputConfig, PlayActionPrefs, PlaybackState, QueueEntry,
    QueueSnapshot, RadioStation, VolumeLevelingConfig, VolumeLevelingMode,
};
use retrono_db::SqliteStore;
use retrono_dsp::opra::{OPRA_DATABASE_URL, builtin_opra_profiles, parse_opra_jsonl, search_opra};
use retrono_library::{LibraryManager, analysis::compute_album_lufs, artwork::ArtworkCache};
use retrono_metadata::{Enricher, radio_browser::builtin_radio_stations};
use retrono_transport::TransportManager;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct ResolvedTrack {
    track_id: Option<i64>,
    title: String,
    artist: Option<String>,
    album: Option<String>,
    artwork_path: Option<PathBuf>,
    lufs: Option<f64>,
    album_lufs: Option<f64>,
    true_peak_db: Option<f64>,
    dynamic_range: Option<f64>,
    waveform: Vec<u8>,
}

#[derive(Clone)]
struct TrackMetaResolver {
    db: SqliteStore,
    artwork: Arc<ArtworkCache>,
    cache: Arc<Mutex<Option<(PathBuf, ResolvedTrack)>>>,
}

impl TrackMetaResolver {
    fn new(db: SqliteStore, artwork: Arc<ArtworkCache>) -> Self {
        Self {
            db,
            artwork,
            cache: Arc::new(Mutex::new(None)),
        }
    }

    fn invalidate(&self, path: &Path) {
        let mut guard = self.cache.lock().unwrap();
        if guard.as_ref().is_some_and(|(p, _)| p == path) {
            *guard = None;
        }
    }

    fn resolve(&self, path: &Path, fallback_title: &str) -> ResolvedTrack {
        if let Some((cached_path, meta)) = self.cache.lock().unwrap().as_ref() {
            if cached_path == path {
                return meta.clone();
            }
        }

        let analysis = self.db.track_analysis_by_path(path).ok().flatten();
        let resolved = match self.db.track_info_by_path(path) {
            Ok(Some(info)) => ResolvedTrack {
                track_id: info.track_id,
                title: info.title,
                artist: Some(info.artist),
                album: Some(info.album),
                artwork_path: info.artwork_path,
                lufs: analysis.as_ref().map(|a| a.lufs_integrated),
                album_lufs: analysis.as_ref().and_then(|a| a.album_lufs),
                true_peak_db: analysis.as_ref().map(|a| a.true_peak_db),
                dynamic_range: analysis.as_ref().map(|a| a.dynamic_range),
                waveform: analysis.map(|a| a.waveform).unwrap_or_default(),
            },
            _ => match retrono_library::scanner::scan_single_file(0, path, &self.artwork) {
                Some(scanned) => ResolvedTrack {
                    track_id: None,
                    title: scanned.title,
                    artist: Some(scanned.artist),
                    album: Some(scanned.album),
                    artwork_path: scanned.artwork_sm,
                    lufs: analysis.as_ref().map(|a| a.lufs_integrated),
                    album_lufs: analysis.as_ref().and_then(|a| a.album_lufs),
                    true_peak_db: analysis.as_ref().map(|a| a.true_peak_db),
                    dynamic_range: analysis.as_ref().map(|a| a.dynamic_range),
                    waveform: analysis.map(|a| a.waveform).unwrap_or_default(),
                },
                None => ResolvedTrack {
                    track_id: None,
                    title: fallback_title.to_string(),
                    artist: None,
                    album: None,
                    artwork_path: None,
                    lufs: None,
                    album_lufs: None,
                    true_peak_db: None,
                    dynamic_range: None,
                    waveform: Vec::new(),
                },
            },
        };

        *self.cache.lock().unwrap() = Some((path.to_path_buf(), resolved.clone()));
        resolved
    }

    fn enrich(&self, state: &mut PlaybackState) {
        let Some(track) = state.current_track.as_mut() else {
            return;
        };
        let resolved = self.resolve(&track.path, &track.title);
        track.track_id = resolved.track_id;
        track.title = resolved.title;
        track.artist = resolved.artist;
        track.album = resolved.album;
        track.artwork_path = resolved.artwork_path;
        track.lufs = resolved.lufs;
        track.true_peak_db = resolved.true_peak_db;
        track.dynamic_range = resolved.dynamic_range;
        track.waveform = resolved.waveform;
    }
}

fn compute_leveling_gain(meta: &ResolvedTrack, cfg: &VolumeLevelingConfig) -> f32 {
    if cfg.mode == VolumeLevelingMode::Off {
        return 0.0;
    }
    let active_lufs = match cfg.mode {
        VolumeLevelingMode::Off => return 0.0,
        VolumeLevelingMode::Track => meta.lufs,
        VolumeLevelingMode::Album => meta.album_lufs.or(meta.lufs),
        VolumeLevelingMode::Auto => meta.album_lufs.or(meta.lufs),
    };
    let Some(lufs) = active_lufs else {
        return 0.0;
    };
    if lufs <= -69.0 || !lufs.is_finite() {
        return 0.0;
    }
    let mut gain = cfg.target_lufs - lufs as f32;
    if let Some(tp) = meta.true_peak_db {
        let max_safe = (-tp as f32) - 0.5;
        if gain > max_safe {
            gain = max_safe;
        }
    }
    gain.clamp(-24.0, 12.0)
}

#[derive(Clone)]
pub struct CoreHandle {
    pub cmd_tx: flume::Sender<CoreCommand>,
    pub evt_rx: flume::Receiver<CoreEvent>,
}

struct CoreRuntime {
    data_dir: PathBuf,
    audio: AudioEngine,
    library: LibraryManager,
    meta_resolver: TrackMetaResolver,
    active_profile_id: i64,
    play_actions: PlayActionPrefs,
    volume_leveling: VolumeLevelingConfig,
    dsp_config: DspConfig,
    dsp_presets: Vec<DspPreset>,
    opra_catalog: Arc<Mutex<Vec<OpraProfile>>>,
    opra_syncing: Arc<AtomicBool>,
    sleep_timer_end: Option<Instant>,
    scanning: Arc<AtomicBool>,
    scan_pending: Arc<AtomicBool>,
    analyzing: Arc<AtomicBool>,
    last_logged_path: Arc<Mutex<Option<PathBuf>>>,
    local_radio_enabled: bool,
    metadata_settings: MetadataSettings,
    enricher: Enricher,
    _transport: TransportManager,
    evt_tx: flume::Sender<CoreEvent>,
}

impl CoreRuntime {
    fn new(
        data_dir: PathBuf,
        evt_tx: flume::Sender<CoreEvent>,
        playback_tx: flume::Sender<PlaybackState>,
    ) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let db = SqliteStore::open(data_dir.join("library.db"))
            .unwrap_or_else(|_| SqliteStore::open_in_memory().expect("sqlite fallback"));
        let mut library = LibraryManager::new(db, data_dir.join("artwork"));
        let meta_resolver = TrackMetaResolver::new(library.db().clone(), library.artwork());

        let active_profile_id = library
            .db()
            .get_pref("active_profile_id")
            .ok()
            .flatten()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(1);
        let play_actions = PlayActionPrefs::default();
        let volume_leveling = library
            .db()
            .get_pref("volume_leveling_mode")
            .ok()
            .flatten()
            .map(|s| match s.as_str() {
                "track" => VolumeLevelingMode::Track,
                "album" => VolumeLevelingMode::Album,
                "auto" => VolumeLevelingMode::Auto,
                _ => VolumeLevelingMode::Off,
            })
            .map(|mode| VolumeLevelingConfig {
                mode,
                ..Default::default()
            })
            .unwrap_or_default();
        let crossfade_secs = library
            .db()
            .get_pref("crossfade_secs")
            .ok()
            .flatten()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.0);
        let dsp_config: DspConfig = library
            .db()
            .get_pref("dsp_config_json")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let dsp_presets: Vec<DspPreset> = library
            .db()
            .get_pref("dsp_presets_json")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let saved_output_cfg: Option<OutputConfig> = library
            .db()
            .get_pref("output_config_json")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok());
        let opra_cache_path = data_dir.join("opra_database_v1.jsonl");
        let initial_opra = std::fs::read_to_string(&opra_cache_path)
            .ok()
            .map(|txt| parse_opra_jsonl(&txt))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(builtin_opra_profiles);
        let metadata_settings: MetadataSettings = library
            .db()
            .get_pref("metadata_settings_json")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let local_radio_enabled = library
            .db()
            .get_pref("local_radio_enabled")
            .ok()
            .flatten()
            .is_some_and(|s| s == "1" || s == "true");
        if library.db().list_radio_stations().unwrap_or_default().is_empty() {
            for st in builtin_radio_stations() {
                let _ = library.db().upsert_radio_station(st);
            }
        }
        let enricher = Enricher::with_db(library.db().clone(), metadata_settings.clone());

        let watch_db = library.db().clone();
        let watch_tx = evt_tx.clone();
        let _ = library.restart_watcher(Arc::new(move || {
            if let Ok(snap) = watch_db.snapshot() {
                let _ = watch_tx.send(CoreEvent::LibraryUpdated(snap));
            }
        }));

        let cb_tx = playback_tx;
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |state| {
            // Never touch SQLite, lofty, or image files on the audio thread.
            let _ = cb_tx.try_send(state);
        });

        let mut audio = AudioEngine::new(on_update);
        audio.set_crossfade_secs(crossfade_secs);
        audio.set_dsp_config(dsp_config.clone());
        if let Some(cfg) = saved_output_cfg {
            audio.set_output_config(cfg);
        }

        Self {
            data_dir,
            audio,
            library,
            meta_resolver,
            active_profile_id,
            play_actions,
            volume_leveling,
            dsp_config,
            dsp_presets,
            opra_catalog: Arc::new(Mutex::new(initial_opra)),
            opra_syncing: Arc::new(AtomicBool::new(false)),
            sleep_timer_end: None,
            scanning: Arc::new(AtomicBool::new(false)),
            scan_pending: Arc::new(AtomicBool::new(false)),
            analyzing: Arc::new(AtomicBool::new(false)),
            last_logged_path: Arc::new(Mutex::new(None)),
            local_radio_enabled,
            metadata_settings,
            enricher,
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

    fn entry_for_path(&self, path: &Path) -> QueueEntry {
        if let Ok(Some(entry)) = self.library.db().track_info_by_path(path) {
            return entry;
        }
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown Track")
            .to_string();
        QueueEntry {
            path: path.to_path_buf(),
            track_id: None,
            title,
            artist: String::new(),
            album: String::new(),
            artwork_path: None,
            duration_secs: 0.0,
            format_badge: String::new(),
        }
    }

    fn emit_queue(&self) {
        let (past, current, upcoming) = self.audio.queue_paths();
        let sleep_rem = self
            .sleep_timer_end
            .and_then(|end| end.checked_duration_since(Instant::now()))
            .map(|d| d.as_secs());
        let snap = QueueSnapshot {
            history: past.iter().rev().take(15).rev().map(|p| self.entry_for_path(p)).collect(),
            current: current.as_deref().map(|p| self.entry_for_path(p)),
            upcoming: upcoming.iter().map(|p| self.entry_for_path(p)).collect(),
            shuffle: self.audio.shuffle(),
            repeat: self.audio.repeat(),
            sleep_timer_remaining_secs: sleep_rem,
            crossfade_secs: self.audio.crossfade_secs(),
            volume_leveling: self.volume_leveling.clone(),
        };
        let _ = self.evt_tx.send(CoreEvent::QueueUpdated(snap));
    }

    fn emit_user_state(&self) {
        if let Ok(us) = self
            .library
            .db()
            .user_state_snapshot(self.active_profile_id, self.play_actions)
        {
            let _ = self.evt_tx.send(CoreEvent::UserStateUpdated(us));
        }
    }

    fn emit_dsp(&self) {
        let _ = self.evt_tx.send(CoreEvent::DspConfigUpdated {
            config: self.dsp_config.clone(),
            presets: self.dsp_presets.clone(),
        });
    }

    fn emit_opra(&self, query: &str) {
        let cat = self.opra_catalog.lock().unwrap();
        let _ = self.evt_tx.send(CoreEvent::OpraCatalogUpdated {
            syncing: self.opra_syncing.load(Ordering::Relaxed),
            total: cat.len(),
            results: search_opra(&cat, query, 40),
        });
    }

    fn persist_dsp(&self) {
        if let Ok(json) = serde_json::to_string(&self.dsp_config) {
            let _ = self.library.db().set_pref("dsp_config_json".into(), json);
        }
    }

    fn persist_presets(&self) {
        if let Ok(json) = serde_json::to_string(&self.dsp_presets) {
            let _ = self.library.db().set_pref("dsp_presets_json".into(), json);
        }
    }

    fn spawn_opra_sync(&self) {
        if self.opra_syncing.swap(true, Ordering::AcqRel) {
            return;
        }
        let cache_path = self.data_dir.join("opra_database_v1.jsonl");
        let cat_arc = self.opra_catalog.clone();
        let syncing = self.opra_syncing.clone();
        let tx = self.evt_tx.clone();
        {
            let cat = cat_arc.lock().unwrap();
            let _ = tx.send(CoreEvent::OpraCatalogUpdated {
                syncing: true,
                total: cat.len(),
                results: search_opra(&cat, "", 40),
            });
        }

        tokio::spawn(async move {
            let res = async {
                let client = reqwest::Client::builder()
                    .user_agent("retrono/0.1")
                    .timeout(Duration::from_secs(30))
                    .build()?;
                let body = client.get(OPRA_DATABASE_URL).send().await?.error_for_status()?.text().await?;
                Ok::<String, reqwest::Error>(body)
            }
            .await;

            match res {
                Ok(text) => {
                    let parsed = parse_opra_jsonl(&text);
                    if !parsed.is_empty() {
                        let tmp = cache_path.with_extension("jsonl.tmp");
                        if std::fs::write(&tmp, text.as_bytes()).is_ok() {
                            let _ = std::fs::rename(&tmp, &cache_path);
                        }
                        *cat_arc.lock().unwrap() = parsed;
                    }
                }
                Err(err) => {
                    let _ = tx.send(CoreEvent::Error(format!("OPRA sync failed: {err}")));
                }
            }
            syncing.store(false, Ordering::Release);
            let cat = cat_arc.lock().unwrap();
            let _ = tx.send(CoreEvent::OpraCatalogUpdated {
                syncing: false,
                total: cat.len(),
                results: search_opra(&cat, "", 40),
            });
        });
    }

    fn on_track_active(&mut self, state: &PlaybackState) {
        let Some(track) = state.current_track.as_ref() else {
            return;
        };
        let path = track.path.clone();
        let is_new = {
            let mut last = self.last_logged_path.lock().unwrap();
            if last.as_ref() == Some(&path) {
                false
            } else {
                *last = Some(path.clone());
                true
            }
        };
        if !is_new {
            return;
        }

        let resolved = self.meta_resolver.resolve(&path, &track.title);
        let gain = compute_leveling_gain(&resolved, &self.volume_leveling);
        self.audio.set_leveling_gain_db(gain);

        let _ = self.library.db().record_play(
            self.active_profile_id,
            resolved.track_id,
            path.clone(),
            resolved.title.clone(),
            resolved.artist.clone().unwrap_or_default(),
            resolved.album.clone().unwrap_or_default(),
            resolved.artwork_path.clone(),
            state.duration_secs,
        );
        self.emit_user_state();
        self.emit_queue();

        if resolved.waveform.is_empty() {
            if let Some(tid) = resolved.track_id {
                self.spawn_single_analysis(tid, path.clone());
            }
        }

        // Auto-queue similar local tracks when Local Radio is enabled and upcoming queue is empty.
        if self.local_radio_enabled {
            if let (Some(tid), (_, _, upcoming)) = (resolved.track_id, self.audio.queue_paths()) {
                if upcoming.is_empty() {
                    let mut exclude = HashSet::new();
                    exclude.insert(tid);
                    if let Ok(recs) = self.library.db().hybrid_local_radio(tid, &exclude, 5) {
                        let paths: Vec<PathBuf> = recs.into_iter().map(|t| t.path).collect();
                        if !paths.is_empty() {
                            self.audio.add_to_queue(paths);
                            self.emit_queue();
                        }
                    }
                }
            }
        }

        self.spawn_track_enrichment(
            resolved.track_id,
            None,
            path,
            resolved.artist.unwrap_or_default(),
            resolved.title,
            state.duration_secs,
        );
    }

    fn emit_graph_state(&self) {
        let db = self.library.db();
        let snap = GraphStateSnapshot {
            composers: db.list_composers().unwrap_or_default(),
            works: db.list_works().unwrap_or_default(),
            tags: db.list_tags().unwrap_or_default(),
            bookmarks: db.list_bookmarks().unwrap_or_default(),
            smart_playlists: db
                .list_smart_playlists(self.active_profile_id)
                .unwrap_or_default(),
            radio_stations: db.list_radio_stations().unwrap_or_default(),
            daily_mixes: db.generate_daily_mixes(4).unwrap_or_default(),
            facets: db.focus_facets_summary().unwrap_or_default(),
            local_radio_enabled: self.local_radio_enabled,
            metadata_settings: self.metadata_settings.clone(),
        };
        let _ = self.evt_tx.send(CoreEvent::GraphStateUpdated(snap));
    }

    fn spawn_track_enrichment(
        &self,
        track_id: Option<i64>,
        artist_id: Option<i64>,
        track_path: PathBuf,
        artist: String,
        title: String,
        duration_secs: f64,
    ) {
        let enricher = self.enricher.clone();
        let tx = self.evt_tx.clone();
        tokio::spawn(async move {
            let res = enricher
                .enrich_track(track_id, artist_id, track_path, &artist, &title, duration_secs)
                .await;
            let _ = tx.send(CoreEvent::NowPlayingEnriched(res));
        });
    }

    fn spawn_single_analysis(&self, track_id: i64, path: PathBuf) {
        let db = self.library.db().clone();
        let resolver = self.meta_resolver.clone();
        let tx = self.evt_tx.clone();
        let _ = std::thread::Builder::new()
            .name("retrono-analyze-one".into())
            .spawn(move || {
                if let Ok(a) = retrono_library::analysis::analyze_file(track_id, &path) {
                    let _ = db.save_analysis(a);
                    resolver.invalidate(&path);
                    let _ = tx.send(CoreEvent::AnalysisProgress {
                        analyzing: false,
                        analyzed: 1,
                        total: 1,
                    });
                }
            });
    }

    fn spawn_analysis(&self) {
        if self.analyzing.swap(true, Ordering::AcqRel) {
            return;
        }
        let db = self.library.db().clone();
        let resolver = self.meta_resolver.clone();
        let tx = self.evt_tx.clone();
        let flag = self.analyzing.clone();

        let _ = std::thread::Builder::new()
            .name("retrono-analyze".into())
            .spawn(move || {
                let pending = db.list_unanalyzed_tracks(500).unwrap_or_default();
                let total = pending.len() as u64;
                if total == 0 {
                    flag.store(false, Ordering::Release);
                    let _ = tx.send(CoreEvent::AnalysisProgress {
                        analyzing: false,
                        analyzed: 0,
                        total: 0,
                    });
                    return;
                }
                let _ = tx.send(CoreEvent::AnalysisProgress {
                    analyzing: true,
                    analyzed: 0,
                    total,
                });

                let mut touched_albums = HashSet::new();
                let mut done = 0u64;
                for (track_id, album_id, path) in pending {
                    if let Ok(a) = retrono_library::analysis::analyze_file(track_id, &path) {
                        if db.save_analysis(a).is_ok() {
                            resolver.invalidate(&path);
                            touched_albums.insert(album_id);
                        }
                    }
                    done += 1;
                    if done % 4 == 0 || done == total {
                        let _ = tx.send(CoreEvent::AnalysisProgress {
                            analyzing: true,
                            analyzed: done,
                            total,
                        });
                    }
                }

                for album_id in touched_albums {
                    if let Ok(values) = db.album_track_lufs(album_id) {
                        if let Some(album_lufs) = compute_album_lufs(&values) {
                            let _ = db.update_album_lufs(album_id, album_lufs);
                        }
                    }
                }

                flag.store(false, Ordering::Release);
                let _ = tx.send(CoreEvent::AnalysisProgress {
                    analyzing: false,
                    analyzed: done,
                    total,
                });
            });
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
        let analyzing = self.analyzing.clone();
        let resolver = self.meta_resolver.clone();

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
                    let last_emit = Mutex::new(Instant::now());
                    let last_snapshot = Mutex::new(Instant::now() - Duration::from_secs(2));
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
                                                *t = Instant::now();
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
                                        if t.elapsed() >= Duration::from_secs(3) {
                                            *t = Instant::now();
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
                    if pending.swap(false, Ordering::AcqRel) && !flag.swap(true, Ordering::AcqRel) {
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

                // Trigger background loudness/waveform analysis after scanning completes.
                if !analyzing.swap(true, Ordering::AcqRel) {
                    let items = db.list_unanalyzed_tracks(500).unwrap_or_default();
                    let total = items.len() as u64;
                    if total > 0 {
                        let _ = tx.send(CoreEvent::AnalysisProgress {
                            analyzing: true,
                            analyzed: 0,
                            total,
                        });
                        let mut touched = HashSet::new();
                        let mut done = 0u64;
                        for (tid, aid, p) in items {
                            if let Ok(a) = retrono_library::analysis::analyze_file(tid, &p) {
                                if db.save_analysis(a).is_ok() {
                                    resolver.invalidate(&p);
                                    touched.insert(aid);
                                }
                            }
                            done += 1;
                            if done % 4 == 0 || done == total {
                                let _ = tx.send(CoreEvent::AnalysisProgress {
                                    analyzing: true,
                                    analyzed: done,
                                    total,
                                });
                            }
                        }
                        for aid in touched {
                            if let Ok(vals) = db.album_track_lufs(aid) {
                                if let Some(al) = compute_album_lufs(&vals) {
                                    let _ = db.update_album_lufs(aid, al);
                                }
                            }
                        }
                        let _ = tx.send(CoreEvent::AnalysisProgress {
                            analyzing: false,
                            analyzed: done,
                            total,
                        });
                    }
                    analyzing.store(false, Ordering::Release);
                }
            });
    }

    fn apply_current_leveling(&mut self) {
        let state = self.audio.state();
        if let Some(track) = state.current_track.as_ref() {
            let resolved = self.meta_resolver.resolve(&track.path, &track.title);
            let gain = compute_leveling_gain(&resolved, &self.volume_leveling);
            self.audio.set_leveling_gain_db(gain);
        }
    }

    fn handle(&mut self, cmd: CoreCommand) {
        match cmd {
            CoreCommand::OpenFiles(paths) => {
                self.audio.open_files(paths);
                self.emit_queue();
            }
            CoreCommand::QueueNext(path) => {
                self.audio.queue_next(path);
                self.emit_queue();
            }
            CoreCommand::PlayTracks { paths, start_index } => {
                if start_index == 0 && !paths.is_empty() {
                    self.audio.open_files(paths);
                    self.emit_queue();
                } else if start_index < paths.len() {
                    self.audio.open_files(paths[start_index..].to_vec());
                    self.emit_queue();
                }
            }
            CoreCommand::QueuePlayNext(paths) => {
                self.audio.play_next(paths);
                self.emit_queue();
            }
            CoreCommand::QueueAddEnd(paths) => {
                self.audio.add_to_queue(paths);
                self.emit_queue();
            }
            CoreCommand::QueueJumpTo(idx) => {
                self.audio.jump_to(idx);
                self.emit_queue();
            }
            CoreCommand::QueueRemove(idx) => {
                self.audio.remove_upcoming(idx);
                self.emit_queue();
            }
            CoreCommand::QueueMove { from, to } => {
                self.audio.move_upcoming(from, to);
                self.emit_queue();
            }
            CoreCommand::QueueClear => {
                self.audio.clear_upcoming();
                self.emit_queue();
            }
            CoreCommand::ToggleShuffle => {
                self.audio.toggle_shuffle();
                self.emit_queue();
            }
            CoreCommand::CycleRepeat => {
                self.audio.cycle_repeat();
                self.emit_queue();
            }
            CoreCommand::SaveQueueAsPlaylist(name) => {
                let (_, cur, up) = self.audio.queue_paths();
                let mut paths = Vec::new();
                if let Some(c) = cur {
                    paths.push(c);
                }
                paths.extend(up);
                let items: Vec<(Option<i64>, PathBuf)> = paths
                    .into_iter()
                    .map(|p| {
                        let tid = self
                            .library
                            .db()
                            .track_info_by_path(&p)
                            .ok()
                            .flatten()
                            .and_then(|e| e.track_id);
                        (tid, p)
                    })
                    .collect();
                if let Err(e) = self
                    .library
                    .db()
                    .create_playlist(self.active_profile_id, name, items)
                {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                } else {
                    self.emit_user_state();
                }
            }
            CoreCommand::PlayPlaylist(id) => {
                if let Ok(paths) = self.library.db().playlist_paths(id) {
                    if !paths.is_empty() {
                        self.audio.open_files(paths);
                        self.emit_queue();
                    }
                }
            }
            CoreCommand::SetCrossfadeSecs(secs) => {
                self.audio.set_crossfade_secs(secs);
                let _ = self
                    .library
                    .db()
                    .set_pref("crossfade_secs".into(), format!("{secs:.2}"));
                self.emit_queue();
            }
            CoreCommand::SetVolumeLeveling(cfg) => {
                let mode_str = match cfg.mode {
                    VolumeLevelingMode::Off => "off",
                    VolumeLevelingMode::Track => "track",
                    VolumeLevelingMode::Album => "album",
                    VolumeLevelingMode::Auto => "auto",
                };
                self.volume_leveling = cfg;
                let _ = self
                    .library
                    .db()
                    .set_pref("volume_leveling_mode".into(), mode_str.into());
                self.apply_current_leveling();
                self.emit_queue();
            }
            CoreCommand::SetSleepTimer(mins) => {
                self.sleep_timer_end = mins.map(|m| Instant::now() + Duration::from_secs(m * 60));
                self.emit_queue();
            }
            CoreCommand::AnalyzeLibrary => self.spawn_analysis(),
            CoreCommand::AnalyzeTrack(path) => {
                if let Ok(Some(entry)) = self.library.db().track_info_by_path(&path) {
                    if let Some(tid) = entry.track_id {
                        self.spawn_single_analysis(tid, path);
                    }
                }
            }
            CoreCommand::CreateProfile(name) => match self.library.db().create_profile(name) {
                Ok(prof) => {
                    self.active_profile_id = prof.id;
                    let _ = self
                        .library
                        .db()
                        .set_pref("active_profile_id".into(), prof.id.to_string());
                    self.emit_user_state();
                }
                Err(e) => {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                }
            },
            CoreCommand::SwitchProfile(id) => {
                self.active_profile_id = id;
                let _ = self
                    .library
                    .db()
                    .set_pref("active_profile_id".into(), id.to_string());
                self.emit_user_state();
            }
            CoreCommand::AddListenLater {
                entity_type,
                entity_id,
            } => {
                if let Err(e) =
                    self.library
                        .db()
                        .add_listen_later(self.active_profile_id, entity_type, entity_id)
                {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                } else {
                    self.emit_user_state();
                }
            }
            CoreCommand::RemoveListenLater(id) => {
                let _ = self.library.db().remove_listen_later(id);
                self.emit_user_state();
            }
            CoreCommand::ClearHistory => {
                let _ = self.library.db().clear_history(self.active_profile_id);
                self.emit_user_state();
            }
            CoreCommand::SetPlayActions(prefs) => {
                self.play_actions = prefs;
                self.emit_user_state();
            }
            CoreCommand::TogglePlayPause => {
                let mut state = self.audio.toggle_play_pause();
                self.meta_resolver.enrich(&mut state);
                let _ = self.evt_tx.send(CoreEvent::PlaybackUpdated(state));
            }
            CoreCommand::Stop => {
                self.audio.stop();
                self.emit_queue();
            }
            CoreCommand::Seek(secs) => self.audio.seek(secs),
            CoreCommand::NextTrack => {
                self.audio.next_track();
                self.emit_queue();
            }
            CoreCommand::PrevTrack => {
                self.audio.prev_track();
                self.emit_queue();
            }
            CoreCommand::SetVolume(vol) => self.audio.set_volume(vol),
            CoreCommand::ToggleMute => self.audio.toggle_mute(),
            CoreCommand::SelectDevice(cfg) => {
                if let Ok(json) = serde_json::to_string(&cfg) {
                    let _ = self.library.db().set_pref("output_config_json".into(), json);
                }
                self.audio.set_output_config(cfg);
            }
            CoreCommand::SetDspConfig(cfg) => {
                self.dsp_config = cfg.clone();
                self.audio.set_dsp_config(cfg);
                self.persist_dsp();
                self.emit_dsp();
            }
            CoreCommand::SaveDspPreset { name, config } => {
                let id = name
                    .trim()
                    .to_ascii_lowercase()
                    .replace(' ', "-");
                if let Some(existing) = self.dsp_presets.iter_mut().find(|p| p.id == id) {
                    existing.name = name;
                    existing.config = config;
                } else {
                    self.dsp_presets.push(DspPreset { id, name, config });
                }
                self.persist_presets();
                self.emit_dsp();
            }
            CoreCommand::DeleteDspPreset(id) => {
                self.dsp_presets.retain(|p| p.id != id);
                self.persist_presets();
                self.emit_dsp();
            }
            CoreCommand::SyncOpraCatalog => self.spawn_opra_sync(),
            CoreCommand::SearchOpra(q) => self.emit_opra(&q),
            CoreCommand::ApplyOpraProfile(id) => {
                let found = self
                    .opra_catalog
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|p| p.id == id)
                    .cloned();
                if let Some(prof) = found {
                    self.dsp_config.enabled = true;
                    self.dsp_config.opra_eq.enabled = true;
                    self.dsp_config.opra_eq.selected_profile_id = Some(prof.id.clone());
                    self.dsp_config.opra_eq.profile_name = Some(prof.display_name());
                    self.dsp_config.opra_eq.gain_db = prof.gain_db;
                    self.dsp_config.opra_eq.bands = prof.bands;
                    self.audio.set_dsp_config(self.dsp_config.clone());
                    self.persist_dsp();
                    self.emit_dsp();
                }
            }
            CoreCommand::OpenAsioControlPanel(dev_id) => {
                if let Err(e) = self.audio.open_control_panel(dev_id.as_deref()) {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                }
            }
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
            CoreCommand::ApplyFocus(query) => match self.library.db().execute_focus(&query, 500) {
                Ok(res) => {
                    let _ = self.evt_tx.send(CoreEvent::FocusResultsLoaded(res));
                }
                Err(e) => {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                }
            },
            CoreCommand::SaveBookmark { name, route, focus } => {
                if let Err(e) = self.library.db().save_bookmark(name, route, focus) {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                } else {
                    self.emit_graph_state();
                }
            }
            CoreCommand::DeleteBookmark(id) => {
                let _ = self.library.db().delete_bookmark(id);
                self.emit_graph_state();
            }
            CoreCommand::CreateTag(name) => {
                if let Err(e) = self.library.db().create_tag(name) {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                } else {
                    self.emit_graph_state();
                }
            }
            CoreCommand::DeleteTag(id) => {
                let _ = self.library.db().delete_tag(id);
                self.emit_graph_state();
            }
            CoreCommand::ToggleEntityTag {
                entity_type,
                entity_id,
                tag_id,
            } => {
                let _ = self
                    .library
                    .db()
                    .toggle_entity_tag(entity_type.clone(), entity_id, tag_id);
                if entity_type == "album" {
                    if let Ok(detail) = self.library.db().album_detail(entity_id, None) {
                        let _ = self.evt_tx.send(CoreEvent::AlbumDetailLoaded(detail));
                    }
                }
                self.emit_graph_state();
            }
            CoreCommand::LoadTagItems(tag_id) => {
                if let Ok((albums, tracks)) = self.library.db().tag_items(tag_id) {
                    let _ = self.evt_tx.send(CoreEvent::TagItemsLoaded {
                        tag_id,
                        albums,
                        tracks,
                    });
                }
            }
            CoreCommand::SaveSmartPlaylist { name, focus } => {
                if let Err(e) =
                    self.library
                        .db()
                        .save_smart_playlist(self.active_profile_id, name, focus)
                {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                } else {
                    self.emit_graph_state();
                }
            }
            CoreCommand::DeleteSmartPlaylist(id) => {
                let _ = self.library.db().delete_smart_playlist(id);
                self.emit_graph_state();
            }
            CoreCommand::PlaySmartPlaylist(id) => {
                if let Ok(paths) = self.library.db().smart_playlist_paths(id) {
                    if !paths.is_empty() {
                        self.audio.open_files(paths);
                        self.emit_queue();
                    }
                }
            }
            CoreCommand::LoadWorkDetail(work_id) => {
                match self.library.db().work_detail(work_id) {
                    Ok(detail) => {
                        let _ = self.evt_tx.send(CoreEvent::WorkDetailLoaded(detail));
                    }
                    Err(e) => {
                        let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                    }
                }
            }
            CoreCommand::AssignTrackWork {
                track_id,
                work_title,
                composer_name,
                catalog_no,
                movement_no,
                movement_title,
            } => {
                match self.library.db().assign_track_work(
                    track_id,
                    work_title,
                    composer_name,
                    catalog_no,
                    movement_no,
                    movement_title,
                ) {
                    Ok(work_id) => {
                        if let Ok(detail) = self.library.db().work_detail(work_id) {
                            let _ = self.evt_tx.send(CoreEvent::WorkDetailLoaded(detail));
                        }
                        self.emit_graph_state();
                    }
                    Err(e) => {
                        let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                    }
                }
            }
            CoreCommand::ToggleTrackFavorite(track_id) => {
                let _ = self.library.db().toggle_track_favorite(track_id);
                self.emit_library();
            }
            CoreCommand::SearchRadio(query) => {
                let enricher = self.enricher.clone();
                let tx = self.evt_tx.clone();
                tokio::spawn(async move {
                    let stations = enricher.search_radio(&query).await;
                    let _ = tx.send(CoreEvent::RadioDirectoryLoaded(stations));
                });
            }
            CoreCommand::AddCustomRadio { name, stream_url } => {
                let st = RadioStation {
                    id: 0,
                    name,
                    stream_url,
                    country: String::new(),
                    codec: "STREAM".into(),
                    bitrate: 0,
                    tags: "custom".into(),
                    is_favorite: true,
                };
                let _ = self.library.db().upsert_radio_station(st);
                self.emit_graph_state();
            }
            CoreCommand::ToggleRadioFavorite(id) => {
                let _ = self.library.db().toggle_radio_favorite(id);
                self.emit_graph_state();
            }
            CoreCommand::ToggleLocalRadio => {
                self.local_radio_enabled = !self.local_radio_enabled;
                let _ = self.library.db().set_pref(
                    "local_radio_enabled".into(),
                    if self.local_radio_enabled { "1" } else { "0" }.into(),
                );
                self.emit_graph_state();
            }
            CoreCommand::StartLocalRadioFromTrack(track_id) => {
                let mut ex = HashSet::new();
                ex.insert(track_id);
                if let Ok(recs) = self.library.db().hybrid_local_radio(track_id, &ex, 15) {
                    let paths: Vec<PathBuf> = recs.into_iter().map(|t| t.path).collect();
                    if !paths.is_empty() {
                        self.audio.open_files(paths);
                        self.emit_queue();
                    }
                }
            }
            CoreCommand::PlayDailyMix(mix_id) => {
                if let Ok(mixes) = self.library.db().generate_daily_mixes(6) {
                    if let Some(mix) = mixes.into_iter().find(|m| m.id == mix_id) {
                        let paths: Vec<PathBuf> = mix.tracks.into_iter().map(|t| t.path).collect();
                        if !paths.is_empty() {
                            self.audio.open_files(paths);
                            self.emit_queue();
                        }
                    }
                }
            }
            CoreCommand::SetMetadataSettings(settings) => {
                if let Ok(json) = serde_json::to_string(&settings) {
                    let _ = self
                        .library
                        .db()
                        .set_pref("metadata_settings_json".into(), json);
                }
                self.enricher.set_settings(settings.clone());
                self.metadata_settings = settings;
                self.emit_graph_state();
            }
            CoreCommand::EnrichCurrentTrack => {
                if let Some(track) = self.audio.state().current_track {
                    let resolved = self.meta_resolver.resolve(&track.path, &track.title);
                    self.spawn_track_enrichment(
                        resolved.track_id,
                        None,
                        track.path,
                        resolved.artist.unwrap_or_default(),
                        resolved.title,
                        track.duration_secs,
                    );
                }
            }
            CoreCommand::IdentifyTrackAcoustId(path) => {
                let tx = self.evt_tx.clone();
                std::thread::spawn(move || {
                    match retrono_metadata::acoustid::fingerprint_audio_file(&path) {
                        Ok((dur, fp)) => {
                            let _ = tx.send(CoreEvent::Error(format!(
                                "AcoustID fingerprint ready ({dur}s, {} chars)",
                                fp.len()
                            )));
                        }
                        Err(e) => {
                            let _ = tx.send(CoreEvent::Error(e.to_string()));
                        }
                    }
                });
            }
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
                let (playback_tx, playback_rx) = flume::bounded::<PlaybackState>(64);
                let mut core = CoreRuntime::new(data_dir, evt_tx.clone(), playback_tx);
                core.emit_devices();
                core.emit_library();
                core.emit_queue();
                core.emit_user_state();
                core.emit_dsp();
                core.emit_opra("");
                core.emit_graph_state();
                let mut init_state = core.audio.state();
                core.meta_resolver.enrich(&mut init_state);
                let _ = evt_tx.send(CoreEvent::PlaybackUpdated(init_state));

                let mut tick = tokio::time::interval(Duration::from_millis(250));
                loop {
                    tokio::select! {
                        cmd = cmd_rx.recv_async() => match cmd {
                            Ok(cmd) => core.handle(cmd),
                            Err(_) => break,
                        },
                        pb = playback_rx.recv_async() => {
                            if let Ok(mut state) = pb {
                                core.on_track_active(&state);
                                core.meta_resolver.enrich(&mut state);
                                if evt_tx.send(CoreEvent::PlaybackUpdated(state)).is_err() {
                                    break;
                                }
                            }
                        }
                        _ = tick.tick() => {
                            if let Some(end) = core.sleep_timer_end {
                                if Instant::now() >= end {
                                    core.sleep_timer_end = None;
                                    let state = core.audio.state();
                                    if state.playing {
                                        let _ = core.audio.toggle_play_pause();
                                    }
                                    core.emit_queue();
                                }
                            }
                            let mut state = core.audio.state();
                            if state.playing {
                                core.on_track_active(&state);
                                core.meta_resolver.enrich(&mut state);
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
        for _ in 0..10 {
            match handle.evt_rx.recv().unwrap() {
                CoreEvent::PlaybackUpdated(_) => saw_playback = true,
                CoreEvent::LibraryUpdated(_) => saw_library = true,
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
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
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

    #[test]
    fn meta_resolver_enriches_indexed_and_unindexed_tracks() {
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D,
            0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
            0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00,
            0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
            0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
            0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_meta_res_{nanos}"));
        let art_dir = dir.join("artwork");
        let unindexed_dir = dir.join("direct");
        std::fs::create_dir_all(&unindexed_dir).unwrap();
        let unindexed_wav = unindexed_dir.join("01 Loose.wav");
        write_minimal_wav(&unindexed_wav);
        std::fs::write(unindexed_dir.join("cover.png"), PNG_1X1).unwrap();

        let db = SqliteStore::open_in_memory().unwrap();
        let root = db.add_root(dir.join("indexed")).unwrap();
        let indexed_path = dir.join("indexed/Album/01 Track.wav");
        let fake_art = art_dir.join("cached_256.webp");
        db.upsert_batch(vec![retrono_core::ScannedFile {
            root_id: root.id,
            path: indexed_path.clone(),
            dir_path: dir.join("indexed/Album"),
            mtime_secs: 1,
            size_bytes: 100,
            title: "Indexed Song".into(),
            artist: "Indexed Artist".into(),
            album_artist: "Indexed Artist".into(),
            album: "Indexed Album".into(),
            year: Some(2024),
            genre: None,
            disc_no: 1,
            track_no: 1,
            duration_secs: 10.0,
            codec: "WAV".into(),
            sample_rate: 44_100,
            bit_depth: 16,
            channels: 2,
            format_badge: "WAV 16/44.1".into(),
            artwork_hash: Some("cached".into()),
            artwork_sm: Some(fake_art.clone()),
            artwork_lg: None,
            dominant_rgb: Some([10, 20, 30]),
            label: None,
            composer: None,
            conductor: None,
            ensemble: None,
            work_title: None,
            movement_title: None,
            movement_no: None,
            credits: Vec::new(),
        }])
        .unwrap();

        let artwork = Arc::new(ArtworkCache::new(&art_dir));
        let resolver = TrackMetaResolver::new(db, artwork);
        let fmt = retrono_core::AudioFormat {
            codec: retrono_core::Codec::Wav,
            encoding: retrono_core::SampleEncoding::PcmInt,
            sample_rate: 44_100,
            bit_depth: 16,
            channels: 2,
        };

        let mut st_idx = PlaybackState {
            current_track: Some(retrono_core::TrackMeta {
                path: indexed_path,
                title: "01 Track".into(),
                artist: None,
                album: None,
                artwork_path: None,
                track_id: None,
                lufs: None,
                true_peak_db: None,
                dynamic_range: None,
                waveform: Vec::new(),
                format: fmt,
                duration_secs: 10.0,
            }),
            ..Default::default()
        };
        resolver.enrich(&mut st_idx);
        let t1 = st_idx.current_track.unwrap();
        assert_eq!(t1.title, "Indexed Song");
        assert_eq!(t1.artist.as_deref(), Some("Indexed Artist"));
        assert_eq!(t1.artwork_path.as_ref(), Some(&fake_art));

        let mut st_dir = PlaybackState {
            current_track: Some(retrono_core::TrackMeta {
                path: unindexed_wav,
                title: "01 Loose".into(),
                artist: None,
                album: None,
                artwork_path: None,
                track_id: None,
                lufs: None,
                true_peak_db: None,
                dynamic_range: None,
                waveform: Vec::new(),
                format: fmt,
                duration_secs: 1.0,
            }),
            ..Default::default()
        };
        resolver.enrich(&mut st_dir);
        let t2 = st_dir.current_track.unwrap();
        assert!(t2.artwork_path.as_ref().is_some_and(|p| p.exists()));
        assert_eq!(t2.artist.as_deref(), Some("Unknown Artist"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn queue_and_profile_commands_roundtrip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_m3_srv_{nanos}"));
        let handle = start_embedded_in(dir.clone());

        handle
            .cmd_tx
            .send(CoreCommand::CreateProfile("Listening Room".into()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_profile = false;
        while Instant::now() < deadline {
            if let Ok(CoreEvent::UserStateUpdated(us)) = handle.evt_rx.recv_timeout(Duration::from_millis(100)) {
                if us.profiles.iter().any(|p| p.name == "Listening Room") {
                    saw_profile = true;
                    break;
                }
            }
        }
        assert!(saw_profile);

        handle.cmd_tx.send(CoreCommand::CycleRepeat).unwrap();
        handle.cmd_tx.send(CoreCommand::SetCrossfadeSecs(5.0)).unwrap();
        let mut saw_queue = false;
        while Instant::now() < deadline {
            if let Ok(CoreEvent::QueueUpdated(q)) = handle.evt_rx.recv_timeout(Duration::from_millis(100)) {
                if q.repeat == retrono_core::RepeatMode::All && (q.crossfade_secs - 5.0).abs() < 0.01 {
                    saw_queue = true;
                    break;
                }
            }
        }
        assert!(saw_queue);

        drop(handle);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dsp_config_presets_and_opra_apply_roundtrip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_m4_srv_{nanos}"));
        let handle = start_embedded_in(dir.clone());

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut first_opra_id = None;
        while Instant::now() < deadline {
            if let Ok(CoreEvent::OpraCatalogUpdated { results, .. }) =
                handle.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                if let Some(p) = results.first() {
                    first_opra_id = Some(p.id.clone());
                    break;
                }
            }
        }
        let opra_id = first_opra_id.expect("builtin OPRA catalog should emit on startup");
        handle
            .cmd_tx
            .send(CoreCommand::ApplyOpraProfile(opra_id.clone()))
            .unwrap();

        let mut applied_cfg = None;
        while Instant::now() < deadline {
            if let Ok(CoreEvent::DspConfigUpdated { config, .. }) =
                handle.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                if config.opra_eq.selected_profile_id.as_deref() == Some(opra_id.as_str()) {
                    applied_cfg = Some(config);
                    break;
                }
            }
        }
        let cfg = applied_cfg.expect("OPRA profile should apply into DspConfig");
        assert!(cfg.enabled && cfg.opra_eq.enabled);

        handle
            .cmd_tx
            .send(CoreCommand::SaveDspPreset {
                name: "Headphones".into(),
                config: cfg,
            })
            .unwrap();
        let mut saw_preset = false;
        while Instant::now() < deadline {
            if let Ok(CoreEvent::DspConfigUpdated { presets, .. }) =
                handle.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                if presets.iter().any(|p| p.name == "Headphones") {
                    saw_preset = true;
                    break;
                }
            }
        }
        assert!(saw_preset);

        handle
            .cmd_tx
            .send(CoreCommand::CreateTag("Reference".into()))
            .unwrap();
        handle
            .cmd_tx
            .send(CoreCommand::SaveBookmark {
                name: "All FLAC".into(),
                route: retrono_core::Route::Albums,
                focus: retrono_core::FocusQuery::default(),
            })
            .unwrap();
        handle.cmd_tx.send(CoreCommand::ToggleLocalRadio).unwrap();
        let mut saw_graph = false;
        while Instant::now() < deadline {
            if let Ok(CoreEvent::GraphStateUpdated(g)) =
                handle.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                if g.tags.iter().any(|t| t.name == "Reference")
                    && g.bookmarks.iter().any(|b| b.name == "All FLAC")
                    && g.local_radio_enabled
                {
                    saw_graph = true;
                    break;
                }
            }
        }
        assert!(saw_graph);

        drop(handle);
        let _ = std::fs::remove_dir_all(dir);
    }
}
