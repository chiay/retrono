mod ws_rpc;

use retrono_audio::{AudioEngine, BackendFactory};
use retrono_core::{
    AlbumIdentificationCandidate, BackupInfo, CoreCommand, CoreError, CoreEvent, CoreResult,
    DspConfig, DspPreset, EndpointKind, GraphStateSnapshot, MetadataSettings, NetworkSettings,
    OpraProfile, OutputConfig, PlayActionPrefs, PlaybackState, QueueEntry, QueueSnapshot,
    RadioStation, RepeatMode, ServerStatus, ShortcutBinding, UiPrefs, VolumeLevelingConfig,
    VolumeLevelingMode, ZoneSummary, ZonesSnapshot, default_shortcuts,
};
use retrono_db::SqliteStore;
use retrono_dsp::opra::{OPRA_DATABASE_URL, builtin_opra_profiles, parse_opra_jsonl, search_opra};
use retrono_library::{LibraryManager, analysis::compute_album_lufs, artwork::ArtworkCache};
use retrono_metadata::{Enricher, radio_browser::builtin_radio_stations};
use retrono_transport::{GroupOutputBackend, OratRemoteServer, TransportManager};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use ws_rpc::{RpcStateProvider, WsRpcConfig, WsRpcServer};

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
    waveform: Arc<[u8]>,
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

    fn invalidate_all(&self) {
        *self.cache.lock().unwrap() = None;
    }

    fn resolve(&self, path: &Path, fallback_title: &str) -> ResolvedTrack {
        if let Some(name) = path.to_str().and_then(|s| s.strip_prefix("radio://")) {
            let title = if name.is_empty() {
                fallback_title.to_string()
            } else {
                name.to_string()
            };
            return ResolvedTrack {
                track_id: None,
                title,
                artist: Some("Live Radio".into()),
                album: None,
                artwork_path: None,
                lufs: None,
                album_lufs: None,
                true_peak_db: None,
                dynamic_range: None,
                waveform: Arc::from([]),
            };
        }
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
                waveform: analysis.map(|a| Arc::from(a.waveform)).unwrap_or_else(|| Arc::from([])),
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
                    waveform: analysis.map(|a| Arc::from(a.waveform)).unwrap_or_else(|| Arc::from([])),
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
                    waveform: Arc::from([]),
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
pub struct ServerConfig {
    pub data_dir: PathBuf,
    pub is_portable: bool,
    pub bind_ip: IpAddr,
    pub slimproto_http_port: u16,
    pub network: NetworkSettings,
    pub enable_network_listeners: bool,
    pub mode_label: String,
    pub auth_token: Option<String>,
    pub allowed_origins: Vec<String>,
    #[cfg(test)]
    pub(crate) backend_factory: Option<retrono_audio::BackendFactory>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        let (data_dir, is_portable) = resolve_data_dir(None, false);
        Self {
            data_dir,
            is_portable,
            bind_ip: "127.0.0.1".parse().unwrap(),
            slimproto_http_port: retrono_transport::SLIMPROTO_HTTP_DEFAULT_PORT,
            network: NetworkSettings::default(),
            enable_network_listeners: true,
            mode_label: "Headless".into(),
            auth_token: None,
            allowed_origins: Vec::new(),
            #[cfg(test)]
            backend_factory: None,
        }
    }
}

pub struct HeadlessServer {
    pub core: CoreHandle,
    pub orat_addr: Option<SocketAddr>,
    pub slimproto_addr: Option<SocketAddr>,
    pub slimproto_http_addr: Option<SocketAddr>,
    pub ws_rpc_addr: Option<SocketAddr>,
    shutdown_tx: flume::Sender<flume::Sender<()>>,
}

impl HeadlessServer {
    pub fn shutdown(self) {
        let (ack_tx, ack_rx) = flume::bounded(1);
        if self.shutdown_tx.send(ack_tx).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(2));
        }
    }
}

#[derive(Debug, Clone)]
struct ZoneMeta {
    id: String,
    name: String,
    backend: String,
    kind: EndpointKind,
    clock_priority: u8,
    group_id: Option<String>,
    is_group_master: bool,
    sync_drift_us: Option<i64>,
}

#[derive(Clone)]
struct CoreSharedState {
    playback: Arc<Mutex<PlaybackState>>,
    queue: Arc<Mutex<QueueSnapshot>>,
    zones: Arc<Mutex<ZonesSnapshot>>,
    ui_prefs: Arc<Mutex<UiPrefs>>,
    db: SqliteStore,
    evt_bcast: broadcast::Sender<CoreEvent>,
}

#[derive(Clone)]
pub struct CoreHandle {
    pub cmd_tx: flume::Sender<CoreCommand>,
    pub evt_rx: flume::Receiver<CoreEvent>,
    pub initial_ui_prefs: UiPrefs,
    shutdown_tx: Option<flume::Sender<flume::Sender<()>>>,
}

impl CoreHandle {
    pub fn shutdown_and_flush(&self) {
        if let Some(tx) = &self.shutdown_tx {
            let (ack_tx, ack_rx) = flume::bounded(1);
            if tx.send(ack_tx).is_ok() {
                let _ = ack_rx.recv_timeout(Duration::from_secs(2));
            }
        }
    }
}

struct CoreRuntime {
    data_dir: PathBuf,
    audio: AudioEngine,
    active_zone_id: String,
    zones_meta: Vec<ZoneMeta>,
    zone_engines: HashMap<String, AudioEngine>,
    playback_tx: flume::Sender<PlaybackState>,
    radio_stream_tx: flume::Sender<(u64, PathBuf, Box<dyn retrono_core::AudioDecoder>)>,
    radio_http: reqwest::Client,
    radio_gen: Arc<AtomicU64>,
    radio_cancel: Option<Arc<AtomicBool>>,
    active_radio: Option<RadioStation>,
    library: LibraryManager,
    meta_resolver: TrackMetaResolver,
    active_profile_id: i64,
    play_actions: Arc<Mutex<PlayActionPrefs>>,
    volume_leveling: VolumeLevelingConfig,
    volume_leveling_shared: Arc<Mutex<VolumeLevelingConfig>>,
    dsp_config: DspConfig,
    dsp_presets: Vec<DspPreset>,
    dsp_dirty_at: Option<Instant>,
    last_full_playback_key: Option<(Option<PathBuf>, bool, usize, u32, bool, Option<String>, usize)>,
    opra_catalog: Arc<Mutex<Vec<OpraProfile>>>,
    opra_syncing: Arc<AtomicBool>,
    sleep_timer_end: Option<Instant>,
    scanning: Arc<AtomicBool>,
    scan_pending: Arc<AtomicBool>,
    analyzing: Arc<AtomicBool>,
    last_logged_path: Arc<Mutex<Option<PathBuf>>>,
    local_radio_enabled: bool,
    play_across_albums: bool,
    metadata_settings: MetadataSettings,
    network_settings: NetworkSettings,
    server_status: ServerStatus,
    shortcuts: Vec<ShortcutBinding>,
    enricher: Enricher,
    transport: Arc<Mutex<TransportManager>>,
    shared: CoreSharedState,
    evt_tx: flume::Sender<CoreEvent>,
    restore_done_tx: flume::Sender<Result<PathBuf, String>>,
}

impl CoreRuntime {
    #[allow(clippy::too_many_arguments)]
    fn new(
        data_dir: PathBuf,
        is_portable: bool,
        network_settings: NetworkSettings,
        mode_label: String,
        evt_tx: flume::Sender<CoreEvent>,
        playback_tx: flume::Sender<PlaybackState>,
        radio_stream_tx: flume::Sender<(u64, PathBuf, Box<dyn retrono_core::AudioDecoder>)>,
        evt_bcast: broadcast::Sender<CoreEvent>,
        restore_done_tx: flume::Sender<Result<PathBuf, String>>,
    ) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let db = SqliteStore::open(data_dir.join("library.db"))
            .unwrap_or_else(|_| SqliteStore::open_in_memory().expect("sqlite fallback"));
        let mut library = LibraryManager::new(db, data_dir.join("artwork"));
        let meta_resolver = TrackMetaResolver::new(library.db().clone(), library.artwork());

        let active_profile_id = resolve_valid_profile_id(library.db());
        let prof_prefs = load_profile_prefs(library.db(), active_profile_id);
        let play_actions = Arc::new(Mutex::new(prof_prefs.play_actions));
        let volume_leveling = prof_prefs.volume_leveling;
        let volume_leveling_shared = Arc::new(Mutex::new(volume_leveling.clone()));
        let crossfade_secs = prof_prefs.crossfade_secs;
        let dsp_config = prof_prefs.dsp_config;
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
        let local_radio_enabled = prof_prefs.local_radio_enabled;
        let play_across_albums = prof_prefs.play_across_albums;
        let initial_shuffle = prof_prefs.shuffle;
        let initial_repeat = prof_prefs.repeat;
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

        let cb_tx = playback_tx.clone();
        let on_update: Arc<dyn Fn(PlaybackState) + Send + Sync> = Arc::new(move |state| {
            // Never touch SQLite, lofty, or image files on the audio thread.
            let _ = cb_tx.try_send(state);
        });

        let mut audio = AudioEngine::new(on_update);
        {
            let err_tx = evt_tx.clone();
            audio.set_on_error(Arc::new(move |msg| {
                let _ = err_tx.send(CoreEvent::Error(format!("Playback error: {msg}")));
            }));
        }
        let radio_http = reqwest::Client::builder()
            .user_agent("retrono/0.1 (https://github.com/chiay/retrono)")
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(15))
            .redirect(radio_redirect_policy())
            .build()
            .unwrap_or_default();
        {
            let lvl_resolver_meta = meta_resolver.clone();
            let lvl_resolver_cfg = volume_leveling_shared.clone();
            audio.set_leveling_resolver(Arc::new(move |path| {
                let cfg = lvl_resolver_cfg.lock().unwrap().clone();
                if cfg.mode == VolumeLevelingMode::Off {
                    return 0.0;
                }
                let fallback = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Unknown");
                let resolved = lvl_resolver_meta.resolve(path, fallback);
                compute_leveling_gain(&resolved, &cfg)
            }));
        }
        audio.set_crossfade_secs(crossfade_secs);
        audio.set_shuffle(initial_shuffle);
        audio.set_repeat(initial_repeat);
        audio.set_dsp_config(dsp_config.clone());
        if let Some(cfg) = saved_output_cfg {
            audio.set_output_config(cfg);
        }

        let ui_prefs = prof_prefs.ui_prefs;
        let shared = CoreSharedState {
            playback: Arc::new(Mutex::new(PlaybackState::default())),
            queue: Arc::new(Mutex::new(QueueSnapshot::default())),
            zones: Arc::new(Mutex::new(ZonesSnapshot::default())),
            ui_prefs: Arc::new(Mutex::new(ui_prefs)),
            db: library.db().clone(),
            evt_bcast,
        };
        let local_zone = ZoneMeta {
            id: "local".into(),
            name: "This Computer".into(),
            backend: "Local".into(),
            kind: EndpointKind::Local,
            clock_priority: 60,
            group_id: None,
            is_group_master: false,
            sync_drift_us: None,
        };
        let shortcuts = prof_prefs.shortcuts;
        let server_status = ServerStatus {
            mode: mode_label,
            data_dir: data_dir.to_string_lossy().to_string(),
            is_portable,
            ..Default::default()
        };

        Self {
            data_dir,
            audio,
            active_zone_id: "local".into(),
            zones_meta: vec![local_zone],
            zone_engines: HashMap::new(),
            playback_tx,
            radio_stream_tx,
            radio_http,
            radio_gen: Arc::new(AtomicU64::new(0)),
            radio_cancel: None,
            active_radio: None,
            library,
            meta_resolver,
            active_profile_id,
            play_actions,
            volume_leveling,
            volume_leveling_shared,
            dsp_config,
            dsp_presets,
            dsp_dirty_at: None,
            last_full_playback_key: None,
            opra_catalog: Arc::new(Mutex::new(initial_opra)),
            opra_syncing: Arc::new(AtomicBool::new(false)),
            sleep_timer_end: None,
            scanning: Arc::new(AtomicBool::new(false)),
            scan_pending: Arc::new(AtomicBool::new(false)),
            analyzing: Arc::new(AtomicBool::new(false)),
            last_logged_path: Arc::new(Mutex::new(None)),
            local_radio_enabled,
            play_across_albums,
            metadata_settings,
            network_settings,
            server_status,
            shortcuts,
            enricher,
            transport: Arc::new(Mutex::new(TransportManager::new())),
            shared,
            evt_tx,
            restore_done_tx,
        }
    }

    fn emit(&self, ev: CoreEvent) {
        match &ev {
            CoreEvent::PlaybackUpdated(st) => {
                *self.shared.playback.lock().unwrap() = st.clone();
            }
            CoreEvent::PlaybackPositionUpdated {
                position_secs,
                processing_speed,
                clipping,
            } => {
                let mut pb = self.shared.playback.lock().unwrap();
                pb.position_secs = *position_secs;
                pb.signal_path.processing_speed = *processing_speed;
                pb.signal_path.clipping = *clipping;
            }
            CoreEvent::QueueUpdated(q) => {
                *self.shared.queue.lock().unwrap() = q.clone();
            }
            CoreEvent::ZonesUpdated(z) => {
                *self.shared.zones.lock().unwrap() = z.clone();
            }
            CoreEvent::UiPrefsUpdated(p) => {
                *self.shared.ui_prefs.lock().unwrap() = *p;
            }
            _ => {}
        }
        let _ = self.shared.evt_bcast.send(ev.clone());
        let _ = self.evt_tx.send(ev);
    }

    fn flush_dsp_if_dirty(&mut self) {
        if self.dsp_dirty_at.take().is_some() {
            self.persist_dsp();
        }
    }

    fn make_playback_cb(&self) -> Arc<dyn Fn(PlaybackState) + Send + Sync> {
        let cb_tx = self.playback_tx.clone();
        Arc::new(move |state| {
            let _ = cb_tx.try_send(state);
        })
    }

    fn backend_factory_for_zone(&self, zone_id: &str) -> BackendFactory {
        if zone_id == "local" {
            return Arc::new(retrono_audio::output::default_backend);
        }
        let t = self.transport.clone();
        let id = zone_id.to_string();
        Arc::new(move || {
            t.lock()
                .unwrap()
                .create_endpoint_backend(&id, None)
                .unwrap_or_else(retrono_audio::output::default_backend)
        })
    }

    fn make_error_cb(&self) -> Arc<dyn Fn(String) + Send + Sync> {
        let err_tx = self.evt_tx.clone();
        Arc::new(move |msg| {
            let _ = err_tx.send(CoreEvent::Error(format!("Playback error: {msg}")));
        })
    }

    fn cancel_radio(&mut self) {
        self.radio_gen.fetch_add(1, Ordering::AcqRel);
        if let Some(cancel) = self.radio_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.active_radio = None;
    }

    fn sync_discovered_zones(&mut self) {
        let endpoints = self.transport.lock().unwrap().discovered_endpoints();
        for ep in &endpoints {
            if !self.zones_meta.iter().any(|z| z.id == ep.id) {
                self.zones_meta.push(ZoneMeta {
                    id: ep.id.clone(),
                    name: ep.name.clone(),
                    backend: ep.kind.label().into(),
                    kind: ep.kind,
                    clock_priority: ep.capabilities.clock_priority,
                    group_id: None,
                    is_group_master: false,
                    sync_drift_us: None,
                });
                let factory = self.backend_factory_for_zone(&ep.id);
                let mut eng = AudioEngine::with_backend_factory(factory, self.make_playback_cb());
                eng.set_on_error(self.make_error_cb());
                self.zone_engines.insert(ep.id.clone(), eng);
            }
        }
        // Keep local and currently active zone; drop offline endpoints that disappeared.
        let online_ids: HashSet<&str> = endpoints.iter().map(|e| e.id.as_str()).collect();
        self.zones_meta.retain(|z| {
            z.id == "local" || z.id == self.active_zone_id || online_ids.contains(z.id.as_str())
        });
    }

    fn build_zones_snapshot(&self) -> ZonesSnapshot {
        let discovered = self.transport.lock().unwrap().discovered_endpoints();
        let zones = self
            .zones_meta
            .iter()
            .map(|zm| {
                let st = if zm.id == self.active_zone_id {
                    self.audio.state()
                } else if let Some(eng) = self.zone_engines.get(&zm.id) {
                    eng.state()
                } else {
                    PlaybackState::default()
                };
                ZoneSummary {
                    id: zm.id.clone(),
                    name: zm.name.clone(),
                    backend: zm.backend.clone(),
                    kind: zm.kind,
                    playing: st.playing,
                    current_title: st.current_track.map(|t| t.title),
                    volume: st.volume,
                    muted: st.muted,
                    group_id: zm.group_id.clone(),
                    is_group_master: zm.is_group_master,
                    clock_priority: zm.clock_priority,
                    sync_drift_us: zm.sync_drift_us,
                    output_config: st.output_config,
                }
            })
            .collect();
        ZonesSnapshot {
            active_zone_id: self.active_zone_id.clone(),
            zones,
            discovered_endpoints: discovered,
        }
    }

    fn emit_zones(&mut self) {
        self.sync_discovered_zones();
        let snap = self.build_zones_snapshot();
        self.emit(CoreEvent::ZonesUpdated(snap));
    }

    fn emit_network_status(&self) {
        self.emit(CoreEvent::NetworkStatusUpdated {
            settings: self.network_settings.clone(),
            status: self.server_status.clone(),
        });
    }

    fn select_zone(&mut self, zone_id: &str) {
        if zone_id == self.active_zone_id {
            return;
        }
        if !self.zones_meta.iter().any(|z| z.id == zone_id) {
            return;
        }
        let target_engine = self.zone_engines.remove(zone_id).unwrap_or_else(|| {
            let factory = self.backend_factory_for_zone(zone_id);
            let mut eng = AudioEngine::with_backend_factory(factory, self.make_playback_cb());
            eng.set_on_error(self.make_error_cb());
            eng
        });
        let prev_id = std::mem::replace(&mut self.active_zone_id, zone_id.to_string());
        let prev_engine = std::mem::replace(&mut self.audio, target_engine);
        self.zone_engines.insert(prev_id, prev_engine);
        let mut st = self.audio.state();
        self.meta_resolver.enrich(&mut st);
        self.emit(CoreEvent::PlaybackUpdated(st));
        self.emit_queue();
        self.emit_zones();
        self.emit_devices();
    }

    fn transfer_zone(&mut self, from_zone_id: &str, to_zone_id: &str) {
        if from_zone_id == to_zone_id {
            return;
        }
        if !self.zones_meta.iter().any(|z| z.id == to_zone_id) {
            return;
        }
        let snap = if from_zone_id == self.active_zone_id {
            let s = self.audio.capture_transfer();
            self.audio.stop();
            s
        } else if let Some(eng) = self.zone_engines.get_mut(from_zone_id) {
            let s = eng.capture_transfer();
            eng.stop();
            s
        } else {
            return;
        };

        if to_zone_id != self.active_zone_id {
            self.select_zone(to_zone_id);
        }
        self.audio.restore_transfer(snap);
        let mut st = self.audio.state();
        self.meta_resolver.enrich(&mut st);
        self.emit(CoreEvent::PlaybackUpdated(st));
        self.emit_queue();
        self.emit_zones();
        self.emit_devices();
    }

    fn group_zones(&mut self, master_id: &str, member_ids: Vec<String>) {
        if !self.zones_meta.iter().any(|z| z.id == master_id) {
            return;
        }
        let mut all_members: Vec<String> = vec![master_id.to_string()];
        for id in member_ids {
            if id != master_id
                && self.zones_meta.iter().any(|z| z.id == id)
                && !all_members.contains(&id)
            {
                all_members.push(id);
            }
        }
        if all_members.len() < 2 {
            self.ungroup_zone(master_id);
            return;
        }
        let group_id = format!("grp-{master_id}");
        for z in &mut self.zones_meta {
            if all_members.contains(&z.id) {
                z.group_id = Some(group_id.clone());
                z.is_group_master = z.id == master_id;
                z.sync_drift_us = Some(0);
            } else if z.group_id.as_deref() == Some(group_id.as_str()) {
                z.group_id = None;
                z.is_group_master = false;
                z.sync_drift_us = None;
            }
        }
        let t_arc = self.transport.clone();
        let members_c = all_members.clone();
        let master_c = master_id.to_string();
        let group_name = format!("Group ({} zones)", all_members.len());
        let factory: BackendFactory = Arc::new(move || {
            let shared_play_at = Arc::new(AtomicU64::new(0));
            let mut backends = Vec::new();
            let mut has_slave = false;
            for zid in &members_c {
                let is_slave = zid != &master_c;
                if is_slave {
                    has_slave = true;
                }
                let b = if zid == "local" {
                    retrono_audio::output::default_backend()
                } else {
                    t_arc
                        .lock()
                        .unwrap()
                        .create_endpoint_backend(zid, Some((shared_play_at.clone(), is_slave)))
                        .unwrap_or_else(retrono_audio::output::default_backend)
                };
                backends.push((zid.clone(), b));
            }
            Box::new(GroupOutputBackend::new(
                group_name.clone(),
                backends,
                shared_play_at,
                has_slave,
            ))
        });

        if master_id == self.active_zone_id {
            self.audio.set_backend_factory(factory);
        } else if let Some(eng) = self.zone_engines.get_mut(master_id) {
            eng.set_backend_factory(factory);
        }
        self.emit_zones();
    }

    fn ungroup_zone(&mut self, zone_id: &str) {
        let old_group = self
            .zones_meta
            .iter()
            .find(|z| z.id == zone_id)
            .and_then(|z| z.group_id.clone());
        let Some(gid) = old_group else {
            return;
        };
        let mut former_master = None;
        for z in &mut self.zones_meta {
            if z.group_id.as_deref() == Some(gid.as_str()) {
                if z.is_group_master {
                    former_master = Some(z.id.clone());
                }
                if z.id == zone_id || z.is_group_master {
                    z.group_id = None;
                    z.is_group_master = false;
                    z.sync_drift_us = None;
                }
            }
        }
        if let Some(mid) = former_master {
            let factory = self.backend_factory_for_zone(&mid);
            if mid == self.active_zone_id {
                self.audio.set_backend_factory(factory);
            } else if let Some(eng) = self.zone_engines.get_mut(&mid) {
                eng.set_backend_factory(factory);
            }
        }
        self.emit_zones();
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
        if let Some(name) = path.to_str().and_then(|s| s.strip_prefix("radio://")) {
            return QueueEntry {
                path: path.to_path_buf(),
                track_id: None,
                title: name.to_string(),
                artist: "Live Radio".into(),
                album: String::new(),
                artwork_path: None,
                duration_secs: 0.0,
                format_badge: "STREAM".into(),
            };
        }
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
            play_across_albums: self.play_across_albums,
            sleep_timer_remaining_secs: sleep_rem,
            crossfade_secs: self.audio.crossfade_secs(),
            volume_leveling: self.volume_leveling.clone(),
        };
        let _ = self.emit(CoreEvent::QueueUpdated(snap));
    }

    fn emit_user_state(&self) {
        let play_actions = *self.play_actions.lock().unwrap();
        if let Ok(us) = self
            .library
            .db()
            .user_state_snapshot(self.active_profile_id, play_actions)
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
            let _ = self
                .library
                .db()
                .set_profile_pref(self.active_profile_id, "dsp_config_json".into(), json);
        }
    }

    fn apply_profile_prefs(&mut self, prefs: LoadedProfilePrefs) {
        *self.play_actions.lock().unwrap() = prefs.play_actions;
        self.volume_leveling = prefs.volume_leveling.clone();
        *self.volume_leveling_shared.lock().unwrap() = prefs.volume_leveling;
        self.audio.set_crossfade_secs(prefs.crossfade_secs);
        self.apply_current_leveling();
        self.dsp_config = prefs.dsp_config.clone();
        self.dsp_dirty_at = None;
        self.audio.set_dsp_config(prefs.dsp_config);
        self.local_radio_enabled = prefs.local_radio_enabled;
        self.play_across_albums = prefs.play_across_albums;
        self.audio.set_shuffle(prefs.shuffle);
        self.audio.set_repeat(prefs.repeat);
        self.shortcuts = prefs.shortcuts.clone();

        self.emit_user_state();
        self.emit_graph_state();
        self.emit_queue();
        self.emit_dsp();
        self.emit(CoreEvent::ShortcutsUpdated(self.shortcuts.clone()));
        self.emit(CoreEvent::UiPrefsUpdated(prefs.ui_prefs));
    }

    fn reload_after_restore(&mut self, src: PathBuf) {
        self.meta_resolver.invalidate_all();
        let db = self.library.db().clone();

        self.dsp_presets = db
            .get_pref("dsp_presets_json")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        self.metadata_settings = db
            .get_pref("metadata_settings_json")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        self.enricher = Enricher::with_db(db.clone(), self.metadata_settings.clone());
        if let Some(cfg) = db
            .get_pref("output_config_json")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<OutputConfig>(&s).ok())
        {
            self.audio.set_output_config(cfg);
        }
        if let Some(ns) = db
            .get_pref("network_settings_json")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<NetworkSettings>(&s).ok())
        {
            self.network_settings = ns;
            self.emit_network_status();
        }

        // Reload profile + per-profile prefs AFTER global dsp_presets & metadata_settings.
        self.active_profile_id = resolve_valid_profile_id(&db);
        let prefs = load_profile_prefs(&db, self.active_profile_id);
        self.apply_profile_prefs(prefs);

        self.restart_watcher();
        if let Ok(snap) = db.snapshot() {
            self.emit(CoreEvent::LibraryUpdated(snap));
        }
        self.emit_zones();
        self.emit(CoreEvent::RestoreCompleted(src));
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
                    .user_agent(concat!(
                        "retrono/",
                        env!("CARGO_PKG_VERSION"),
                        " (+https://github.com/chiay/retrono)"
                    ))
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
        if path.to_str().is_some_and(|s| s.starts_with("radio://")) {
            return;
        }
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

        self.maybe_queue_continuation();

        self.spawn_track_enrichment(
            resolved.track_id,
            None,
            path,
            resolved.artist.unwrap_or_default(),
            resolved.title,
            state.duration_secs,
        );
    }

    fn persist_playback_modes(&self) {
        let db = self.library.db();
        let pid = self.active_profile_id;
        let _ = db.set_profile_pref(
            pid,
            "play_across_albums".into(),
            if self.play_across_albums { "1" } else { "0" }.into(),
        );
        let _ = db.set_profile_pref(
            pid,
            "local_radio_enabled".into(),
            if self.local_radio_enabled { "1" } else { "0" }.into(),
        );
        let _ = db.set_profile_pref(
            pid,
            "shuffle_enabled".into(),
            if self.audio.shuffle() { "1" } else { "0" }.into(),
        );
        let rep_str = match self.audio.repeat() {
            RepeatMode::Off => "off",
            RepeatMode::All => "all",
            RepeatMode::One => "one",
        };
        let _ = db.set_profile_pref(pid, "repeat_mode".into(), rep_str.into());
    }

    fn maybe_queue_continuation(&mut self) {
        let (_, cur_opt, upcoming) = self.audio.queue_paths();
        if !upcoming.is_empty() {
            return;
        }
        let Some(cur_path) = cur_opt else {
            return;
        };
        if cur_path.to_str().is_some_and(|s| s.starts_with("radio://")) {
            return;
        }
        let resolved = self.meta_resolver.resolve(&cur_path, "");
        let Some(tid) = resolved.track_id else {
            return;
        };

        if self.play_across_albums {
            let wrap = self.audio.repeat() == RepeatMode::All;
            if let Ok(paths) = self.library.db().next_album_tracks_after_track(tid, wrap) {
                if !paths.is_empty() {
                    self.audio.append_continuation(paths);
                    self.emit_queue();
                }
            }
        } else if self.local_radio_enabled {
            let mut exclude = HashSet::new();
            exclude.insert(tid);
            if let Ok(recs) = self.library.db().hybrid_local_radio(tid, &exclude, 5) {
                let paths: Vec<PathBuf> = recs.into_iter().map(|t| t.path).collect();
                if !paths.is_empty() {
                    self.audio.append_continuation(paths);
                    self.emit_queue();
                }
            }
        }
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
                run_analysis_worker(db, resolver, tx, flag);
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
                                    if let Ok(stats) = db.stats() {
                                        let _ = tx.send(CoreEvent::StatsUpdated(stats));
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
                    run_analysis_worker(db, resolver, tx, analyzing);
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
                self.cancel_radio();
                self.audio.open_files(paths);
                self.maybe_queue_continuation();
                self.emit_queue();
            }
            CoreCommand::QueueNext(path) => {
                self.audio.queue_next(path);
                self.emit_queue();
            }
            CoreCommand::PlayTracks { paths, start_index } => {
                if start_index < paths.len() {
                    self.cancel_radio();
                    if self.play_across_albums {
                        self.audio.set_shuffle(false);
                    }
                    self.audio.open_tracks_at(&paths, start_index);
                    self.maybe_queue_continuation();
                    self.emit_queue();
                }
            }
            CoreCommand::PlayShuffled { paths, start_index } => {
                if !paths.is_empty() {
                    self.cancel_radio();
                    self.play_across_albums = false;
                    self.local_radio_enabled = false;
                    self.audio.open_shuffled(&paths, start_index);
                    self.persist_playback_modes();
                    self.emit_queue();
                    self.emit_graph_state();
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
                let enabled = self.audio.toggle_shuffle();
                if enabled {
                    self.play_across_albums = false;
                    self.local_radio_enabled = false;
                }
                self.persist_playback_modes();
                self.emit_queue();
                self.emit_graph_state();
            }
            CoreCommand::CycleRepeat => {
                let mode = self.audio.cycle_repeat();
                self.persist_playback_modes();
                if self.play_across_albums && mode == RepeatMode::All {
                    self.maybe_queue_continuation();
                }
                self.emit_queue();
            }
            CoreCommand::SaveQueueAsPlaylist(name) => {
                let (_, cur, up) = self.audio.queue_paths();
                let mut paths = Vec::new();
                if let Some(c) = cur {
                    paths.push(c);
                }
                paths.extend(up);
                let id_map = self
                    .library
                    .db()
                    .track_ids_by_paths(&paths)
                    .unwrap_or_default();
                let items: Vec<(Option<i64>, PathBuf)> = paths
                    .into_iter()
                    .map(|p| {
                        let tid = id_map.get(p.to_string_lossy().as_ref()).copied();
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
                        self.cancel_radio();
                        self.audio.open_files(paths);
                        self.emit_queue();
                    }
                }
            }
            CoreCommand::SetCrossfadeSecs(secs) => {
                self.audio.set_crossfade_secs(secs);
                let _ = self.library.db().set_profile_pref(
                    self.active_profile_id,
                    "crossfade_secs".into(),
                    format!("{secs:.2}"),
                );
                self.emit_queue();
            }
            CoreCommand::SetVolumeLeveling(cfg) => {
                let mode_str = match cfg.mode {
                    VolumeLevelingMode::Off => "off",
                    VolumeLevelingMode::Track => "track",
                    VolumeLevelingMode::Album => "album",
                    VolumeLevelingMode::Auto => "auto",
                };
                self.volume_leveling = cfg.clone();
                *self.volume_leveling_shared.lock().unwrap() = cfg.clone();
                let _ = self.library.db().set_profile_pref(
                    self.active_profile_id,
                    "volume_leveling_mode".into(),
                    mode_str.into(),
                );
                let _ = self.library.db().set_profile_pref(
                    self.active_profile_id,
                    "volume_leveling_target_lufs".into(),
                    format!("{:.2}", cfg.target_lufs),
                );
                self.apply_current_leveling();
                self.emit_queue();
            }
            CoreCommand::SetSleepTimer(mins) => {
                self.sleep_timer_end = compute_sleep_timer_end(mins, Instant::now());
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
            CoreCommand::CreateProfile(name) => {
                self.flush_dsp_if_dirty();
                match self.library.db().create_profile(name) {
                    Ok(prof) => {
                        self.active_profile_id = prof.id;
                        let _ = self
                            .library
                            .db()
                            .set_pref("active_profile_id".into(), prof.id.to_string());
                        let prefs = load_profile_prefs(self.library.db(), prof.id);
                        self.apply_profile_prefs(prefs);
                    }
                    Err(e) => {
                        let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                    }
                }
            }
            CoreCommand::SwitchProfile(id) => {
                let exists = self
                    .library
                    .db()
                    .list_profiles()
                    .map(|list| list.iter().any(|p| p.id == id))
                    .unwrap_or(false);
                if !exists {
                    let _ = self
                        .evt_tx
                        .send(CoreEvent::Error("profile not found".into()));
                } else {
                    if id != self.active_profile_id {
                        self.flush_dsp_if_dirty();
                    }
                    self.active_profile_id = id;
                    let _ = self
                        .library
                        .db()
                        .set_pref("active_profile_id".into(), id.to_string());
                    let prefs = load_profile_prefs(self.library.db(), id);
                    self.apply_profile_prefs(prefs);
                }
            }
            CoreCommand::RenameProfile { id, name } => {
                match self.library.db().rename_profile(id, name) {
                    Ok(_) => self.emit_user_state(),
                    Err(e) => {
                        let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                    }
                }
            }
            CoreCommand::DeleteProfile(id) => {
                let deleting_active = id == self.active_profile_id;
                if deleting_active {
                    self.dsp_dirty_at = None;
                }
                match self.library.db().delete_profile(id) {
                    Ok(()) => {
                        if deleting_active {
                            let fallback_id = resolve_valid_profile_id(self.library.db());
                            self.active_profile_id = fallback_id;
                            let prefs = load_profile_prefs(self.library.db(), fallback_id);
                            self.apply_profile_prefs(prefs);
                        } else {
                            self.emit_user_state();
                        }
                    }
                    Err(e) => {
                        let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                    }
                }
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
                if let Ok(json) = serde_json::to_string(&prefs) {
                    let _ = self.library.db().set_profile_pref(
                        self.active_profile_id,
                        "play_actions_json".into(),
                        json,
                    );
                }
                *self.play_actions.lock().unwrap() = prefs;
                self.emit_user_state();
            }
            CoreCommand::Play => {
                let mut state = self.audio.play();
                self.meta_resolver.enrich(&mut state);
                self.last_full_playback_key = Some(playback_key(&state));
                self.emit(CoreEvent::PlaybackUpdated(state));
            }
            CoreCommand::Pause => {
                let mut state = self.audio.pause();
                self.meta_resolver.enrich(&mut state);
                self.last_full_playback_key = Some(playback_key(&state));
                self.emit(CoreEvent::PlaybackUpdated(state));
            }
            CoreCommand::TogglePlayPause => {
                let mut state = self.audio.toggle_play_pause();
                self.meta_resolver.enrich(&mut state);
                self.last_full_playback_key = Some(playback_key(&state));
                self.emit(CoreEvent::PlaybackUpdated(state));
            }
            CoreCommand::Stop => {
                self.cancel_radio();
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
            CoreCommand::SetVolume(vol) => {
                let mut state = self.audio.set_volume(vol);
                self.meta_resolver.enrich(&mut state);
                self.last_full_playback_key = Some(playback_key(&state));
                self.emit(CoreEvent::PlaybackUpdated(state));
            }
            CoreCommand::ToggleMute => {
                let mut state = self.audio.toggle_mute();
                self.meta_resolver.enrich(&mut state);
                self.last_full_playback_key = Some(playback_key(&state));
                self.emit(CoreEvent::PlaybackUpdated(state));
            }
            CoreCommand::SelectDevice(cfg) => {
                if let Ok(json) = serde_json::to_string(&cfg) {
                    let _ = self.library.db().set_pref("output_config_json".into(), json);
                }
                let active_radio = self.active_radio.clone();
                self.audio.set_output_config(cfg);
                if let Some(station) = active_radio {
                    self.handle(CoreCommand::PlayRadioStation(station));
                }
            }
            CoreCommand::SetDspConfig(cfg) => {
                self.dsp_config = cfg.clone();
                self.audio.set_dsp_config(cfg);
                self.dsp_dirty_at = Some(Instant::now());
                self.emit_dsp();
            }
            CoreCommand::SaveDspPreset { name, config } => {
                self.flush_dsp_if_dirty();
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
                    self.dsp_dirty_at = None;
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
                    let db = self.library.db().clone();
                    let tx = self.evt_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Ok(snap) = db.snapshot() {
                            let _ = tx.send(CoreEvent::LibraryUpdated(snap));
                        }
                    });
                }
                Err(e) => {
                    let _ = self.evt_tx.send(CoreEvent::Error(e.to_string()));
                }
            },
            CoreCommand::RescanLibrary => self.spawn_scan(),
            CoreCommand::LoadLibrary => {
                let db = self.library.db().clone();
                let tx = self.evt_tx.clone();
                tokio::task::spawn_blocking(move || {
                    if let Ok(snap) = db.snapshot() {
                        let _ = tx.send(CoreEvent::LibraryUpdated(snap));
                    }
                });
            }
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
                    let _ = self.evt_tx.send(CoreEvent::AlbumSummaryUpdated(detail.summary.clone()));
                    let _ = self.evt_tx.send(CoreEvent::AlbumDetailLoaded(detail));
                }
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
            CoreCommand::SearchLibrary(query) => {
                let db = self.library.db().clone();
                let tx = self.evt_tx.clone();
                tokio::task::spawn_blocking(move || match db.search(&query, 20) {
                    Ok(results) => {
                        let _ = tx.send(CoreEvent::SearchResultsLoaded(results));
                    }
                    Err(e) => {
                        let _ = tx.send(CoreEvent::Error(e.to_string()));
                    }
                });
            }
            CoreCommand::ApplyFocus(query) => {
                let db = self.library.db().clone();
                let tx = self.evt_tx.clone();
                tokio::task::spawn_blocking(move || match db.execute_focus(&query, 500) {
                    Ok(res) => {
                        let _ = tx.send(CoreEvent::FocusResultsLoaded(res));
                    }
                    Err(e) => {
                        let _ = tx.send(CoreEvent::Error(e.to_string()));
                    }
                });
            }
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
                if self.library.db().toggle_track_favorite(track_id).is_ok() {
                    if let Ok(Some(row)) = self.library.db().track_by_id(track_id) {
                        let _ = self.evt_tx.send(CoreEvent::TrackUpdated(row));
                    }
                }
            }
            CoreCommand::SearchRadio(query) => {
                let enricher = self.enricher.clone();
                let tx = self.evt_tx.clone();
                tokio::spawn(async move {
                    let stations = enricher.search_radio(&query).await;
                    let _ = tx.send(CoreEvent::RadioDirectoryLoaded(stations));
                });
            }
            CoreCommand::PlayRadioStation(station) => {
                let url = station.stream_url.trim().to_string();
                if let Err(reason) = validate_public_http_url_syntax_and_host(&url) {
                    self.emit(CoreEvent::Error(format!(
                        "Unsupported radio stream URL: {reason}"
                    )));
                    return;
                }
                self.cancel_radio();
                let stream_gen = self.radio_gen.fetch_add(1, Ordering::AcqRel) + 1;
                let cancel = Arc::new(AtomicBool::new(false));
                self.radio_cancel = Some(cancel.clone());
                self.active_radio = Some(station.clone());
                *self.last_logged_path.lock().unwrap() = None;
                let client = self.radio_http.clone();
                let evt_tx = self.evt_tx.clone();
                let stream_tx = self.radio_stream_tx.clone();
                let radio_gen = self.radio_gen.clone();
                tokio::spawn(async move {
                    if let Err(err) = start_radio_stream(client, stream_gen, cancel, station, stream_tx).await {
                        if stream_gen == radio_gen.load(Ordering::Acquire) {
                            let _ = evt_tx.send(CoreEvent::Error(format!("Radio stream failed: {err}")));
                        }
                    }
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
                if self.local_radio_enabled {
                    self.play_across_albums = false;
                    self.audio.set_shuffle(false);
                    self.maybe_queue_continuation();
                }
                self.persist_playback_modes();
                self.emit_graph_state();
                self.emit_queue();
            }
            CoreCommand::TogglePlayAcrossAlbums => {
                self.play_across_albums = !self.play_across_albums;
                if self.play_across_albums {
                    self.local_radio_enabled = false;
                    self.audio.set_shuffle(false);
                    self.maybe_queue_continuation();
                }
                self.persist_playback_modes();
                self.emit_queue();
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
            CoreCommand::SelectZone(zone_id) => self.select_zone(&zone_id),
            CoreCommand::GroupZones {
                master_id,
                member_ids,
            } => self.group_zones(&master_id, member_ids),
            CoreCommand::UngroupZone(zone_id) => self.ungroup_zone(&zone_id),
            CoreCommand::TransferZone {
                from_zone_id,
                to_zone_id,
            } => self.transfer_zone(&from_zone_id, &to_zone_id),
            CoreCommand::SetZoneVolume { zone_id, volume } => {
                if zone_id == self.active_zone_id {
                    self.audio.set_volume(volume);
                } else if let Some(eng) = self.zone_engines.get_mut(&zone_id) {
                    eng.set_volume(volume);
                }
                self.emit_zones();
            }
            CoreCommand::SetZoneClockPriority { zone_id, priority } => {
                if let Some(zm) = self.zones_meta.iter_mut().find(|z| z.id == zone_id) {
                    zm.clock_priority = priority;
                }
                self.emit_zones();
            }
            CoreCommand::SetNetworkSettings(settings) => {
                if let Ok(json) = serde_json::to_string(&settings) {
                    let _ = self
                        .library
                        .db()
                        .set_pref("network_settings_json".into(), json);
                }
                self.network_settings = settings;
                self.emit_network_status();
                self.emit_zones();
            }
            CoreCommand::RefreshNetworkEndpoints => self.emit_zones(),
            CoreCommand::BackupDatabase(custom_dest) => {
                self.flush_dsp_if_dirty();
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                if let Some(ref p) = custom_dest {
                    if same_file_path(p, &self.data_dir.join("library.db")) {
                        self.emit(CoreEvent::Error(
                            "Cannot overwrite the currently active library.db file.".into(),
                        ));
                        return;
                    }
                }
                let dest = match resolve_safe_backup_dest(&self.data_dir, custom_dest, ts) {
                    Ok(p) => p,
                    Err(e) => {
                        self.emit(CoreEvent::Error(format!("backup rejected: {e}")));
                        return;
                    }
                };
                if same_file_path(&dest, &self.data_dir.join("library.db")) {
                    self.emit(CoreEvent::Error(
                        "Cannot overwrite the currently active library.db file.".into(),
                    ));
                    return;
                }
                let db = self.library.db().clone();
                let tx = self.evt_tx.clone();
                tokio::task::spawn_blocking(move || match db.backup_to(dest) {
                    Ok(info) => {
                        let _ = tx.send(CoreEvent::BackupCompleted(info));
                    }
                    Err(e) => {
                        let _ = tx.send(CoreEvent::Error(format!("backup failed: {e}")));
                    }
                });
            }
            CoreCommand::RestoreDatabase(src) => {
                if same_file_path(&src, &self.data_dir.join("library.db")) {
                    self.emit(CoreEvent::Error(
                        "Cannot restore from the currently active library.db file.".into(),
                    ));
                    return;
                }
                let safe_src = match resolve_safe_restore_src(&self.data_dir, &src) {
                    Ok(p) => p,
                    Err(e) => {
                        self.emit(CoreEvent::Error(format!("restore rejected: {e}")));
                        return;
                    }
                };
                self.dsp_dirty_at = None;
                let db = self.library.db().clone();
                let done_tx = self.restore_done_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let outcome = db
                        .restore_from(safe_src.clone())
                        .map(|()| safe_src)
                        .map_err(|e| format!("restore failed: {e}"));
                    let _ = done_tx.send(outcome);
                });
            }
            CoreCommand::PreviewLibraryCleanup => {
                let art_dir = self.data_dir.join("artwork");
                let db = self.library.db().clone();
                let tx = self.evt_tx.clone();
                tokio::task::spawn_blocking(move || match db.preview_cleanup(art_dir) {
                    Ok(rep) => {
                        let _ = tx.send(CoreEvent::CleanupReportLoaded(rep));
                    }
                    Err(e) => {
                        let _ = tx.send(CoreEvent::Error(format!("cleanup preview failed: {e}")));
                    }
                });
            }
            CoreCommand::ExecuteLibraryCleanup => {
                let art_dir = self.data_dir.join("artwork");
                let db = self.library.db().clone();
                let tx = self.evt_tx.clone();
                let profile_id = self.active_profile_id;
                let local_radio = self.local_radio_enabled;
                let meta_settings = self.metadata_settings.clone();
                tokio::task::spawn_blocking(move || match db.execute_cleanup(art_dir) {
                    Ok(rep) => {
                        let _ = tx.send(CoreEvent::CleanupReportLoaded(rep));
                        if let Ok(snap) = db.snapshot() {
                            let _ = tx.send(CoreEvent::LibraryUpdated(snap));
                        }
                        let gs = build_graph_state_from_db(&db, profile_id, local_radio, meta_settings);
                        let _ = tx.send(CoreEvent::GraphStateUpdated(gs));
                    }
                    Err(e) => {
                        let _ = tx.send(CoreEvent::Error(format!("cleanup failed: {e}")));
                    }
                });
            }
            CoreCommand::SaveTrackTags(edit) => {
                let db_path = match self.library.db().track_by_id(edit.track_id) {
                    Ok(Some(row)) => row.path,
                    Ok(None) => {
                        self.emit(CoreEvent::Error(format!(
                            "tag update rejected: unknown track_id {}",
                            edit.track_id
                        )));
                        return;
                    }
                    Err(e) => {
                        self.emit(CoreEvent::Error(format!("tag update failed: {e}")));
                        return;
                    }
                };
                let storage_roots: Vec<PathBuf> = match self.library.db().list_roots() {
                    Ok(roots) => roots.into_iter().map(|r| r.path).collect(),
                    Err(e) => {
                        self.emit(CoreEvent::Error(format!("tag update failed: {e}")));
                        return;
                    }
                };
                if let Err(e) = retrono_library::tag_editor::validate_tag_edit_path(
                    &edit.path,
                    &db_path,
                    &storage_roots,
                ) {
                    self.emit(CoreEvent::Error(format!("tag update rejected: {e}")));
                    return;
                }
                if edit.write_to_file {
                    if let Err(e) = retrono_library::tag_editor::write_tags_to_file_checked(
                        &edit,
                        &db_path,
                        &storage_roots,
                    ) {
                        self.emit(CoreEvent::Error(format!("file tag write failed: {e}")));
                        return;
                    }
                }
                let path = edit.path.clone();
                let track_id = edit.track_id;
                match self.library.db().apply_track_tag_edit(edit) {
                    Ok(()) => {
                        self.meta_resolver.invalidate(&path);
                        self.meta_resolver.invalidate(&db_path);
                        if let Ok(Some(row)) = self.library.db().track_by_id(track_id) {
                            let aid = row.album_id;
                            let _ = self.evt_tx.send(CoreEvent::TrackUpdated(row));
                            if let Ok(Some(summary)) = self.library.db().album_summary_by_id(aid) {
                                let _ = self.evt_tx.send(CoreEvent::AlbumSummaryUpdated(summary));
                            }
                        }
                        self.emit_graph_state();
                    }
                    Err(e) => self.emit(CoreEvent::Error(format!("tag update failed: {e}"))),
                }
            }
            CoreCommand::IdentifyAlbum(album_id) => {
                if self.metadata_settings.offline_mode {
                    self.emit(CoreEvent::AlbumIdentified {
                        album_id,
                        candidates: Vec::new(),
                    });
                    return;
                }
                let Ok(detail) = self.library.db().album_detail(album_id, None) else {
                    return;
                };
                let title = detail.summary.title;
                let artist = detail.summary.artist_name;
                let tx = self.evt_tx.clone();
                tokio::spawn(async move {
                    let candidates = fetch_mb_album_candidates(&artist, &title).await;
                    let _ = tx.send(CoreEvent::AlbumIdentified {
                        album_id,
                        candidates,
                    });
                });
            }
            CoreCommand::ApplyAlbumIdentification {
                album_id,
                title,
                artist,
                year,
                label,
            } => match self
                .library
                .db()
                .apply_album_identification(album_id, title, artist, year, label)
            {
                Ok(()) => {
                    if let Ok(detail) = self.library.db().album_detail(album_id, None) {
                        self.emit(CoreEvent::AlbumSummaryUpdated(detail.summary.clone()));
                        self.emit(CoreEvent::AlbumDetailLoaded(detail));
                    }
                }
                Err(e) => self.emit(CoreEvent::Error(format!("apply album id failed: {e}"))),
            },
            CoreCommand::SetShortcuts(bindings) => {
                if let Ok(json) = serde_json::to_string(&bindings) {
                    let _ = self.library.db().set_profile_pref(
                        self.active_profile_id,
                        "keybindings_json".into(),
                        json,
                    );
                }
                self.shortcuts = bindings.clone();
                self.emit(CoreEvent::ShortcutsUpdated(bindings));
            }
            CoreCommand::ResetShortcuts => {
                let defs = default_shortcuts();
                if let Ok(json) = serde_json::to_string(&defs) {
                    let _ = self.library.db().set_profile_pref(
                        self.active_profile_id,
                        "keybindings_json".into(),
                        json,
                    );
                }
                self.shortcuts = defs.clone();
                self.emit(CoreEvent::ShortcutsUpdated(defs));
            }
            CoreCommand::SetUiPrefs(prefs) => {
                if let Ok(json) = serde_json::to_string(&prefs) {
                    let _ = self.library.db().set_profile_pref(
                        self.active_profile_id,
                        "ui_prefs_json".into(),
                        json,
                    );
                }
                self.emit(CoreEvent::UiPrefsUpdated(prefs));
            }
        }
    }
}

fn playback_key(state: &PlaybackState) -> (Option<PathBuf>, bool, usize, u32, bool, Option<String>, usize) {
    (
        state.current_track.as_ref().map(|t| t.path.clone()),
        state.playing,
        state.queue_len,
        state.volume.to_bits(),
        state.muted,
        state.active_device.clone(),
        state.signal_path.stages.len(),
    )
}

const MAX_SLEEP_TIMER_MINS: u64 = 24 * 60;

fn compute_sleep_timer_end(mins: Option<u64>, now: Instant) -> Option<Instant> {
    let m = mins?;
    if m == 0 {
        return None;
    }
    let secs = m.min(MAX_SLEEP_TIMER_MINS).saturating_mul(60);
    now.checked_add(Duration::from_secs(secs))
}

fn has_parent_dir(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

fn resolve_safe_backup_dest(
    data_dir: &Path,
    custom_dest: Option<PathBuf>,
    ts: u64,
) -> CoreResult<PathBuf> {
    let backups_dir = data_dir.join("backups");
    std::fs::create_dir_all(&backups_dir)?;
    let canon_backups = std::fs::canonicalize(&backups_dir)?;

    let Some(raw) = custom_dest else {
        return Ok(canon_backups.join(format!("retrono-backup-{ts}.db")));
    };
    if has_parent_dir(&raw) {
        return Err(CoreError::Unsupported(
            "backup destination must not contain parent directory traversal ('..')".into(),
        ));
    }

    let candidate = if raw.is_absolute() {
        raw
    } else {
        canon_backups.join(raw)
    };

    if let Ok(meta) = std::fs::symlink_metadata(&candidate) {
        let canon_existing = std::fs::canonicalize(&candidate).map_err(|e| {
            CoreError::Unsupported(format!("invalid backup destination: {e}"))
        })?;
        if !canon_existing.starts_with(&canon_backups) {
            return Err(CoreError::Unsupported(
                "backup destination must reside strictly inside the backups directory".into(),
            ));
        }
        if meta.file_type().is_symlink() {
            return Err(CoreError::Unsupported(
                "backup destination must not be a symlink".into(),
            ));
        }
        if canon_existing.is_dir() {
            return Ok(canon_existing.join(format!("retrono-backup-{ts}.db")));
        }
        if canon_existing == canon_backups {
            return Ok(canon_backups.join(format!("retrono-backup-{ts}.db")));
        }
        return Ok(canon_existing);
    }

    let Some(parent) = candidate.parent() else {
        return Err(CoreError::Unsupported(
            "backup destination has no parent directory".into(),
        ));
    };
    let Some(file_name) = candidate.file_name() else {
        return Err(CoreError::Unsupported(
            "backup destination must specify a file name".into(),
        ));
    };
    if file_name.is_empty() || file_name == "." || file_name == ".." {
        return Err(CoreError::Unsupported(
            "backup destination has an invalid file name".into(),
        ));
    }

    // Walk up to the deepest existing ancestor to validate containment without following external paths.
    let mut existing = parent;
    let mut tail_components = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return Err(CoreError::Unsupported(
                "backup destination must reside strictly inside the backups directory".into(),
            ));
        };
        tail_components.push(name.to_os_string());
        let Some(next) = existing.parent() else {
            return Err(CoreError::Unsupported(
                "backup destination must reside strictly inside the backups directory".into(),
            ));
        };
        existing = next;
    }
    let canon_ancestor = std::fs::canonicalize(existing).map_err(|e| {
        CoreError::Unsupported(format!("invalid backup destination parent: {e}"))
    })?;
    if !canon_ancestor.starts_with(&canon_backups) {
        return Err(CoreError::Unsupported(
            "backup destination must reside strictly inside the backups directory".into(),
        ));
    }
    let mut resolved = canon_ancestor;
    for comp in tail_components.into_iter().rev() {
        resolved.push(comp);
    }
    resolved.push(file_name);
    if !resolved.starts_with(&canon_backups) || resolved == canon_backups {
        return Err(CoreError::Unsupported(
            "backup destination must reside strictly inside the backups directory".into(),
        ));
    }
    Ok(resolved)
}

fn resolve_safe_restore_src(data_dir: &Path, src: &Path) -> CoreResult<PathBuf> {
    if has_parent_dir(src) {
        return Err(CoreError::Unsupported(
            "restore path must not contain parent directory traversal ('..')".into(),
        ));
    }
    let backups_dir = data_dir.join("backups");
    let canon_backups = std::fs::canonicalize(&backups_dir).map_err(|_| {
        CoreError::Unsupported("backups directory does not exist".into())
    })?;
    let candidate = if src.is_absolute() {
        src.to_path_buf()
    } else {
        canon_backups.join(src)
    };
    let canon_src = std::fs::canonicalize(&candidate).map_err(|e| {
        CoreError::Unsupported(format!("cannot access backup file: {e}"))
    })?;
    if !canon_src.starts_with(&canon_backups) || canon_src == canon_backups {
        return Err(CoreError::Unsupported(
            "restore source must reside strictly inside the backups directory".into(),
        ));
    }
    if !std::fs::metadata(&canon_src).is_ok_and(|m| m.is_file()) {
        return Err(CoreError::Unsupported(
            "restore source must be a regular file".into(),
        ));
    }
    Ok(canon_src)
}

fn same_file_path(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return ca == cb;
    }
    #[cfg(windows)]
    {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn find_latest_backup(backups_dir: &Path) -> Option<BackupInfo> {
    let entries = std::fs::read_dir(backups_dir).ok()?;
    let mut best: Option<BackupInfo> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("db"))
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let created_epoch_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let candidate = BackupInfo {
            path,
            size_bytes: meta.len(),
            created_epoch_secs,
        };
        let is_newer = match &best {
            None => true,
            Some(prev) => {
                (candidate.created_epoch_secs, &candidate.path)
                    > (prev.created_epoch_secs, &prev.path)
            }
        };
        if is_newer {
            best = Some(candidate);
        }
    }
    best
}

struct LoadedProfilePrefs {
    play_actions: PlayActionPrefs,
    volume_leveling: VolumeLevelingConfig,
    crossfade_secs: f32,
    dsp_config: DspConfig,
    local_radio_enabled: bool,
    play_across_albums: bool,
    shuffle: bool,
    repeat: RepeatMode,
    ui_prefs: UiPrefs,
    shortcuts: Vec<ShortcutBinding>,
}

fn resolve_valid_profile_id(db: &SqliteStore) -> i64 {
    let saved = db
        .get_pref("active_profile_id")
        .ok()
        .flatten()
        .and_then(|s| s.parse::<i64>().ok());
    let profiles = db.list_profiles().unwrap_or_default();
    if let Some(id) = saved {
        if profiles.iter().any(|p| p.id == id) {
            return id;
        }
    }
    let fallback = profiles.first().map(|p| p.id).unwrap_or(1);
    let _ = db.set_pref("active_profile_id".into(), fallback.to_string());
    fallback
}

fn load_profile_prefs(db: &SqliteStore, profile_id: i64) -> LoadedProfilePrefs {
    let play_actions: PlayActionPrefs = db
        .get_profile_pref(profile_id, "play_actions_json")
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let target_lufs = db
        .get_profile_pref(profile_id, "volume_leveling_target_lufs")
        .ok()
        .flatten()
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(-30.0, -5.0))
        .unwrap_or(-14.0);
    let volume_leveling = db
        .get_profile_pref(profile_id, "volume_leveling_mode")
        .ok()
        .flatten()
        .map(|s| match s.as_str() {
            "track" => VolumeLevelingMode::Track,
            "album" => VolumeLevelingMode::Album,
            "auto" => VolumeLevelingMode::Auto,
            _ => VolumeLevelingMode::Off,
        })
        .map(|mode| VolumeLevelingConfig { mode, target_lufs })
        .unwrap_or(VolumeLevelingConfig {
            target_lufs,
            ..Default::default()
        });
    let crossfade_secs = db
        .get_profile_pref(profile_id, "crossfade_secs")
        .ok()
        .flatten()
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(0.0);
    let dsp_config: DspConfig = db
        .get_profile_pref(profile_id, "dsp_config_json")
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut local_radio_enabled = db
        .get_profile_pref(profile_id, "local_radio_enabled")
        .ok()
        .flatten()
        .is_some_and(|s| s == "1" || s == "true");
    let play_across_albums = db
        .get_profile_pref(profile_id, "play_across_albums")
        .ok()
        .flatten()
        .is_some_and(|s| s == "1" || s == "true");
    let mut shuffle = db
        .get_profile_pref(profile_id, "shuffle_enabled")
        .ok()
        .flatten()
        .is_some_and(|s| s == "1" || s == "true");
    if play_across_albums {
        local_radio_enabled = false;
        shuffle = false;
    } else if local_radio_enabled {
        shuffle = false;
    }
    let repeat = db
        .get_profile_pref(profile_id, "repeat_mode")
        .ok()
        .flatten()
        .map(|s| match s.as_str() {
            "all" => RepeatMode::All,
            "one" => RepeatMode::One,
            _ => RepeatMode::Off,
        })
        .unwrap_or(RepeatMode::Off);
    let ui_prefs: UiPrefs = db
        .get_profile_pref(profile_id, "ui_prefs_json")
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let shortcuts: Vec<ShortcutBinding> = db
        .get_profile_pref(profile_id, "keybindings_json")
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(|v: &Vec<ShortcutBinding>| !v.is_empty())
        .unwrap_or_else(default_shortcuts);
    LoadedProfilePrefs {
        play_actions,
        volume_leveling,
        crossfade_secs,
        dsp_config,
        local_radio_enabled,
        play_across_albums,
        shuffle,
        repeat,
        ui_prefs,
        shortcuts,
    }
}

fn build_user_state_from_db(
    db: &SqliteStore,
    profile_id: i64,
    play_actions: PlayActionPrefs,
) -> retrono_core::UserStateSnapshot {
    db.user_state_snapshot(profile_id, play_actions)
        .unwrap_or_default()
}

fn build_graph_state_from_db(
    db: &SqliteStore,
    profile_id: i64,
    local_radio_enabled: bool,
    metadata_settings: MetadataSettings,
) -> GraphStateSnapshot {
    GraphStateSnapshot {
        composers: db.list_composers().unwrap_or_default(),
        works: db.list_works().unwrap_or_default(),
        tags: db.list_tags().unwrap_or_default(),
        bookmarks: db.list_bookmarks().unwrap_or_default(),
        smart_playlists: db.list_smart_playlists(profile_id).unwrap_or_default(),
        radio_stations: db.list_radio_stations().unwrap_or_default(),
        daily_mixes: db.generate_daily_mixes(4).unwrap_or_default(),
        facets: db.focus_facets_summary().unwrap_or_default(),
        local_radio_enabled,
        metadata_settings,
    }
}

fn run_analysis_worker(
    db: SqliteStore,
    resolver: TrackMetaResolver,
    tx: flume::Sender<CoreEvent>,
    flag: Arc<AtomicBool>,
) {
    const FETCH_BATCH: usize = 256;
    const COMMIT_BATCH: usize = 48;

    let total = db.count_unanalyzed_tracks().unwrap_or(0);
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

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .saturating_sub(2)
        .clamp(1, 4);

    let mut failed_ids: HashSet<i64> = HashSet::new();
    let mut touched_albums: HashSet<i64> = HashSet::new();
    let mut done = 0u64;

    loop {
        let raw = db
            .list_unanalyzed_tracks(FETCH_BATCH + failed_ids.len())
            .unwrap_or_default();
        let batch: Vec<(i64, i64, PathBuf)> = raw
            .into_iter()
            .filter(|(tid, _, _)| !failed_ids.contains(tid))
            .take(FETCH_BATCH)
            .collect();
        if batch.is_empty() {
            break;
        }

        let work_idx = std::sync::atomic::AtomicUsize::new(0);
        let (res_tx, res_rx) = flume::bounded::<(i64, i64, PathBuf, Option<retrono_core::TrackAnalysis>)>(workers * 4);
        let batch_ref = &batch;
        let idx_ref = &work_idx;

        std::thread::scope(|s| {
            let n_threads = workers.min(batch_ref.len());
            for _ in 0..n_threads {
                let r_tx = res_tx.clone();
                s.spawn(move || {
                    let mut analyzer = retrono_library::analysis::TrackAnalyzer::new();
                    loop {
                        let i = idx_ref.fetch_add(1, Ordering::Relaxed);
                        let Some((tid, aid, path)) = batch_ref.get(i) else {
                            break;
                        };
                        let res = analyzer.analyze_file(*tid, path).ok();
                        if r_tx.send((*tid, *aid, path.clone(), res)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(res_tx);

            let mut commit_buf: Vec<retrono_core::TrackAnalysis> = Vec::with_capacity(COMMIT_BATCH);
            let mut commit_paths: Vec<PathBuf> = Vec::with_capacity(COMMIT_BATCH);
            for (tid, aid, path, res) in res_rx {
                match res {
                    Some(a) => {
                        commit_buf.push(a);
                        commit_paths.push(path);
                        touched_albums.insert(aid);
                    }
                    None => {
                        failed_ids.insert(tid);
                    }
                }
                done += 1;
                if commit_buf.len() >= COMMIT_BATCH {
                    if db.save_analysis_batch(std::mem::take(&mut commit_buf)).is_ok() {
                        for p in commit_paths.drain(..) {
                            resolver.invalidate(&p);
                        }
                    } else {
                        commit_paths.clear();
                    }
                    let _ = tx.send(CoreEvent::AnalysisProgress {
                        analyzing: true,
                        analyzed: done.min(total),
                        total,
                    });
                } else if done % 8 == 0 || done >= total {
                    let _ = tx.send(CoreEvent::AnalysisProgress {
                        analyzing: true,
                        analyzed: done.min(total),
                        total,
                    });
                }
            }
            if !commit_buf.is_empty() {
                if db.save_analysis_batch(commit_buf).is_ok() {
                    for p in commit_paths {
                        resolver.invalidate(&p);
                    }
                }
            }
        });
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
        analyzed: done.min(total),
        total,
    });
}

async fn fetch_mb_album_candidates(
    artist: &str,
    album: &str,
) -> Vec<AlbumIdentificationCandidate> {
    let q = format!("release:\"{album}\" AND artist:\"{artist}\"");
    let encoded: String = q
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    let url = format!("https://musicbrainz.org/ws/2/release/?query={encoded}&fmt=json&limit=5");
    let Ok(client) = reqwest::Client::builder()
        .user_agent(concat!("retrono/", env!("CARGO_PKG_VERSION"), " (https://github.com/chiay/retrono)"))
        .timeout(Duration::from_secs(10))
        .build()
    else {
        return Vec::new();
    };
    let Ok(resp) = client.get(url).send().await else {
        return Vec::new();
    };
    let Ok(body) = resp.text().await else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) else {
        return Vec::new();
    };
    json.get("releases")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|r| {
                    let mbid = r.get("id")?.as_str()?.to_string();
                    let title = r.get("title")?.as_str()?.to_string();
                    let artist = r
                        .get("artist-credit")
                        .and_then(|ac| ac.as_array())
                        .and_then(|a| a.first())
                        .and_then(|e| e.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown Artist")
                        .to_string();
                    let year = r
                        .get("date")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.get(0..4))
                        .and_then(|s| s.parse::<i32>().ok());
                    let label = r
                        .get("label-info")
                        .and_then(|v| v.as_array())
                        .and_then(|a| a.first())
                        .and_then(|e| e.get("label"))
                        .and_then(|l| l.get("name"))
                        .and_then(|v| v.as_str())
                        .map(String::from);
                    let track_count = r
                        .get("track-count")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32;
                    let score = r.get("score").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                    Some(AlbumIdentificationCandidate {
                        mbid,
                        title,
                        artist,
                        year,
                        label,
                        track_count,
                        score,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn default_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("retrono")
}

/// Resolve runtime data directory, keeping 100% of files inside `<exe_dir>/data` in portable mode.
pub fn resolve_data_dir(explicit: Option<PathBuf>, force_portable: bool) -> (PathBuf, bool) {
    if let Some(dir) = explicit {
        if force_portable {
            let _ = ensure_portable_subdirs(&dir);
        }
        return (dir, force_portable);
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let marker_present = exe_dir.as_ref().is_some_and(|d| {
        d.join("portable.marker").exists() || d.join("retrono.portable").exists()
    });
    if force_portable || marker_present {
        let base = exe_dir
            .unwrap_or_else(|| PathBuf::from("."))
            .join("data");
        let _ = ensure_portable_subdirs(&base);
        return (base, true);
    }
    (default_data_dir(), false)
}

fn ensure_portable_subdirs(base: &Path) -> std::io::Result<()> {
    for sub in ["", "artwork", "backups", "tmp"] {
        std::fs::create_dir_all(if sub.is_empty() {
            base.to_path_buf()
        } else {
            base.join(sub)
        })?;
    }
    Ok(())
}

pub fn connect_remote(addr: &str) -> CoreResult<CoreHandle> {
    connect_remote_with_auth(addr, None)
}

pub fn connect_remote_with_auth(addr: &str, auth_token: Option<String>) -> CoreResult<CoreHandle> {
    let (cmd_tx, evt_rx) = retrono_transport::connect_remote_with_auth(addr, auth_token)?;
    Ok(CoreHandle {
        cmd_tx,
        evt_rx,
        initial_ui_prefs: UiPrefs::default(),
        shutdown_tx: None,
    })
}

pub fn start_embedded() -> CoreHandle {
    let (data_dir, is_portable) = resolve_data_dir(None, false);
    start_embedded_with_options(data_dir, is_portable)
}

pub fn start_embedded_with_options(data_dir: PathBuf, is_portable: bool) -> CoreHandle {
    let cfg = ServerConfig {
        data_dir: data_dir.clone(),
        is_portable,
        enable_network_listeners: true,
        mode_label: if is_portable {
            "Portable".into()
        } else {
            "Embedded".into()
        },
        ..Default::default()
    };
    start_with_config(cfg).map(|h| h.core).unwrap_or_else(|_| {
        start_embedded_in(data_dir)
    })
}

pub fn start_embedded_in(data_dir: PathBuf) -> CoreHandle {
    let cfg = ServerConfig {
        data_dir,
        is_portable: false,
        enable_network_listeners: false,
        mode_label: "Embedded".into(),
        ..Default::default()
    };
    start_with_config(cfg).expect("embedded core failed").core
}

#[cfg(test)]
fn start_embedded_in_with_backend(
    data_dir: PathBuf,
    backend_factory: retrono_audio::BackendFactory,
) -> CoreHandle {
    let cfg = ServerConfig {
        data_dir,
        is_portable: false,
        enable_network_listeners: false,
        mode_label: "Embedded".into(),
        backend_factory: Some(backend_factory),
        ..Default::default()
    };
    start_with_config(cfg).expect("embedded core failed").core
}

pub fn start_headless(cfg: ServerConfig) -> CoreResult<HeadlessServer> {
    start_with_config(cfg)
}

fn start_with_config(cfg: ServerConfig) -> CoreResult<HeadlessServer> {
    if cfg.enable_network_listeners
        && !cfg.bind_ip.is_loopback()
        && cfg
            .auth_token
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        return Err(CoreError::Backend(
            "binding network listeners to a non-loopback address requires an auth token (--auth-token or RETRONO_AUTH_TOKEN)"
                .into(),
        ));
    }
    let normalized_auth_token = cfg
        .auth_token
        .clone()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    let allowed_origins = cfg.allowed_origins.clone();
    let (cmd_tx, cmd_rx) = flume::unbounded();
    let (evt_tx, evt_rx) = flume::unbounded();
    let (shutdown_tx, shutdown_rx) = flume::bounded::<flume::Sender<()>>(1);
    let (ready_tx, ready_rx) = flume::bounded::<(
        Option<SocketAddr>,
        Option<SocketAddr>,
        Option<SocketAddr>,
        Option<SocketAddr>,
        UiPrefs,
    )>(1);
    let cmd_tx_c = cmd_tx.clone();
    let evt_tx_c = evt_tx.clone();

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
                let (radio_stream_tx, radio_stream_rx) =
                    flume::bounded::<(u64, PathBuf, Box<dyn retrono_core::AudioDecoder>)>(4);
                let (restore_done_tx, restore_done_rx) =
                    flume::bounded::<Result<PathBuf, String>>(4);
                let (evt_bcast, _) = broadcast::channel::<CoreEvent>(256);
                let mut core = CoreRuntime::new(
                    cfg.data_dir,
                    cfg.is_portable,
                    cfg.network.clone(),
                    cfg.mode_label.clone(),
                    evt_tx_c.clone(),
                    playback_tx,
                    radio_stream_tx,
                    evt_bcast.clone(),
                    restore_done_tx,
                );
                #[cfg(test)]
                if let Some(factory) = cfg.backend_factory {
                    core.audio.set_backend_factory(factory);
                }

                if core
                    .library
                    .db()
                    .get_pref("artwork_rescan_pending")
                    .ok()
                    .flatten()
                    .as_deref()
                    == Some("1")
                {
                    let _ = core
                        .library
                        .db()
                        .set_pref("artwork_rescan_pending".into(), "0".into());
                    core.spawn_scan();
                }

                let mut orat_srv: Option<OratRemoteServer> = None;
                let mut ws_srv: Option<WsRpcServer> = None;
                let mut orat_addr = None;
                let mut slim_addr = None;
                let mut slim_http_addr = None;
                let mut ws_addr = None;

                if cfg.enable_network_listeners {
                    let refresh_tx = cmd_tx_c.clone();
                    let on_ep_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                        let _ = refresh_tx.send(CoreCommand::RefreshNetworkEndpoints);
                    });
                    if cfg.network.slimproto_enabled {
                        if let Ok((ctrl_a, http_a)) = core.transport.lock().unwrap().start_slimproto(
                            cfg.bind_ip,
                            cfg.network.slimproto_port,
                            cfg.slimproto_http_port,
                            on_ep_change.clone(),
                        ) {
                            slim_addr = Some(ctrl_a);
                            slim_http_addr = Some(http_a);
                            core.server_status.slimproto_listening = Some(ctrl_a.to_string());
                        }
                    }

                    let shared_init = core.shared.clone();
                    let init_fn: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync> = Arc::new(move || {
                        let mut out = vec![
                            CoreEvent::PlaybackUpdated(shared_init.playback.lock().unwrap().clone()),
                            CoreEvent::QueueUpdated(shared_init.queue.lock().unwrap().clone()),
                            CoreEvent::ZonesUpdated(shared_init.zones.lock().unwrap().clone()),
                            CoreEvent::UiPrefsUpdated(*shared_init.ui_prefs.lock().unwrap()),
                        ];
                        if let Ok(snap) = shared_init.db.snapshot() {
                            out.push(CoreEvent::LibraryUpdated(snap));
                        }
                        out
                    });
                    let shared_resync = core.shared.clone();
                    let resync_fn: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync> = Arc::new(move || {
                        vec![
                            CoreEvent::PlaybackUpdated(shared_resync.playback.lock().unwrap().clone()),
                            CoreEvent::QueueUpdated(shared_resync.queue.lock().unwrap().clone()),
                            CoreEvent::ZonesUpdated(shared_resync.zones.lock().unwrap().clone()),
                            CoreEvent::UiPrefsUpdated(*shared_resync.ui_prefs.lock().unwrap()),
                        ]
                    });
                    let bind_orat = SocketAddr::new(cfg.bind_ip, cfg.network.orat_port);
                    if let Ok(srv) = OratRemoteServer::start_with_auth(
                        bind_orat,
                        cmd_tx_c.clone(),
                        evt_bcast.clone(),
                        init_fn,
                        resync_fn,
                        normalized_auth_token.clone(),
                    ) {
                        orat_addr = Some(srv.addr());
                        core.server_status.orat_listening = Some(srv.addr().to_string());
                        if cfg.network.mdns_enabled {
                            let _ = core.transport.lock().unwrap().enable_mdns(
                                &cfg.network.server_name,
                                srv.addr().port(),
                                on_ep_change,
                            );
                        }
                        orat_srv = Some(srv);
                    }

                    if cfg.network.ws_rpc_enabled {
                        let shared_rpc = core.shared.clone();
                        let s_pb = shared_rpc.clone();
                        let s_z = shared_rpc.clone();
                        let s_q = shared_rpc.clone();
                        let s_st = shared_rpc.clone();
                        let s_sr = shared_rpc;
                        let provider = RpcStateProvider {
                            playback: Arc::new(move || s_pb.playback.lock().unwrap().clone()),
                            zones: Arc::new(move || s_z.zones.lock().unwrap().clone()),
                            queue: Arc::new(move || s_q.queue.lock().unwrap().clone()),
                            stats: Arc::new(move || s_st.db.stats().unwrap_or_default()),
                            search: Arc::new(move |q| s_sr.db.search(q, 20).ok()),
                        };
                        let bind_ws = SocketAddr::new(cfg.bind_ip, cfg.network.ws_rpc_port);
                        let ws_cfg = WsRpcConfig {
                            bind_addr: bind_ws,
                            auth_token: normalized_auth_token.clone(),
                            allowed_origins: allowed_origins.clone(),
                            max_connections: ws_rpc::DEFAULT_MAX_CONNECTIONS,
                        };
                        if let Ok(srv) = WsRpcServer::start_with_config(
                            ws_cfg,
                            cmd_tx_c.clone(),
                            provider,
                            evt_bcast.clone(),
                        ) {
                            ws_addr = Some(srv.addr());
                            core.server_status.ws_rpc_listening = Some(srv.addr().to_string());
                            ws_srv = Some(srv);
                        }
                    }
                }

                core.emit_queue();
                core.emit_dsp();
                core.emit_zones();
                core.emit_network_status();
                core.emit(CoreEvent::ShortcutsUpdated(core.shortcuts.clone()));
                let initial_ui_prefs = *core.shared.ui_prefs.lock().unwrap();
                core.emit(CoreEvent::UiPrefsUpdated(initial_ui_prefs));
                let mut init_state = core.audio.state();
                core.meta_resolver.enrich(&mut init_state);
                core.emit(CoreEvent::PlaybackUpdated(init_state));
                let _ = ready_tx.send((
                    orat_addr,
                    slim_addr,
                    slim_http_addr,
                    ws_addr,
                    initial_ui_prefs,
                ));

                // Emit heavy startup snapshots asynchronously so core startup never blocks.
                {
                    let db = core.library.db().clone();
                    let tx = evt_tx_c.clone();
                    let opra = core.opra_catalog.clone();
                    let backups_dir = core.data_dir.join("backups");
                    let profile_id = core.active_profile_id;
                    let local_radio = core.local_radio_enabled;
                    let meta_settings = core.metadata_settings.clone();
                    let play_actions = *core.play_actions.lock().unwrap();
                    let cmd_dev = cmd_tx_c.clone();
                    tokio::task::spawn_blocking(move || {
                        let _ = cmd_dev.send(CoreCommand::RefreshDevices);
                        if let Some(info) = find_latest_backup(&backups_dir) {
                            let _ = tx.send(CoreEvent::BackupCompleted(info));
                        }
                        if let Ok(snap) = db.snapshot() {
                            let _ = tx.send(CoreEvent::LibraryUpdated(snap));
                        }
                        let us = build_user_state_from_db(&db, profile_id, play_actions);
                        let _ = tx.send(CoreEvent::UserStateUpdated(us));
                        {
                            let cat = opra.lock().unwrap();
                            let _ = tx.send(CoreEvent::OpraCatalogUpdated {
                                syncing: false,
                                total: cat.len(),
                                results: search_opra(&cat, "", 40),
                            });
                        }
                        let gs = build_graph_state_from_db(&db, profile_id, local_radio, meta_settings);
                        let _ = tx.send(CoreEvent::GraphStateUpdated(gs));
                    });
                }

                let mut tick = tokio::time::interval(Duration::from_millis(250));
                loop {
                    tokio::select! {
                        Ok(ack) = shutdown_rx.recv_async() => {
                            while let Ok(cmd) = cmd_rx.try_recv() {
                                core.handle(cmd);
                            }
                            core.flush_dsp_if_dirty();
                            let _ = core.library.db().flush();
                            let _ = ack.send(());
                            break;
                        }
                        cmd = cmd_rx.recv_async() => match cmd {
                            Ok(cmd) => core.handle(cmd),
                            Err(_) => break,
                        },
                        pb = playback_rx.recv_async() => {
                            if let Ok(mut state) = pb {
                                core.on_track_active(&state);
                                core.meta_resolver.enrich(&mut state);
                                core.last_full_playback_key = Some(playback_key(&state));
                                core.emit(CoreEvent::PlaybackUpdated(state));
                            }
                        }
                        rs = radio_stream_rx.recv_async() => {
                            if let Ok((stream_gen, display_path, dec)) = rs {
                                if stream_gen == core.radio_gen.load(Ordering::Acquire) {
                                    core.audio.open_stream(display_path, dec);
                                    core.emit_queue();
                                }
                            }
                        }
                        res = restore_done_rx.recv_async() => {
                            if let Ok(outcome) = res {
                                match outcome {
                                    Ok(src) => core.reload_after_restore(src),
                                    Err(msg) => core.emit(CoreEvent::Error(msg)),
                                }
                            }
                        }
                        _ = tick.tick() => {
                            if core.dsp_dirty_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(200)) {
                                core.flush_dsp_if_dirty();
                            }
                            if let Some(ref srv) = orat_srv {
                                let count = srv.connected_clients();
                                if count != core.server_status.connected_clients {
                                    core.server_status.connected_clients = count;
                                    core.emit_network_status();
                                }
                            }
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
                                let key = playback_key(&state);
                                if core.last_full_playback_key.as_ref() == Some(&key) {
                                    core.emit(CoreEvent::PlaybackPositionUpdated {
                                        position_secs: state.position_secs,
                                        processing_speed: state.signal_path.processing_speed,
                                        clipping: state.signal_path.clipping,
                                    });
                                } else {
                                    core.on_track_active(&state);
                                    core.meta_resolver.enrich(&mut state);
                                    core.last_full_playback_key = Some(playback_key(&state));
                                    core.emit(CoreEvent::PlaybackUpdated(state));
                                }
                            }
                        }
                    }
                }
                core.flush_dsp_if_dirty();
                let _ = core.library.db().flush();
                if let Some(mut s) = ws_srv {
                    s.shutdown();
                }
                if let Some(mut s) = orat_srv {
                    s.shutdown();
                }
                core.transport.lock().unwrap().shutdown();
            });
        })
        .expect("failed to spawn core thread");

    let (orat_addr, slimproto_addr, slimproto_http_addr, ws_rpc_addr, initial_ui_prefs) = ready_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or((None, None, None, None, UiPrefs::default()));

    Ok(HeadlessServer {
        core: CoreHandle {
            cmd_tx,
            evt_rx,
            initial_ui_prefs,
            shutdown_tx: Some(shutdown_tx.clone()),
        },
        orat_addr,
        slimproto_addr,
        slimproto_http_addr,
        ws_rpc_addr,
        shutdown_tx,
    })
}

const MAX_RADIO_BUF_BYTES: usize = 4 * 1024 * 1024;
const MAX_PLAYLIST_BYTES: usize = 1024 * 1024;
const MAX_RADIO_REDIRECTS: usize = 5;

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            let is_this_net = o[0] == 0;
            let is_cgnat = o[0] == 100 && (64..=127).contains(&o[1]);
            let is_benchmark = o[0] == 198 && (o[1] == 18 || o[1] == 19);
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || is_this_net
                || is_cgnat
                || is_benchmark
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_ip(IpAddr::V4(mapped));
            }
            let segs = v6.segments();
            let is_ula = (segs[0] & 0xfe00) == 0xfc00;
            let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_ula
                || is_link_local
        }
    }
}

fn validate_public_http_url_syntax_and_host(
    raw: &str,
) -> Result<(reqwest::Url, String, u16, bool), String> {
    let url = reqwest::Url::parse(raw.trim())
        .map_err(|e| format!("invalid stream URL: {e}"))?;
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(format!("disallowed URL scheme: {other}")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("stream URL must not contain credentials".into());
    }
    let Some(raw_host) = url.host_str() else {
        return Err("stream URL is missing a host".into());
    };
    let host_unbracketed = raw_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    let host_trimmed = host_unbracketed.trim_end_matches('.');
    if host_trimmed.is_empty() {
        return Err("stream URL has an empty host".into());
    }
    if host_trimmed == "localhost"
        || host_trimmed.ends_with(".localhost")
        || host_trimmed.ends_with(".local")
        || host_trimmed.ends_with(".internal")
    {
        return Err(format!("blocked private/local hostname: {host_trimmed}"));
    }
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "stream URL has no known port".to_string())?;
    if let Ok(ip) = host_trimmed.parse::<IpAddr>() {
        if is_forbidden_ip(ip) {
            return Err(format!("blocked non-public IP address: {ip}"));
        }
        return Ok((url, host_trimmed.to_string(), port, true));
    }
    Ok((url, host_trimmed.to_string(), port, false))
}

#[allow(dead_code)]
fn validate_public_http_url(raw: &str) -> Result<reqwest::Url, String> {
    use std::net::ToSocketAddrs;
    let (url, host, port, is_ip_literal) = validate_public_http_url_syntax_and_host(raw)?;
    if is_ip_literal {
        return Ok(url);
    }
    let addrs = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("failed to resolve host '{host}': {e}"))?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if is_forbidden_ip(addr.ip()) {
            return Err(format!(
                "host '{host}' resolved to non-public IP address: {}",
                addr.ip()
            ));
        }
    }
    if !saw_any {
        return Err(format!("host '{host}' did not resolve to any IP address"));
    }
    Ok(url)
}

async fn validate_public_http_url_async(raw: &str) -> Result<reqwest::Url, String> {
    let (url, host, port, is_ip_literal) = validate_public_http_url_syntax_and_host(raw)?;
    if is_ip_literal {
        return Ok(url);
    }
    let addrs = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| format!("failed to resolve host '{host}': {e}"))?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if is_forbidden_ip(addr.ip()) {
            return Err(format!(
                "host '{host}' resolved to non-public IP address: {}",
                addr.ip()
            ));
        }
    }
    if !saw_any {
        return Err(format!("host '{host}' did not resolve to any IP address"));
    }
    Ok(url)
}

fn radio_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_RADIO_REDIRECTS {
            return attempt.error(format!(
                "too many radio stream redirects (max {MAX_RADIO_REDIRECTS})"
            ));
        }
        if let Err(reason) = validate_public_http_url(attempt.url().as_str()) {
            return attempt.error(format!("blocked radio redirect: {reason}"));
        }
        attempt.follow()
    })
}

struct ChannelReader {
    rx: flume::Receiver<Result<Vec<u8>, String>>,
    buf_bytes: Arc<std::sync::atomic::AtomicUsize>,
    cancel: Arc<AtomicBool>,
    buf: Vec<u8>,
    pos: usize,
}

impl std::io::Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.buf.len() {
            loop {
                if self.cancel.load(Ordering::Acquire) {
                    return Ok(0);
                }
                match self.rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(Ok(chunk)) => {
                        let len = chunk.len();
                        let _ = self.buf_bytes.try_update(
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                            |v| Some(v.saturating_sub(len)),
                        );
                        self.buf = chunk;
                        self.pos = 0;
                        break;
                    }
                    Ok(Err(err)) => {
                        return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, err));
                    }
                    Err(flume::RecvTimeoutError::Timeout) => continue,
                    Err(flume::RecvTimeoutError::Disconnected) => return Ok(0),
                }
            }
        }
        let n = (self.buf.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn extract_playlist_url(body: &str) -> Option<String> {
    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.split_once('=').and_then(|(k, v)| {
            k.trim().to_ascii_lowercase().starts_with("file").then_some(v.trim())
        }) {
            if rest.starts_with("http://") || rest.starts_with("https://") {
                return Some(rest.to_string());
            }
        } else if let Some(loc_start) = line.to_ascii_lowercase().find("<location>") {
            let after = &line[loc_start + "<location>".len()..];
            if let Some(loc_end) = after.to_ascii_lowercase().find("</location>") {
                let candidate = after[..loc_end].trim();
                if candidate.starts_with("http://") || candidate.starts_with("https://") {
                    return Some(candidate.to_string());
                }
            }
        } else if line.starts_with("http://") || line.starts_with("https://") {
            return Some(line.to_string());
        }
    }
    None
}

fn is_playlist_content_type(ct: &str) -> bool {
    let lower = ct.to_ascii_lowercase();
    lower.contains("mpegurl") || lower.contains("x-scpls") || lower.contains("xspf")
}

fn is_playlist_url(url: &str) -> bool {
    let path = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    path.ends_with(".m3u")
        || path.ends_with(".m3u8")
        || path.ends_with(".pls")
        || path.ends_with(".xspf")
}

fn ext_hint_from_codec(codec: &str, ct: &str) -> Option<&'static str> {
    let c = codec.to_ascii_uppercase();
    let ct_l = ct.to_ascii_lowercase();
    if ct_l.contains("flac") || c.contains("FLAC") {
        Some("flac")
    } else if ct_l.contains("mpeg") || ct_l.contains("mp3") || c.contains("MP3") {
        Some("mp3")
    } else if ct_l.contains("ogg") || ct_l.contains("opus") || c.contains("OGG") || c.contains("OPUS") {
        Some("ogg")
    } else if ct_l.contains("aac") || ct_l.contains("mp4") || c.contains("AAC") {
        Some("aac")
    } else if ct_l.contains("wav") || c.contains("WAV") {
        Some("wav")
    } else {
        None
    }
}

async fn start_radio_stream(
    client: reqwest::Client,
    stream_gen: u64,
    cancel: Arc<AtomicBool>,
    station: RadioStation,
    stream_tx: flume::Sender<(u64, PathBuf, Box<dyn retrono_core::AudioDecoder>)>,
) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }

    let initial_url = validate_public_http_url_async(&station.stream_url).await?;
    let mut url = initial_url.as_str().to_string();
    let mut resp = client
        .get(initial_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;

    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }

    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    if is_playlist_url(&url) || is_playlist_content_type(&ct) {
        if resp
            .content_length()
            .is_some_and(|len| len > MAX_PLAYLIST_BYTES as u64)
        {
            return Err("playlist response exceeded maximum allowed size (1 MiB)".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            if body.len().saturating_add(chunk.len()) > MAX_PLAYLIST_BYTES {
                return Err("playlist response exceeded maximum allowed size (1 MiB)".into());
            }
            body.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&body);
        url = extract_playlist_url(&text)
            .ok_or_else(|| "playlist contained no playable HTTP stream URL".to_string())?;
        let next_url = validate_public_http_url_async(&url)
            .await
            .map_err(|e| format!("blocked playlist stream URL: {e}"))?;
        resp = client
            .get(next_url)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;
    }

    let final_ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
        .filter(|s| !s.is_empty());
    let ext_hint = ext_hint_from_codec(&station.codec, final_ct.as_deref().unwrap_or(""));

    let (chunk_tx, chunk_rx) = flume::bounded::<Result<Vec<u8>, String>>(64);
    let buf_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let buf_bytes_prod = buf_bytes.clone();
    let cancel_prod = cancel.clone();
    tokio::spawn(async move {
        loop {
            if cancel_prod.load(Ordering::Acquire) {
                break;
            }
            while buf_bytes_prod.load(Ordering::Acquire) >= MAX_RADIO_BUF_BYTES {
                if cancel_prod.load(Ordering::Acquire) || chunk_tx.is_disconnected() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            match resp.chunk().await {
                Ok(Some(bytes)) => {
                    if bytes.is_empty() {
                        continue;
                    }
                    let len = bytes.len();
                    buf_bytes_prod.fetch_add(len, Ordering::AcqRel);
                    if chunk_tx.send_async(Ok(bytes.to_vec())).await.is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    let _ = chunk_tx.send_async(Err(err.to_string())).await;
                    break;
                }
            }
        }
    });

    let display_path = PathBuf::from(format!("radio://{}", station.name));
    let probe_path = display_path.clone();
    let cancel_reader = cancel.clone();
    let dec = tokio::task::spawn_blocking(move || {
        retrono_audio::decoder::symphonia_dec::SymphoniaDecoder::open_reader(
            Box::new(ChannelReader {
                rx: chunk_rx,
                buf_bytes,
                cancel: cancel_reader,
                buf: Vec::new(),
                pos: 0,
            }),
            ext_hint,
            final_ct.as_deref(),
            &probe_path,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }

    stream_tx
        .send_async((stream_gen, display_path, Box::new(dec)))
        .await
        .map_err(|_| "core runtime closed".to_string())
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
        for _ in 0..20 {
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
            bitrate_kbps: None,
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
                waveform: Arc::from([]),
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
                waveform: Arc::from([]),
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

    #[test]
    fn zone_transfer_hands_off_track_position_and_queue() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_m6_xfer_{nanos}"));
        let track1 = dir.join("t1.wav");
        let track2 = dir.join("t2.wav");
        let track3 = dir.join("t3.wav");
        std::fs::create_dir_all(&dir).unwrap();
        let write_1s_wav = |path: &Path| {
            let sr = 44_100u32;
            let samples = sr as usize; // 1.0s mono 16-bit
            let data_bytes = (samples * 2) as u32;
            let mut wav = Vec::with_capacity(44 + data_bytes as usize);
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&sr.to_le_bytes());
            wav.extend_from_slice(&(sr * 2).to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&data_bytes.to_le_bytes());
            wav.resize(44 + data_bytes as usize, 0);
            std::fs::write(path, wav).unwrap();
        };
        write_1s_wav(&track1);
        write_1s_wav(&track2);
        write_1s_wav(&track3);

        let (playback_tx, _playback_rx) = flume::bounded::<PlaybackState>(64);
        let (radio_stream_tx, _radio_stream_rx) =
            flume::bounded::<(u64, PathBuf, Box<dyn retrono_core::AudioDecoder>)>(4);
        let (evt_tx, _evt_rx) = flume::unbounded::<CoreEvent>();
        let (restore_done_tx, _restore_done_rx) = flume::bounded::<Result<PathBuf, String>>(4);
        let (evt_bcast, _) = broadcast::channel::<CoreEvent>(64);
        let mut core = CoreRuntime::new(
            dir.join("data"),
            true,
            NetworkSettings::default(),
            "Test".into(),
            evt_tx,
            playback_tx,
            radio_stream_tx,
            evt_bcast,
            restore_done_tx,
        );
        core.transport.lock().unwrap().register_endpoint(retrono_core::NetworkEndpoint {
            id: "zone-b".into(),
            name: "Zone B".into(),
            kind: EndpointKind::Orat,
            host: "127.0.0.1".into(),
            control_port: 19999,
            audio_port: 19998,
            capabilities: Default::default(),
            online: true,
        });
        core.sync_discovered_zones();

        // Keep Zone A actively on track1 while exercising transfer handoff (LoopbackSink drains instantaneously).
        core.audio
            .set_backend_factory(Arc::new(|| Box::new(retrono_audio::output::LoopbackSink::new().0)));
        if let Some(zb) = core.zone_engines.get_mut("zone-b") {
            zb.set_backend_factory(Arc::new(|| Box::new(retrono_audio::output::LoopbackSink::new().0)));
        }

        core.audio.open_files(vec![track1.clone(), track2.clone(), track3.clone()]);
        core.audio.toggle_play_pause();
        core.audio.seek(0.25);
        std::thread::sleep(Duration::from_millis(40));

        core.transfer_zone("local", "zone-b");
        assert_eq!(core.active_zone_id, "zone-b");
        let (_, cur_b, up_b) = core.audio.queue_paths();
        assert_eq!(cur_b, Some(track1));
        assert_eq!(up_b, vec![track2, track3]);
        assert!(core.zone_engines["local"].queue_paths().1.is_none(), "Zone A should stop after transfer");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn headless_remote_core_and_ws_json_rpc_roundtrip() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_m6_srv_{nanos}"));
        let cfg = ServerConfig {
            data_dir: dir.clone(),
            is_portable: false,
            bind_ip: "127.0.0.1".parse().unwrap(),
            slimproto_http_port: 0,
            network: NetworkSettings {
                server_name: "Test Headless".into(),
                orat_port: 0,
                slimproto_enabled: true,
                slimproto_port: 0,
                ws_rpc_enabled: true,
                ws_rpc_port: 0,
                mdns_enabled: false,
                remote_core_addr: None,
            },
            enable_network_listeners: true,
            mode_label: "Headless".into(),
            auth_token: None,
            allowed_origins: Vec::new(),
            backend_factory: None,
        };
        let srv = start_headless(cfg).unwrap();
        let orat_addr = srv.orat_addr.expect("ORAT remote server should bind");
        let ws_addr = srv.ws_rpc_addr.expect("WS RPC server should bind");

        let expected_ui_prefs = UiPrefs {
            theme_mode: retrono_core::ThemeMode::Light,
            sidebar_collapsed: Some(true),
        };
        srv.core
            .cmd_tx
            .send(CoreCommand::SetUiPrefs(expected_ui_prefs))
            .unwrap();
        let pref_deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_server_pref = false;
        while Instant::now() < pref_deadline {
            if let Ok(CoreEvent::UiPrefsUpdated(p)) =
                srv.core.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                if p == expected_ui_prefs {
                    saw_server_pref = true;
                    break;
                }
            }
        }
        assert!(saw_server_pref, "server should apply SetUiPrefs");

        // 1. Remote client round-trip via ORAT TCP control.
        let remote = connect_remote(&orat_addr.to_string()).unwrap();
        remote.cmd_tx.send(CoreCommand::SetVolume(0.42)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_vol = false;
        let mut saw_remote_ui_prefs = false;
        while Instant::now() < deadline && (!saw_vol || !saw_remote_ui_prefs) {
            match remote.evt_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(CoreEvent::PlaybackUpdated(st)) if (st.volume - 0.42).abs() < 0.01 => {
                    saw_vol = true;
                }
                Ok(CoreEvent::UiPrefsUpdated(p)) if p == expected_ui_prefs => {
                    saw_remote_ui_prefs = true;
                }
                _ => {}
            }
        }
        assert!(saw_vol, "remote client should observe updated volume");
        assert!(
            saw_remote_ui_prefs,
            "remote client should receive initial UiPrefsUpdated on connect"
        );

        // 2. WebSocket JSON-RPC round-trip + subscribe notification.
        let url = format!("ws://{ws_addr}");
        let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        ws.send(Message::Text(
            r#"{"jsonrpc":"2.0","id":1,"method":"zones.list"}"#.into(),
        ))
        .await
        .unwrap();
        let msg = ws.next().await.unwrap().unwrap();
        let v: serde_json::Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        assert_eq!(v["id"], 1);
        assert!(v["result"]["zones"].is_array());

        ws.send(Message::Text(
            r#"{"jsonrpc":"2.0","id":2,"method":"subscribe"}"#.into(),
        ))
        .await
        .unwrap();
        let _ = ws.next().await.unwrap().unwrap();

        ws.send(Message::Text(
            r#"{"jsonrpc":"2.0","id":3,"method":"transport.set_volume","params":{"volume":0.66}}"#
                .into(),
        ))
        .await
        .unwrap();
        let mut saw_notif = false;
        for _ in 0..8 {
            if let Ok(Some(Ok(m))) =
                tokio::time::timeout(Duration::from_millis(400), ws.next()).await
            {
                if let Ok(txt) = m.to_text() {
                    if txt.contains("playback.updated") && txt.contains("0.66") {
                        saw_notif = true;
                        break;
                    }
                }
            }
        }
        assert!(saw_notif, "expected WS JSON-RPC playback.updated notification");

        srv.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn portable_mode_keeps_all_files_strictly_inside_single_folder() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let portable_dir = std::env::temp_dir().join(format!("retrono_m7_portable_{nanos}"));
        let data_dir = portable_dir.join("data");
        let (resolved, is_portable) = resolve_data_dir(Some(data_dir.clone()), true);
        assert!(is_portable);
        assert_eq!(resolved, data_dir);
        assert!(data_dir.join("artwork").is_dir());
        assert!(data_dir.join("backups").is_dir());
        assert!(data_dir.join("tmp").is_dir());

        let handle = start_embedded_in(data_dir.clone());
        handle.cmd_tx.send(CoreCommand::BackupDatabase(None)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut bkp_path = None;
        while Instant::now() < deadline {
            if let Ok(CoreEvent::BackupCompleted(info)) =
                handle.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                bkp_path = Some(info.path);
                break;
            }
        }
        let bkp = bkp_path.expect("backup should complete inside portable folder");
        let canon_bkp = std::fs::canonicalize(&bkp).unwrap();
        let canon_portable = std::fs::canonicalize(&portable_dir).unwrap();
        assert!(canon_bkp.starts_with(&canon_portable), "backup escaped portable folder: {bkp:?}");
        assert!(data_dir.join("library.db").is_file());

        drop(handle);
        let _ = std::fs::remove_dir_all(&portable_dir);
    }

    #[test]
    fn ui_prefs_persist_across_restart() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("retrono_ui_prefs_{nanos}"));
        let expected_light = UiPrefs {
            theme_mode: retrono_core::ThemeMode::Light,
            sidebar_collapsed: Some(true),
        };
        let expected_dark = UiPrefs {
            theme_mode: retrono_core::ThemeMode::Dark,
            sidebar_collapsed: Some(false),
        };

        // Queue SetUiPrefs and immediately flush/shutdown without waiting for the event.
        {
            let handle = start_embedded_in(data_dir.clone());
            handle
                .cmd_tx
                .send(CoreCommand::SetUiPrefs(expected_light))
                .unwrap();
            handle.shutdown_and_flush();
        }

        // Restart: initial_ui_prefs must be populated on Frame 0 and UiPrefsUpdated emitted.
        {
            let handle = start_embedded_in(data_dir.clone());
            assert_eq!(
                handle.initial_ui_prefs, expected_light,
                "initial_ui_prefs should reflect persisted values immediately"
            );
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut restored = None;
            while Instant::now() < deadline {
                if let Ok(CoreEvent::UiPrefsUpdated(p)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    restored = Some(p);
                    break;
                }
            }
            assert_eq!(
                restored,
                Some(expected_light),
                "ui prefs should persist across restart"
            );
            handle
                .cmd_tx
                .send(CoreCommand::SetUiPrefs(expected_dark))
                .unwrap();
            handle.shutdown_and_flush();
        }

        // Toggle back and verify second restart restores updated prefs.
        {
            let handle = start_embedded_in(data_dir.clone());
            assert_eq!(
                handle.initial_ui_prefs, expected_dark,
                "toggled ui prefs should persist across second restart"
            );
            handle.shutdown_and_flush();
        }

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn play_actions_persist_across_restart_and_play_shuffled_works() {
        use retrono_core::PlayAction;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("retrono_play_actions_{nanos}"));
        let expected = PlayActionPrefs {
            album: PlayAction::Shuffle,
            track: PlayAction::Shuffle,
            artist: PlayAction::Shuffle,
        };

        {
            let handle = start_embedded_in(data_dir.clone());
            handle
                .cmd_tx
                .send(CoreCommand::SetPlayActions(expected))
                .unwrap();
            handle.shutdown_and_flush();
        }

        {
            let handle = start_embedded_in(data_dir.clone());
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut restored = None;
            while Instant::now() < deadline {
                if let Ok(CoreEvent::UserStateUpdated(us)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    restored = Some(us.play_actions);
                    break;
                }
            }
            assert_eq!(
                restored,
                Some(expected),
                "play actions should persist across restart"
            );

            let dummy_paths: Arc<[PathBuf]> = Arc::from([
                data_dir.join("a.wav"),
                data_dir.join("b.wav"),
                data_dir.join("c.wav"),
            ]);
            handle
                .cmd_tx
                .send(CoreCommand::PlayShuffled {
                    paths: dummy_paths,
                    start_index: None,
                })
                .unwrap();
            let q_deadline = Instant::now() + Duration::from_secs(5);
            let mut saw_shuffle = false;
            while Instant::now() < q_deadline {
                if let Ok(CoreEvent::QueueUpdated(q)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if q.shuffle {
                        saw_shuffle = true;
                        break;
                    }
                }
            }
            assert!(saw_shuffle, "PlayShuffled should enable shuffle on QueueSnapshot");
            handle.shutdown_and_flush();
        }

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn profile_prefs_isolation_rename_delete_and_smart_playlist_refresh() {
        use retrono_core::{FocusQuery, PlayAction, ThemeMode};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("retrono_profile_prefs_{nanos}"));

        {
            let handle = start_embedded_in(data_dir.clone());
            // Customize Default profile (id 1).
            let default_ui = UiPrefs {
                theme_mode: ThemeMode::Light,
                sidebar_collapsed: Some(true),
            };
            let default_pa = PlayActionPrefs {
                album: PlayAction::AddToQueue,
                track: PlayAction::PlayNext,
                artist: PlayAction::Shuffle,
            };
            let mut default_dsp = DspConfig::default();
            default_dsp.enabled = true;
            default_dsp.headroom.gain_db = -4.5;
            handle
                .cmd_tx
                .send(CoreCommand::SetUiPrefs(default_ui))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SetPlayActions(default_pa))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SetCrossfadeSecs(5.0))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SetDspConfig(default_dsp.clone()))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::ToggleLocalRadio)
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SaveSmartPlaylist {
                    name: "Default Smart".into(),
                    focus: FocusQuery::default(),
                })
                .unwrap();

            // Create "Studio" profile: should flush dirty DSP to Default and emit fresh defaults.
            handle
                .cmd_tx
                .send(CoreCommand::CreateProfile("Studio".into()))
                .unwrap();

            let deadline = Instant::now() + Duration::from_secs(5);
            let mut studio_id = None;
            let mut studio_graph_fresh = false;
            let mut studio_ui_fresh = false;
            let mut studio_q_fresh = false;
            let mut studio_dsp_fresh = false;
            let mut studio_kb_seen = false;
            while Instant::now() < deadline {
                match handle.evt_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(CoreEvent::UserStateUpdated(us)) => {
                        if let Some(p) = us.profiles.iter().find(|p| p.name == "Studio") {
                            if us.active_profile_id == p.id {
                                studio_id = Some(p.id);
                            }
                        }
                    }
                    Ok(CoreEvent::GraphStateUpdated(gs)) if studio_id.is_some() => {
                        if gs.smart_playlists.is_empty() && !gs.local_radio_enabled {
                            studio_graph_fresh = true;
                        }
                    }
                    Ok(CoreEvent::UiPrefsUpdated(ui)) if studio_id.is_some() => {
                        if ui == UiPrefs::default() {
                            studio_ui_fresh = true;
                        }
                    }
                    Ok(CoreEvent::QueueUpdated(q)) if studio_id.is_some() => {
                        if q.crossfade_secs.abs() < 0.01 {
                            studio_q_fresh = true;
                        }
                    }
                    Ok(CoreEvent::DspConfigUpdated { config, .. }) if studio_id.is_some() => {
                        if !config.enabled {
                            studio_dsp_fresh = true;
                        }
                    }
                    Ok(CoreEvent::ShortcutsUpdated(_)) if studio_id.is_some() => {
                        studio_kb_seen = true;
                    }
                    _ => {}
                }
                if studio_id.is_some()
                    && studio_graph_fresh
                    && studio_ui_fresh
                    && studio_q_fresh
                    && studio_dsp_fresh
                    && studio_kb_seen
                {
                    break;
                }
            }
            let studio_id = studio_id.expect("Studio profile should be created and active");
            assert!(studio_graph_fresh, "GraphStateUpdated should clear Smart Playlists & Auto-Radio");
            assert!(studio_ui_fresh, "UiPrefsUpdated should reset to defaults on new profile");
            assert!(studio_q_fresh, "QueueUpdated should reset crossfade on new profile");
            assert!(studio_dsp_fresh, "DspConfigUpdated should reset DSP on new profile");
            assert!(studio_kb_seen, "ShortcutsUpdated should be emitted on new profile");

            // Give Studio distinct settings and a Smart Playlist.
            handle
                .cmd_tx
                .send(CoreCommand::SetCrossfadeSecs(8.0))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SaveSmartPlaylist {
                    name: "Studio Smart".into(),
                    focus: FocusQuery::default(),
                })
                .unwrap();

            // Switch back to Default (id 1): Default's prefs and Smart Playlist return intact.
            handle.cmd_tx.send(CoreCommand::SwitchProfile(1)).unwrap();
            let d2 = Instant::now() + Duration::from_secs(5);
            let mut back_user = false;
            let mut back_graph = false;
            let mut back_ui = false;
            let mut back_q = false;
            let mut back_dsp = false;
            while Instant::now() < d2 {
                match handle.evt_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(CoreEvent::UserStateUpdated(us)) if us.active_profile_id == 1 => {
                        if us.play_actions == default_pa {
                            back_user = true;
                        }
                    }
                    Ok(CoreEvent::GraphStateUpdated(gs))
                        if gs.local_radio_enabled
                            && gs.smart_playlists.iter().any(|s| s.name == "Default Smart")
                            && !gs.smart_playlists.iter().any(|s| s.name == "Studio Smart") =>
                    {
                        back_graph = true;
                    }
                    Ok(CoreEvent::UiPrefsUpdated(ui)) if ui == default_ui => {
                        back_ui = true;
                    }
                    Ok(CoreEvent::QueueUpdated(q)) if (q.crossfade_secs - 5.0).abs() < 0.01 => {
                        back_q = true;
                    }
                    Ok(CoreEvent::DspConfigUpdated { config, .. })
                        if config.enabled && (config.headroom.gain_db - (-4.5)).abs() < 0.01 =>
                    {
                        back_dsp = true;
                    }
                    _ => {}
                }
                if back_user && back_graph && back_ui && back_q && back_dsp {
                    break;
                }
            }
            assert!(back_user && back_graph && back_ui && back_q && back_dsp);

            // Rename Studio -> Headphones, switch to it, then delete it (should fall back to 1).
            handle
                .cmd_tx
                .send(CoreCommand::RenameProfile {
                    id: studio_id,
                    name: "Headphones".into(),
                })
                .unwrap();
            let d3 = Instant::now() + Duration::from_secs(5);
            let mut saw_rename = false;
            while Instant::now() < d3 {
                if let Ok(CoreEvent::UserStateUpdated(us)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if us.profiles.iter().any(|p| p.id == studio_id && p.name == "Headphones") {
                        saw_rename = true;
                        break;
                    }
                }
            }
            assert!(saw_rename, "RenameProfile should update profile name");

            handle
                .cmd_tx
                .send(CoreCommand::SwitchProfile(studio_id))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::DeleteProfile(studio_id))
                .unwrap();
            let d4 = Instant::now() + Duration::from_secs(5);
            let mut fell_back = false;
            while Instant::now() < d4 {
                if let Ok(CoreEvent::UserStateUpdated(us)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if us.profiles.len() == 1 && us.active_profile_id == 1 {
                        fell_back = true;
                        break;
                    }
                }
            }
            assert!(fell_back, "deleting active profile should fall back to profile 1");

            // Attempt deleting the last remaining profile -> error.
            handle.cmd_tx.send(CoreCommand::DeleteProfile(1)).unwrap();
            let d5 = Instant::now() + Duration::from_secs(5);
            let mut saw_last_err = false;
            while Instant::now() < d5 {
                if let Ok(CoreEvent::Error(e)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if e.contains("last remaining profile") {
                        saw_last_err = true;
                        break;
                    }
                }
            }
            assert!(saw_last_err, "deleting last profile should emit an error");
            handle.shutdown_and_flush();
        }

        // Restart: active profile (1) and its UiPrefs persist on Frame 0.
        {
            let handle = start_embedded_in(data_dir.clone());
            assert_eq!(
                handle.initial_ui_prefs,
                UiPrefs {
                    theme_mode: ThemeMode::Light,
                    sidebar_collapsed: Some(true),
                }
            );
            handle.shutdown_and_flush();
        }

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn startup_detects_latest_backup_and_cross_portable_restore_syncs_core_state() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrono_bkp_restore_sync_{nanos}"));
        let dir_a = root.join("portable_a");
        let dir_b = root.join("portable_b");
        let external_backup = root.join("exported").join("portable-a-copy.sqlite.db");
        let custom_backup_in_a = dir_a.join("backups").join("portable-a-copy.sqlite.db");
        let restore_backup_in_b = dir_b.join("backups").join("portable-a-copy.sqlite.db");

        let expected_ui = UiPrefs {
            theme_mode: retrono_core::ThemeMode::Light,
            sidebar_collapsed: Some(true),
        };
        let mut expected_dsp = DspConfig::default();
        expected_dsp.enabled = true;
        expected_dsp.headroom.gain_db = -4.5;

        // 1) Populate portable_a, verify external backup is rejected, and create backups inside backups/.
        let expected_profile_id;
        {
            let handle = start_embedded_in(dir_a.clone());
            handle.cmd_tx.send(CoreCommand::SetUiPrefs(expected_ui)).unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SetDspConfig(expected_dsp.clone()))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SetCrossfadeSecs(6.0))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::CreateProfile("Portable User".into()))
                .unwrap();

            // Wait for the new profile to be created, then switch back to 1? Actually stay on it
            // so we verify active_profile_id + per-profile prefs survive restore!
            let d_prof = Instant::now() + Duration::from_secs(5);
            let mut new_prof_id = None;
            while Instant::now() < d_prof {
                if let Ok(CoreEvent::UserStateUpdated(us)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if let Some(p) = us.profiles.iter().find(|p| p.name == "Portable User") {
                        new_prof_id = Some(p.id);
                        break;
                    }
                }
            }
            expected_profile_id = new_prof_id.expect("Portable User profile should exist");
            handle.cmd_tx.send(CoreCommand::SetUiPrefs(expected_ui)).unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SetDspConfig(expected_dsp.clone()))
                .unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::SetCrossfadeSecs(6.0))
                .unwrap();
            // Let commands apply before issuing backups (BackupDatabase flushes dirty DSP).
            std::thread::sleep(Duration::from_millis(150));

            handle
                .cmd_tx
                .send(CoreCommand::BackupDatabase(Some(external_backup.clone())))
                .unwrap();
            handle.cmd_tx.send(CoreCommand::BackupDatabase(None)).unwrap();
            handle
                .cmd_tx
                .send(CoreCommand::BackupDatabase(Some(custom_backup_in_a.clone())))
                .unwrap();

            let d_bkp = Instant::now() + Duration::from_secs(5);
            let mut saw_internal = false;
            let mut saw_custom = false;
            let mut saw_external_rejected = false;
            while Instant::now() < d_bkp
                && !(saw_internal && saw_custom && saw_external_rejected)
            {
                match handle.evt_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(CoreEvent::BackupCompleted(info)) => {
                        if info.path.file_name() == custom_backup_in_a.file_name() {
                            saw_custom = true;
                        } else if info
                            .path
                            .parent()
                            .and_then(|p| p.file_name())
                            .is_some_and(|n| n == "backups")
                        {
                            saw_internal = true;
                        }
                    }
                    Ok(CoreEvent::Error(msg)) if msg.contains("backup rejected") => {
                        saw_external_rejected = true;
                    }
                    _ => {}
                }
            }
            assert!(saw_internal, "internal backup should complete inside backups/");
            assert!(saw_custom, "custom backup inside backups/ should complete");
            assert!(saw_external_rejected, "external backup outside backups/ must be rejected");
            assert!(!external_backup.exists(), "external backup file must not be created");
            assert!(custom_backup_in_a.is_file());
            handle.shutdown_and_flush();
        }

        // 2) Restart portable_a: startup should auto-detect the existing backup inside backups/.
        {
            let handle = start_embedded_in(dir_a.clone());
            let d_start = Instant::now() + Duration::from_secs(5);
            let mut detected = None;
            while Instant::now() < d_start {
                if let Ok(CoreEvent::BackupCompleted(info)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    detected = Some(info);
                    break;
                }
            }
            let info = detected.expect("startup should emit BackupCompleted for existing backup");
            assert!(info.path.starts_with(dir_a.join("backups")));
            assert!(info.size_bytes > 0);
            handle.shutdown_and_flush();
        }

        // 3) Start fresh portable_b, test active library.db & external restore guards, then restore from backups/.
        {
            let handle = start_embedded_in(dir_b.clone());
            let live_db = dir_b.join("library.db");
            std::fs::create_dir_all(dir_b.join("backups")).unwrap();
            std::fs::copy(&custom_backup_in_a, &restore_backup_in_b).unwrap();

            handle
                .cmd_tx
                .send(CoreCommand::RestoreDatabase(live_db.clone()))
                .unwrap();
            let d_err1 = Instant::now() + Duration::from_secs(5);
            let mut saw_restore_guard = false;
            while Instant::now() < d_err1 {
                if let Ok(CoreEvent::Error(msg)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if msg.contains("active library.db") {
                        saw_restore_guard = true;
                        break;
                    }
                }
            }
            assert!(saw_restore_guard, "restoring from active library.db must fail");

            handle
                .cmd_tx
                .send(CoreCommand::BackupDatabase(Some(live_db)))
                .unwrap();
            let d_err2 = Instant::now() + Duration::from_secs(5);
            let mut saw_backup_guard = false;
            while Instant::now() < d_err2 {
                if let Ok(CoreEvent::Error(msg)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if msg.contains("active library.db") {
                        saw_backup_guard = true;
                        break;
                    }
                }
            }
            assert!(saw_backup_guard, "backing up over active library.db must fail");

            // Restoring from outside dir_b/backups must be rejected.
            handle
                .cmd_tx
                .send(CoreCommand::RestoreDatabase(custom_backup_in_a.clone()))
                .unwrap();
            let d_err3 = Instant::now() + Duration::from_secs(5);
            let mut saw_ext_restore_guard = false;
            while Instant::now() < d_err3 {
                if let Ok(CoreEvent::Error(msg)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if msg.contains("restore rejected") {
                        saw_ext_restore_guard = true;
                        break;
                    }
                }
            }
            assert!(
                saw_ext_restore_guard,
                "restoring from outside backups/ must be rejected"
            );

            handle
                .cmd_tx
                .send(CoreCommand::RestoreDatabase(restore_backup_in_b.clone()))
                .unwrap();
            let canon_restore = std::fs::canonicalize(&restore_backup_in_b).unwrap();
            let d_rst = Instant::now() + Duration::from_secs(5);
            let mut saw_done = false;
            let mut saw_ui = false;
            let mut saw_dsp = false;
            let mut saw_user = false;
            let mut saw_xfade = false;
            while Instant::now() < d_rst {
                match handle.evt_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(CoreEvent::RestoreCompleted(p)) if p == canon_restore => {
                        saw_done = true;
                        break;
                    }
                    Ok(CoreEvent::UiPrefsUpdated(ui)) if ui == expected_ui => saw_ui = true,
                    Ok(CoreEvent::DspConfigUpdated { config, .. })
                        if config.enabled && (config.headroom.gain_db - (-4.5)).abs() < 0.01 =>
                    {
                        saw_dsp = true;
                    }
                    Ok(CoreEvent::UserStateUpdated(us))
                        if us.active_profile_id == expected_profile_id
                            && us.profiles.iter().any(|p| p.name == "Portable User") =>
                    {
                        saw_user = true;
                    }
                    Ok(CoreEvent::QueueUpdated(q)) if (q.crossfade_secs - 6.0).abs() < 0.01 => {
                        saw_xfade = true;
                    }
                    _ => {}
                }
            }
            assert!(saw_done, "RestoreCompleted should fire");
            assert!(saw_ui, "UiPrefsUpdated should match restored backup");
            assert!(saw_dsp, "DspConfigUpdated should match restored backup");
            assert!(saw_user, "UserStateUpdated should sync restored active profile");
            assert!(saw_xfade, "QueueUpdated should sync restored crossfade");

            // Verify in-memory active_profile_id is synced: mutate UiPrefs on restored profile
            // and confirm it persists across restart of portable_b.
            let after_restore_ui = UiPrefs {
                theme_mode: retrono_core::ThemeMode::Dark,
                sidebar_collapsed: Some(false),
            };
            handle
                .cmd_tx
                .send(CoreCommand::SetUiPrefs(after_restore_ui))
                .unwrap();
            std::thread::sleep(Duration::from_millis(150));
            handle.shutdown_and_flush();
        }

        // 4) Restart portable_b and verify mutation applied to restored active profile persisted.
        {
            let handle = start_embedded_in(dir_b.clone());
            assert_eq!(
                handle.initial_ui_prefs,
                UiPrefs {
                    theme_mode: retrono_core::ThemeMode::Dark,
                    sidebar_collapsed: Some(false),
                }
            );
            handle.shutdown_and_flush();
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn play_across_albums_mutual_exclusivity_persistence_and_sequential_wrap() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("retrono_paa_{nanos}"));
        let music_dir = data_dir.join("music");
        let a_dir = music_dir.join("alpha");
        let b_dir = music_dir.join("beta");
        let c_dir = music_dir.join("gamma");
        std::fs::create_dir_all(&a_dir).unwrap();
        std::fs::create_dir_all(&b_dir).unwrap();
        std::fs::create_dir_all(&c_dir).unwrap();

        let write_wav = |path: &Path| {
            let sr = 44_100u32;
            let samples = sr as usize * 2; // 2.0s mono 16-bit so test observes queue state cleanly
            let data_bytes = (samples * 2) as u32;
            let mut wav = Vec::with_capacity(44 + data_bytes as usize);
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&sr.to_le_bytes());
            wav.extend_from_slice(&(sr * 2).to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&data_bytes.to_le_bytes());
            wav.resize(44 + data_bytes as usize, 0);
            std::fs::write(path, wav).unwrap();
        };

        let p_a1 = a_dir.join("01.wav");
        let p_b1 = b_dir.join("01.wav");
        let p_b2 = b_dir.join("02.wav");
        let p_c1 = c_dir.join("01.wav");
        for p in [&p_a1, &p_b1, &p_b2, &p_c1] {
            write_wav(p);
        }

        // Seed library DB directly with 3 albums in deterministic A-Z order.
        let db = SqliteStore::open(data_dir.join("library.db")).unwrap();
        let root = db.add_root(music_dir.clone()).unwrap();
        let make = |dir: &Path, name: &str, album: &str, artist: &str, track_no: u32| {
            let path = dir.join(name);
            retrono_core::ScannedFile {
                root_id: root.id,
                path,
                dir_path: dir.to_path_buf(),
                mtime_secs: 100,
                size_bytes: 44 + 44_100 * 4,
                title: format!("{album} {track_no}"),
                artist: artist.into(),
                album_artist: artist.into(),
                album: album.into(),
                year: Some(2020),
                genre: Some("Jazz".into()),
                disc_no: 1,
                track_no,
                duration_secs: 2.0,
                codec: "WAV".into(),
                sample_rate: 44_100,
                bit_depth: 16,
                channels: 1,
                format_badge: "WAV 16/44.1".into(),
                bitrate_kbps: None,
                artwork_hash: None,
                artwork_sm: None,
                artwork_lg: None,
                dominant_rgb: None,
                label: None,
                composer: None,
                conductor: None,
                ensemble: None,
                work_title: None,
                movement_title: None,
                movement_no: None,
                credits: Vec::new(),
            }
        };
        db.upsert_batch(vec![
            make(&c_dir, "01.wav", "Gamma", "Artist C", 1),
            make(&a_dir, "01.wav", "Alpha", "Artist A", 1),
            make(&b_dir, "02.wav", "Beta", "Artist B", 2),
            make(&b_dir, "01.wav", "Beta", "Artist B", 1),
        ])
        .unwrap();
        let _ = db.flush();
        drop(db);

        struct PacedMockBackend;
        impl retrono_core::OutputBackend for PacedMockBackend {
            fn name(&self) -> &'static str {
                "Mock"
            }
            fn list_devices(&self) -> CoreResult<Vec<retrono_core::DeviceInfo>> {
                Ok(Vec::new())
            }
            fn open(
                &mut self,
                _format: retrono_core::AudioFormat,
                _config: &OutputConfig,
            ) -> CoreResult<retrono_core::SignalStage> {
                Ok(retrono_core::SignalStage {
                    name: "Mock".into(),
                    detail: "Paced".into(),
                    quality: retrono_core::SignalQuality::Lossless,
                })
            }
            fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
                let frames = (samples.len() / channels.max(1)).min(441);
                std::thread::sleep(Duration::from_millis(10));
                Ok(frames)
            }
            fn pause(&mut self) {}
            fn resume(&mut self) {}
            fn drain(&mut self) {}
            fn close(&mut self) {}
        }

        // 1) Test mutual exclusivity & sequential album queuing + Repeat All wrap.
        {
            let handle = start_embedded_in_with_backend(
                data_dir.clone(),
                Arc::new(|| Box::new(PacedMockBackend)),
            );
            let mut last_q: Option<QueueSnapshot> = None;
            let mut last_lr: Option<bool> = None;
            let wait_state =
                |label: &str,
                 last_q: &mut Option<QueueSnapshot>,
                 last_lr: &mut Option<bool>,
                 pred: &dyn Fn(&QueueSnapshot, Option<bool>) -> bool|
                 -> QueueSnapshot {
                    let deadline = Instant::now() + Duration::from_secs(15);
                    if let Some(q) = last_q.as_ref() {
                        if pred(q, *last_lr) {
                            return q.clone();
                        }
                    }
                    while Instant::now() < deadline {
                        match handle.evt_rx.recv_timeout(Duration::from_millis(100)) {
                            Ok(CoreEvent::QueueUpdated(q)) => {
                                *last_q = Some(q);
                            }
                            Ok(CoreEvent::GraphStateUpdated(gs)) => {
                                *last_lr = Some(gs.local_radio_enabled);
                            }
                            _ => {}
                        }
                        if let Some(q) = last_q.as_ref() {
                            if pred(q, *last_lr) {
                                return q.clone();
                            }
                        }
                    }
                    panic!(
                        "timed out waiting for [{label}]; last_q={last_q:?}, last_lr={last_lr:?}"
                    );
                };

            // ToggleShuffle -> shuffle=true
            handle.cmd_tx.send(CoreCommand::ToggleShuffle).unwrap();
            wait_state("ToggleShuffle", &mut last_q, &mut last_lr, &|q, _| {
                q.shuffle && !q.play_across_albums
            });

            // TogglePlayAcrossAlbums -> play_across_albums=true, shuffle=false, local_radio=false
            handle.cmd_tx.send(CoreCommand::TogglePlayAcrossAlbums).unwrap();
            wait_state("TogglePlayAcrossAlbums", &mut last_q, &mut last_lr, &|q, lr| {
                q.play_across_albums && !q.shuffle && lr == Some(false)
            });

            // ToggleLocalRadio -> local_radio=true, play_across_albums=false, shuffle=false
            handle.cmd_tx.send(CoreCommand::ToggleLocalRadio).unwrap();
            wait_state("ToggleLocalRadio", &mut last_q, &mut last_lr, &|q, lr| {
                lr == Some(true) && !q.play_across_albums && !q.shuffle
            });

            // PlayShuffled -> shuffle=true, play_across_albums=false, local_radio=false
            handle
                .cmd_tx
                .send(CoreCommand::PlayShuffled {
                    paths: Arc::from([p_a1.clone(), p_b1.clone()]),
                    start_index: Some(0),
                })
                .unwrap();
            wait_state("PlayShuffled", &mut last_q, &mut last_lr, &|q, lr| {
                q.shuffle && !q.play_across_albums && lr == Some(false)
            });

            // Re-enable PlayAcrossAlbums and start playing Gamma (the final album) with Repeat Off.
            handle.cmd_tx.send(CoreCommand::TogglePlayAcrossAlbums).unwrap();
            wait_state("ReenablePlayAcrossAlbums", &mut last_q, &mut last_lr, &|q, _| {
                q.play_across_albums && !q.shuffle
            });

            // Wait for Alpha -> Beta -> Gamma: play Alpha first, verify Beta is lazily queued.
            handle
                .cmd_tx
                .send(CoreCommand::PlayTracks {
                    paths: Arc::from([p_a1.clone()]),
                    start_index: 0,
                })
                .unwrap();
            let q_after_alpha = wait_state("PlayAlphaQueuesBeta", &mut last_q, &mut last_lr, &|q, _| {
                q.upcoming.iter().map(|e| e.path.clone()).collect::<Vec<_>>()
                    == vec![p_b1.clone(), p_b2.clone()]
            });
            assert!(q_after_alpha.play_across_albums);

            // Play Gamma (last album) with Repeat Off -> no wrap queued.
            handle
                .cmd_tx
                .send(CoreCommand::PlayTracks {
                    paths: Arc::from([p_c1.clone()]),
                    start_index: 0,
                })
                .unwrap();
            let q_gamma_off = wait_state("PlayGammaRepeatOff", &mut last_q, &mut last_lr, &|q, _| {
                q.current.as_ref().is_some_and(|e| e.path == p_c1) && q.repeat == RepeatMode::Off
            });
            assert!(
                q_gamma_off.upcoming.is_empty(),
                "expected no wrap with RepeatMode::Off, got {:?}",
                q_gamma_off.upcoming
            );

            // CycleRepeat -> All while already on final track of Gamma -> wraps immediately to Alpha!
            handle.cmd_tx.send(CoreCommand::CycleRepeat).unwrap();
            wait_state("CycleRepeatWrapsToAlpha", &mut last_q, &mut last_lr, &|q, _| {
                q.repeat == RepeatMode::All
                    && q.upcoming.iter().map(|e| e.path.clone()).collect::<Vec<_>>()
                        == vec![p_a1.clone()]
            });

            handle.shutdown_and_flush();
        }

        // 2) Verify play_across_albums and repeat_mode persisted across restart.
        {
            let handle = start_embedded_in_with_backend(
                data_dir.clone(),
                Arc::new(|| Box::new(PacedMockBackend)),
            );
            let deadline = Instant::now() + Duration::from_secs(15);
            let mut matched = false;
            while Instant::now() < deadline {
                if let Ok(CoreEvent::QueueUpdated(q)) =
                    handle.evt_rx.recv_timeout(Duration::from_millis(100))
                {
                    if q.play_across_albums && !q.shuffle && q.repeat == RepeatMode::All {
                        matched = true;
                        break;
                    }
                }
            }
            assert!(matched, "expected play_across_albums & repeat=All to persist across restart");
            handle.shutdown_and_flush();
        }

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn default_server_config_binds_loopback_and_rejects_unauth_non_loopback() {
        let def = ServerConfig::default();
        assert!(def.bind_ip.is_loopback(), "default bind_ip must be loopback");
        assert!(def.auth_token.is_none());
        assert!(def.allowed_origins.is_empty());

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_unauth_bind_{nanos}"));
        let cfg = ServerConfig {
            data_dir: dir.clone(),
            bind_ip: "0.0.0.0".parse().unwrap(),
            enable_network_listeners: true,
            auth_token: None,
            ..Default::default()
        };
        let err = start_headless(cfg).err().expect("non-loopback without token must fail");
        assert!(err.to_string().contains("auth token"), "unexpected error: {err}");

        let cfg_blank = ServerConfig {
            data_dir: dir.clone(),
            bind_ip: "0.0.0.0".parse().unwrap(),
            enable_network_listeners: true,
            auth_token: Some("   ".into()),
            ..Default::default()
        };
        assert!(start_headless(cfg_blank).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_and_restore_path_traversal_rejected() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrono_bkp_trav_{nanos}"));
        let data_dir = root.join("data");
        let backups_dir = data_dir.join("backups");
        let outside = root.join("outside.db");
        std::fs::create_dir_all(&backups_dir).unwrap();
        std::fs::write(&outside, b"not a db").unwrap();

        assert!(resolve_safe_backup_dest(&data_dir, Some(PathBuf::from("../evil.db")), 1).is_err());
        assert!(resolve_safe_backup_dest(&data_dir, Some(outside.clone()), 1).is_err());
        assert!(resolve_safe_backup_dest(&data_dir, None, 1).is_ok());
        assert!(resolve_safe_backup_dest(&data_dir, Some(PathBuf::from("ok.db")), 1).is_ok());

        assert!(resolve_safe_restore_src(&data_dir, Path::new("../outside.db")).is_err());
        assert!(resolve_safe_restore_src(&data_dir, &outside).is_err());
        let inside = backups_dir.join("inside.db");
        std::fs::write(&inside, b"placeholder").unwrap();
        assert!(resolve_safe_restore_src(&data_dir, &inside).is_ok());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_track_tags_rejects_unknown_track_and_mismatch() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrono_tag_srv_{nanos}"));
        let data_dir = root.join("data");
        let music_dir = root.join("music");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&music_dir).unwrap();

        let track_a = music_dir.join("a.wav");
        let track_b = music_dir.join("b.wav");
        std::fs::write(&track_a, b"fake").unwrap();
        std::fs::write(&track_b, b"fake").unwrap();

        let db = SqliteStore::open(data_dir.join("library.db")).unwrap();
        let st_root = db.add_root(music_dir.clone()).unwrap();
        db.upsert_batch(vec![retrono_core::ScannedFile {
            root_id: st_root.id,
            path: track_a.clone(),
            dir_path: music_dir.clone(),
            mtime_secs: 0,
            size_bytes: 4,
            codec: "WAV".into(),
            sample_rate: 44100,
            bit_depth: 16,
            channels: 2,
            format_badge: "WAV".into(),
            bitrate_kbps: None,
            duration_secs: 1.0,
            title: "A".into(),
            artist: "Art".into(),
            album_artist: "Art".into(),
            album: "Alb".into(),
            disc_no: 1,
            track_no: 1,
            year: None,
            genre: None,
            artwork_sm: None,
            artwork_lg: None,
            artwork_hash: None,
            dominant_rgb: None,
            composer: None,
            work_title: None,
            movement_no: None,
            movement_title: None,
            conductor: None,
            ensemble: None,
            label: None,
            credits: Vec::new(),
        }])
        .unwrap();
        let tid = db.track_ids_by_paths(&[track_a]).unwrap().values().copied().next().unwrap();
        let _ = db.flush();
        drop(db);

        let handle = start_embedded_in(data_dir.clone());
        let make_edit = |track_id: i64, path: PathBuf| retrono_core::TrackTagEdit {
            track_id,
            path,
            title: "Hacked".into(),
            artist: "Art".into(),
            album_artist: "Art".into(),
            album: "Alb".into(),
            genre: None,
            year: None,
            track_no: None,
            disc_no: None,
            composer: None,
            label: None,
            write_to_file: true,
        };

        // Unknown track_id
        handle
            .cmd_tx
            .send(CoreCommand::SaveTrackTags(make_edit(999_999, track_b.clone())))
            .unwrap();
        // Mismatched path for valid track_id
        handle
            .cmd_tx
            .send(CoreCommand::SaveTrackTags(make_edit(tid, track_b.clone())))
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut unknown_err = false;
        let mut mismatch_err = false;
        while Instant::now() < deadline && !(unknown_err && mismatch_err) {
            if let Ok(CoreEvent::Error(msg)) = handle.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                if msg.contains("unknown track_id") {
                    unknown_err = true;
                } else if msg.contains("does not match") {
                    mismatch_err = true;
                }
            }
        }
        assert!(unknown_err, "expected error for unknown track_id");
        assert!(mismatch_err, "expected error for mismatched track path");

        handle.shutdown_and_flush();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ssrf_validator_blocks_private_and_non_http_urls() {
        let blocked = [
            "file:///etc/passwd",
            "ftp://1.1.1.1/file",
            "javascript:alert(1)",
            "http://user:pass@1.1.1.1/stream",
            "http://localhost/stream",
            "http://radio.local/stream",
            "http://meta.internal/stream",
            "http://127.0.0.1:8000/stream",
            "http://10.0.0.1/stream",
            "http://172.16.0.1/stream",
            "http://192.168.1.1/stream",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/stream",
            "http://0.0.0.0/stream",
            "http://224.0.0.1/stream",
            "http://[::1]/stream",
            "http://[::]/stream",
            "http://[fc00::1]/stream",
            "http://[fd00::1]/stream",
            "http://[fe80::1]/stream",
            "http://[ff02::1]/stream",
            "http://[::ffff:127.0.0.1]/stream",
            "http://[::ffff:169.254.169.254]/latest/meta-data/",
        ];
        for raw in blocked {
            assert!(
                validate_public_http_url(raw).is_err(),
                "expected SSRF validator to block: {raw}"
            );
        }

        assert!(validate_public_http_url("https://1.1.1.1/stream.mp3").is_ok());
        assert!(validate_public_http_url("http://8.8.8.8:8000/radio").is_ok());

        let xspf = r#"<trackList><track><location>https://1.1.1.1/live.ogg</location></track></trackList>"#;
        assert_eq!(
            extract_playlist_url(xspf).as_deref(),
            Some("https://1.1.1.1/live.ogg")
        );
        assert!(is_playlist_url("https://example.com/list.xspf?foo=bar"));
        assert!(is_playlist_content_type("application/xspf+xml"));
    }

    #[test]
    fn sleep_timer_guards_overflow_and_zero() {
        let now = Instant::now();
        assert!(compute_sleep_timer_end(None, now).is_none());
        assert!(compute_sleep_timer_end(Some(0), now).is_none());

        let max_end = compute_sleep_timer_end(Some(u64::MAX), now).expect("must not overflow");
        assert!(max_end.duration_since(now) == Duration::from_secs(MAX_SLEEP_TIMER_MINS * 60));

        let thirty = compute_sleep_timer_end(Some(30), now).unwrap();
        assert!(thirty.duration_since(now) == Duration::from_secs(30 * 60));
    }

    #[test]
    fn headless_orat_remote_auth_end_to_end() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_orat_auth_{nanos}"));
        let cfg = ServerConfig {
            data_dir: dir.clone(),
            is_portable: false,
            bind_ip: "127.0.0.1".parse().unwrap(),
            slimproto_http_port: 0,
            network: NetworkSettings {
                server_name: "Auth Test Headless".into(),
                orat_port: 0,
                slimproto_enabled: false,
                slimproto_port: 0,
                ws_rpc_enabled: false,
                ws_rpc_port: 0,
                mdns_enabled: false,
                remote_core_addr: None,
            },
            enable_network_listeners: true,
            mode_label: "Headless".into(),
            // Padded token verifies start_with_config normalizes before passing to ORAT.
            auth_token: Some("  super-secret-orat  ".into()),
            allowed_origins: Vec::new(),
            backend_factory: None,
        };
        let srv = start_headless(cfg).unwrap();
        let orat_addr = srv
            .orat_addr
            .expect("ORAT remote server should bind")
            .to_string();

        let expected_ui_prefs = UiPrefs {
            theme_mode: retrono_core::ThemeMode::Light,
            sidebar_collapsed: Some(true),
        };
        srv.core
            .cmd_tx
            .send(CoreCommand::SetUiPrefs(expected_ui_prefs))
            .unwrap();
        let pref_deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_server_pref = false;
        while Instant::now() < pref_deadline {
            if let Ok(CoreEvent::UiPrefsUpdated(p)) =
                srv.core.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                if p == expected_ui_prefs {
                    saw_server_pref = true;
                    break;
                }
            }
        }
        assert!(saw_server_pref, "server should apply SetUiPrefs");

        // Unauthenticated client must be closed without receiving any initial events or applying commands.
        let unauth = connect_remote(&orat_addr).unwrap();
        let _ = unauth.cmd_tx.send(CoreCommand::SetVolume(0.11));
        assert_eq!(
            unauth.evt_rx.recv_timeout(Duration::from_secs(2)),
            Err(flume::RecvTimeoutError::Disconnected),
            "unauthenticated ORAT client must be disconnected with zero leaked events"
        );

        // Wrong-token client must also be closed without receiving any initial events or applying commands.
        let wrong = connect_remote_with_auth(&orat_addr, Some("wrong-token".into())).unwrap();
        let _ = wrong.cmd_tx.send(CoreCommand::SetVolume(0.19));
        assert_eq!(
            wrong.evt_rx.recv_timeout(Duration::from_secs(2)),
            Err(flume::RecvTimeoutError::Disconnected),
            "wrong-token ORAT client must be disconnected with zero leaked events"
        );

        // Matching token receives initial state (untouched by rejected commands) and can drive commands.
        let authed =
            connect_remote_with_auth(&orat_addr, Some("super-secret-orat".into())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_initial_prefs = false;
        let mut saw_initial_pb = false;
        while Instant::now() < deadline && !(saw_initial_prefs && saw_initial_pb) {
            match authed.evt_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(CoreEvent::UiPrefsUpdated(p)) if p == expected_ui_prefs => {
                    saw_initial_prefs = true;
                }
                Ok(CoreEvent::PlaybackUpdated(st)) => {
                    assert!(
                        (st.volume - 0.11).abs() > 0.01 && (st.volume - 0.19).abs() > 0.01,
                        "rejected clients must not mutate volume, got {}",
                        st.volume
                    );
                    saw_initial_pb = true;
                }
                Ok(_) => {}
                Err(flume::RecvTimeoutError::Timeout) => {}
                Err(flume::RecvTimeoutError::Disconnected) => {
                    panic!("authenticated ORAT client disconnected unexpectedly");
                }
            }
        }
        assert!(
            saw_initial_prefs && saw_initial_pb,
            "authenticated ORAT client should receive initial UiPrefsUpdated and PlaybackUpdated"
        );

        authed.cmd_tx.send(CoreCommand::SetVolume(0.55)).unwrap();
        let vol_deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_vol = false;
        while Instant::now() < vol_deadline {
            if let Ok(CoreEvent::PlaybackUpdated(st)) =
                authed.evt_rx.recv_timeout(Duration::from_millis(100))
            {
                if (st.volume - 0.55).abs() < 0.01 {
                    saw_vol = true;
                    break;
                }
            }
        }
        assert!(
            saw_vol,
            "authenticated ORAT client should observe updated volume 0.55"
        );

        srv.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }
}
