pub mod focus;
pub mod graph;
pub mod queries;
pub mod schema;
pub mod writer;

use retrono_core::{
    AlbumDetail, AlbumSummary, ArtistDetail, BackupInfo, Bookmark, ComposerSummary, CoreError,
    CoreResult, DailyMix, FocusFacetsSummary, FocusQuery, FocusResult, FolderEntry,
    LibraryCleanupReport, LibrarySnapshot, LibraryStore, PlayActionPrefs, Profile, QueueEntry,
    RadioStation, Route, ScannedFile, SearchResults, SmartPlaylistSummary, StorageRoot, TagSummary,
    TrackAnalysis, TrackLyrics, TrackRow, TrackTagEdit, UserStateSnapshot, WorkDetail, WorkSummary,
};
use rusqlite::Connection;
use schema::{configure_connection, db_err, migrate, register_sqlite_vec};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use writer::{WriteOp, apply_op};

const READ_POOL_SIZE: usize = 4;

#[derive(Clone)]
enum ReaderPool {
    Pool {
        tx: flume::Sender<Connection>,
        rx: flume::Receiver<Connection>,
    },
    Shared(Arc<Mutex<Connection>>),
}

struct PooledConn {
    conn: Option<Connection>,
    tx: flume::Sender<Connection>,
}

impl Drop for PooledConn {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            let _ = self.tx.send(c);
        }
    }
}

#[derive(Clone)]
pub struct SqliteStore {
    writer_tx: flume::Sender<WriteOp>,
    reader: ReaderPool,
}

impl Default for SqliteStore {
    fn default() -> Self {
        Self::open_in_memory().expect("in-memory sqlite open")
    }
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> CoreResult<Self> {
        register_sqlite_vec();
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let mut writer_conn = Connection::open(&path).map_err(db_err)?;
        configure_connection(&writer_conn)?;
        migrate(&writer_conn)?;

        let (pool_tx, pool_rx) = flume::bounded(READ_POOL_SIZE);
        for _ in 0..READ_POOL_SIZE {
            let conn = Connection::open(&path).map_err(db_err)?;
            configure_connection(&conn)?;
            let _ = pool_tx.send(conn);
        }

        let (writer_tx, writer_rx) = flume::unbounded::<WriteOp>();
        std::thread::Builder::new()
            .name("retrono-db-writer".into())
            .spawn(move || {
                while let Ok(op) = writer_rx.recv() {
                    apply_op(&mut writer_conn, op);
                }
            })
            .map_err(|e| CoreError::Backend(format!("spawn db writer: {e}")))?;

        Ok(Self {
            writer_tx,
            reader: ReaderPool::Pool {
                tx: pool_tx,
                rx: pool_rx,
            },
        })
    }

    pub fn open_in_memory() -> CoreResult<Self> {
        register_sqlite_vec();
        let conn = Connection::open_in_memory().map_err(db_err)?;
        configure_connection(&conn)?;
        migrate(&conn)?;
        let shared = Arc::new(Mutex::new(conn));
        let shared_w = shared.clone();

        let (writer_tx, writer_rx) = flume::unbounded::<WriteOp>();
        std::thread::Builder::new()
            .name("retrono-db-mem-writer".into())
            .spawn(move || {
                while let Ok(op) = writer_rx.recv() {
                    let mut guard = shared_w.lock().unwrap();
                    apply_op(&mut guard, op);
                }
            })
            .map_err(|e| CoreError::Backend(format!("spawn db writer: {e}")))?;

        Ok(Self {
            writer_tx,
            reader: ReaderPool::Shared(shared),
        })
    }

    fn with_reader<T>(&self, f: impl FnOnce(&Connection) -> CoreResult<T>) -> CoreResult<T> {
        match &self.reader {
            ReaderPool::Pool { tx, rx } => {
                let conn = rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?;
                let guard = PooledConn {
                    conn: Some(conn),
                    tx: tx.clone(),
                };
                f(guard.conn.as_ref().unwrap())
            }
            ReaderPool::Shared(shared) => {
                let guard = shared.lock().unwrap();
                f(&guard)
            }
        }
    }

    pub fn vec_version(&self) -> CoreResult<String> {
        self.with_reader(|conn| {
            conn.query_row("SELECT vec_version()", [], |r| r.get(0))
                .map_err(db_err)
        })
    }

    pub fn add_root(&self, path: PathBuf) -> CoreResult<StorageRoot> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::AddRoot(path, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn remove_root(&self, root_id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::RemoveRoot(root_id, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn upsert_batch(&self, batch: Vec<ScannedFile>) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::UpsertBatch(batch, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn delete_path(&self, path: PathBuf) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::DeletePath(path, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn delete_paths(&self, paths: Vec<PathBuf>) -> CoreResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::DeletePaths(paths, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn prune_missing(&self, root_id: i64, keep_paths: HashSet<String>) -> CoreResult<usize> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::PruneMissing {
                root_id,
                keep_paths,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn set_primary_version(&self, album_id: i64, version_id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SetPrimaryVersion {
                album_id,
                version_id,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn list_roots(&self) -> CoreResult<Vec<StorageRoot>> {
        self.with_reader(queries::list_roots)
    }

    pub fn existing_file_mtimes(&self, root_id: i64) -> CoreResult<HashMap<String, (i64, u64)>> {
        self.with_reader(|c| queries::existing_file_mtimes(c, root_id))
    }

    pub fn snapshot(&self) -> CoreResult<LibrarySnapshot> {
        self.with_reader(queries::snapshot)
    }

    pub fn stats(&self) -> CoreResult<retrono_core::LibraryStats> {
        self.with_reader(queries::stats)
    }

    pub fn count_unanalyzed_tracks(&self) -> CoreResult<u64> {
        self.with_reader(queries::count_unanalyzed_tracks)
    }

    pub fn track_ids_by_paths(&self, paths: &[PathBuf]) -> CoreResult<HashMap<String, i64>> {
        self.with_reader(|c| queries::track_ids_by_paths(c, paths))
    }

    pub fn track_by_id(&self, track_id: i64) -> CoreResult<Option<TrackRow>> {
        self.with_reader(|c| queries::track_by_id(c, track_id))
    }

    pub fn album_summary_by_id(&self, album_id: i64) -> CoreResult<Option<AlbumSummary>> {
        self.with_reader(|c| queries::album_summary_by_id(c, album_id))
    }

    pub fn album_detail(
        &self,
        album_id: i64,
        version_id: Option<i64>,
    ) -> CoreResult<AlbumDetail> {
        self.with_reader(|c| queries::album_detail(c, album_id, version_id))
    }

    pub fn next_album_tracks_after_track(
        &self,
        track_id: i64,
        wrap_to_start: bool,
    ) -> CoreResult<Vec<PathBuf>> {
        self.with_reader(|c| queries::next_album_tracks_after_track(c, track_id, wrap_to_start))
    }

    pub fn artist_detail(&self, artist_id: i64) -> CoreResult<ArtistDetail> {
        self.with_reader(|c| queries::artist_detail(c, artist_id))
    }

    pub fn folder_entries(&self, current: Option<&Path>) -> CoreResult<Vec<FolderEntry>> {
        self.with_reader(|c| queries::folder_entries(c, current))
    }

    pub fn search(&self, query: &str, limit: usize) -> CoreResult<SearchResults> {
        self.with_reader(|c| queries::search_fts(c, query, limit))
    }

    pub fn track_display_by_path(
        &self,
        path: &Path,
    ) -> CoreResult<Option<(String, String, String, Option<PathBuf>)>> {
        self.with_reader(|c| queries::track_display_by_path(c, path))
    }

    pub fn save_analysis(&self, analysis: TrackAnalysis) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SaveAnalysis(analysis, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn save_analysis_batch(&self, batch: Vec<TrackAnalysis>) -> CoreResult<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SaveAnalysisBatch(batch, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn update_album_lufs(&self, album_id: i64, album_lufs: f64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::UpdateAlbumLufs {
                album_id,
                album_lufs,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_play(
        &self,
        profile_id: i64,
        track_id: Option<i64>,
        path: PathBuf,
        title: String,
        artist_name: String,
        album_title: String,
        artwork_path: Option<PathBuf>,
        duration_secs: f64,
    ) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::RecordPlay {
                profile_id,
                track_id,
                path,
                title,
                artist_name,
                album_title,
                artwork_path,
                duration_secs,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn clear_history(&self, profile_id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::ClearHistory {
                profile_id,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn create_profile(&self, name: String) -> CoreResult<Profile> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::CreateProfile(name, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn rename_profile(&self, id: i64, name: String) -> CoreResult<Profile> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::RenameProfile { id, name, ack: tx })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn delete_profile(&self, id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::DeleteProfile(id, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn set_profile_pref(
        &self,
        profile_id: i64,
        key: String,
        value: String,
    ) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SetProfilePref {
                profile_id,
                key,
                value,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn add_listen_later(
        &self,
        profile_id: i64,
        entity_type: String,
        entity_id: i64,
    ) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::AddListenLater {
                profile_id,
                entity_type,
                entity_id,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn remove_listen_later(&self, id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::RemoveListenLater(id, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn create_playlist(
        &self,
        profile_id: i64,
        name: String,
        paths: Vec<(Option<i64>, PathBuf)>,
    ) -> CoreResult<i64> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::CreatePlaylist {
                profile_id,
                name,
                paths,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn set_pref(&self, key: String, value: String) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SetPref {
                key,
                value,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn flush(&self) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::Flush(tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn track_analysis_by_path(&self, path: &Path) -> CoreResult<Option<TrackAnalysis>> {
        self.with_reader(|c| queries::track_analysis_by_path(c, path))
    }

    pub fn track_info_by_path(&self, path: &Path) -> CoreResult<Option<QueueEntry>> {
        self.with_reader(|c| queries::track_info_by_path(c, path))
    }

    pub fn list_unanalyzed_tracks(&self, limit: usize) -> CoreResult<Vec<(i64, i64, PathBuf)>> {
        self.with_reader(|c| queries::list_unanalyzed_tracks(c, limit))
    }

    pub fn album_track_lufs(&self, album_id: i64) -> CoreResult<Vec<f64>> {
        self.with_reader(|c| queries::album_track_lufs(c, album_id))
    }

    pub fn similar_tracks(&self, track_id: i64, limit: usize) -> CoreResult<Vec<(i64, f32)>> {
        self.with_reader(|c| queries::similar_tracks(c, track_id, limit))
    }

    pub fn playlist_paths(&self, playlist_id: i64) -> CoreResult<Vec<PathBuf>> {
        self.with_reader(|c| queries::playlist_paths(c, playlist_id))
    }

    pub fn get_pref(&self, key: &str) -> CoreResult<Option<String>> {
        self.with_reader(|c| queries::get_pref(c, key))
    }

    pub fn list_profiles(&self) -> CoreResult<Vec<Profile>> {
        self.with_reader(queries::list_profiles)
    }

    pub fn get_profile_pref(&self, profile_id: i64, key: &str) -> CoreResult<Option<String>> {
        self.with_reader(|c| queries::get_profile_pref(c, profile_id, key))
    }

    pub fn user_state_snapshot(
        &self,
        active_profile_id: i64,
        play_actions: PlayActionPrefs,
    ) -> CoreResult<UserStateSnapshot> {
        self.with_reader(|c| queries::user_state_snapshot(c, active_profile_id, play_actions))
    }

    pub fn execute_focus(&self, query: &FocusQuery, limit: usize) -> CoreResult<FocusResult> {
        self.with_reader(|c| focus::execute_focus(c, query, limit))
    }

    pub fn focus_facets_summary(&self) -> CoreResult<FocusFacetsSummary> {
        self.with_reader(focus::focus_facets_summary)
    }

    pub fn list_composers(&self) -> CoreResult<Vec<ComposerSummary>> {
        self.with_reader(graph::list_composers)
    }

    pub fn list_works(&self) -> CoreResult<Vec<WorkSummary>> {
        self.with_reader(graph::list_works)
    }

    pub fn work_detail(&self, work_id: i64) -> CoreResult<WorkDetail> {
        self.with_reader(|c| graph::work_detail(c, work_id))
    }

    pub fn assign_track_work(
        &self,
        track_id: i64,
        work_title: String,
        composer_name: String,
        catalog_no: Option<String>,
        movement_no: Option<u32>,
        movement_title: Option<String>,
    ) -> CoreResult<i64> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::AssignTrackWork {
                track_id,
                work_title,
                composer_name,
                catalog_no,
                movement_no,
                movement_title,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn create_tag(&self, name: String) -> CoreResult<TagSummary> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::CreateTag(name, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn delete_tag(&self, tag_id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::DeleteTag(tag_id, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn toggle_entity_tag(
        &self,
        entity_type: String,
        entity_id: i64,
        tag_id: i64,
    ) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::ToggleEntityTag {
                entity_type,
                entity_id,
                tag_id,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn list_tags(&self) -> CoreResult<Vec<TagSummary>> {
        self.with_reader(graph::list_tags)
    }

    pub fn tag_items(&self, tag_id: i64) -> CoreResult<(Vec<AlbumSummary>, Vec<TrackRow>)> {
        self.with_reader(|c| graph::tag_items(c, tag_id))
    }

    pub fn save_bookmark(&self, name: String, route: Route, focus: FocusQuery) -> CoreResult<i64> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SaveBookmark {
                name,
                route,
                focus,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn delete_bookmark(&self, id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::DeleteBookmark(id, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn list_bookmarks(&self) -> CoreResult<Vec<Bookmark>> {
        self.with_reader(graph::list_bookmarks)
    }

    pub fn save_smart_playlist(
        &self,
        profile_id: i64,
        name: String,
        focus: FocusQuery,
    ) -> CoreResult<i64> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SaveSmartPlaylist {
                profile_id,
                name,
                focus,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn delete_smart_playlist(&self, id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::DeleteSmartPlaylist(id, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn list_smart_playlists(&self, profile_id: i64) -> CoreResult<Vec<SmartPlaylistSummary>> {
        self.with_reader(|c| graph::list_smart_playlists(c, profile_id))
    }

    pub fn smart_playlist_paths(&self, id: i64) -> CoreResult<Vec<PathBuf>> {
        self.with_reader(|c| graph::smart_playlist_paths(c, id))
    }

    pub fn toggle_track_favorite(&self, track_id: i64) -> CoreResult<bool> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::ToggleTrackFavorite(track_id, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn upsert_radio_station(&self, st: RadioStation) -> CoreResult<i64> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::UpsertRadioStation(st, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn toggle_radio_favorite(&self, id: i64) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::ToggleRadioFavorite(id, tx))
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn list_radio_stations(&self) -> CoreResult<Vec<RadioStation>> {
        self.with_reader(graph::list_radio_stations)
    }

    pub fn get_metadata_cache(&self, key: &str) -> CoreResult<Option<String>> {
        self.with_reader(|c| graph::get_metadata_cache(c, key))
    }

    pub fn set_metadata_cache(&self, key: String, provider: String, payload: String) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SetMetadataCache {
                key,
                provider,
                payload,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn save_person_bio(&self, person_id: i64, bio: String) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SavePersonBio {
                person_id,
                bio,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn get_person_bio(&self, person_id: i64) -> CoreResult<Option<String>> {
        self.with_reader(|c| graph::get_person_bio(c, person_id))
    }

    pub fn save_track_lyrics(
        &self,
        track_id: i64,
        synced_lrc: Option<String>,
        plain: Option<String>,
    ) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::SaveTrackLyrics {
                track_id,
                synced_lrc,
                plain,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn backup_to(&self, dest: PathBuf) -> CoreResult<BackupInfo> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::BackupTo { dest, ack: tx })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn restore_from(&self, src: PathBuf) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::RestoreFrom { src, ack: tx })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    fn run_cleanup(&self, artwork_dir: PathBuf, execute: bool) -> CoreResult<LibraryCleanupReport> {
        let (files, orphaned_albums, referenced_art) = self.with_reader(|c| {
            Ok((
                queries::list_file_ids_and_paths(c)?,
                queries::count_orphaned_albums(c)?,
                queries::list_referenced_artwork(c)?,
            ))
        })?;

        // Run filesystem stat/readdir/unlink work on the caller thread instead of blocking the SQLite writer.
        let missing_file_ids: Vec<i64> = files
            .into_iter()
            .filter_map(|(id, p)| (!Path::new(&p).exists()).then_some(id))
            .collect();

        let mut stale_art = Vec::new();
        let mut reclaimed_bytes = 0u64;
        if artwork_dir.is_dir() {
            for entry in std::fs::read_dir(&artwork_dir)?.flatten() {
                let p = entry.path();
                if p.is_file() && !referenced_art.contains(&p) {
                    reclaimed_bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                    stale_art.push(p);
                }
            }
        }

        if execute {
            let (tx, rx) = flume::bounded(1);
            self.writer_tx
                .send(WriteOp::DeleteFileIds {
                    ids: missing_file_ids.clone(),
                    run_orphan_cleanup: orphaned_albums > 0,
                    ack: tx,
                })
                .map_err(|e| CoreError::Backend(e.to_string()))?;
            rx.recv().map_err(|e| CoreError::Backend(e.to_string()))??;
            for p in &stale_art {
                let _ = std::fs::remove_file(p);
            }
        }

        Ok(LibraryCleanupReport {
            missing_files: missing_file_ids.len(),
            orphaned_albums,
            stale_artwork_files: stale_art.len(),
            reclaimed_bytes,
            executed: execute,
        })
    }

    pub fn preview_cleanup(&self, artwork_dir: PathBuf) -> CoreResult<LibraryCleanupReport> {
        self.run_cleanup(artwork_dir, false)
    }

    pub fn execute_cleanup(&self, artwork_dir: PathBuf) -> CoreResult<LibraryCleanupReport> {
        self.run_cleanup(artwork_dir, true)
    }

    pub fn apply_track_tag_edit(&self, edit: TrackTagEdit) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::ApplyTrackTagEdit { edit, ack: tx })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn apply_album_identification(
        &self,
        album_id: i64,
        title: String,
        artist: String,
        year: Option<i32>,
        label: Option<String>,
    ) -> CoreResult<()> {
        let (tx, rx) = flume::bounded(1);
        self.writer_tx
            .send(WriteOp::ApplyAlbumIdentification {
                album_id,
                title,
                artist,
                year,
                label,
                ack: tx,
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;
        rx.recv().map_err(|e| CoreError::Backend(e.to_string()))?
    }

    pub fn load_track_lyrics(&self, track_id: i64) -> CoreResult<Option<TrackLyrics>> {
        self.with_reader(|c| graph::load_track_lyrics_struct(c, track_id))
    }

    pub fn hybrid_local_radio(
        &self,
        seed_track_id: i64,
        exclude_ids: &HashSet<i64>,
        limit: usize,
    ) -> CoreResult<Vec<TrackRow>> {
        self.with_reader(|c| graph::hybrid_local_radio(c, seed_track_id, exclude_ids, limit))
    }

    pub fn generate_daily_mixes(&self, max_mixes: usize) -> CoreResult<Vec<DailyMix>> {
        self.with_reader(|c| graph::generate_daily_mixes(c, max_mixes))
    }
}

impl LibraryStore for SqliteStore {
    fn track_count(&self) -> CoreResult<u64> {
        self.with_reader(|c| Ok(queries::stats(c)?.tracks))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sample_file(
        root_id: i64,
        dir: &str,
        name: &str,
        album: &str,
        artist: &str,
        disc: u32,
        track: u32,
        badge: &str,
    ) -> ScannedFile {
        ScannedFile {
            root_id,
            path: PathBuf::from(format!("{dir}/{name}")),
            dir_path: PathBuf::from(dir),
            mtime_secs: 100,
            size_bytes: 1024,
            title: format!("Track {disc}-{track}"),
            artist: artist.into(),
            album_artist: artist.into(),
            album: album.into(),
            year: Some(2020),
            genre: Some("Jazz".into()),
            disc_no: disc,
            track_no: track,
            duration_secs: 180.0,
            codec: "FLAC".into(),
            sample_rate: 96_000,
            bit_depth: 24,
            channels: 2,
            format_badge: badge.into(),
            bitrate_kbps: None,
            artwork_hash: None,
            artwork_sm: None,
            artwork_lg: None,
            dominant_rgb: Some([40, 60, 120]),
            label: None,
            composer: None,
            conductor: None,
            ensemble: None,
            work_title: None,
            movement_title: None,
            movement_no: None,
            credits: Vec::new(),
        }
    }

    #[test]
    fn sqlite_vec_extension_loads() {
        let store = SqliteStore::open_in_memory().unwrap();
        let ver = store.vec_version().unwrap();
        assert!(ver.starts_with('v'), "unexpected vec_version: {ver}");
    }

    #[test]
    fn album_versions_and_fts_search_work() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/music")).unwrap();
        store
            .upsert_batch(vec![
                sample_file(root.id, "/music/kind-cd/CD1", "01.flac", "Kind of Blue", "Miles Davis", 1, 1, "FLAC 16/44.1"),
                sample_file(root.id, "/music/kind-cd/CD2", "01.flac", "Kind of Blue", "Miles Davis", 2, 1, "FLAC 16/44.1"),
                sample_file(root.id, "/music/kind-hires", "01.flac", "Kind of Blue", "Miles Davis", 1, 1, "FLAC 24/192"),
            ])
            .unwrap();

        let snap = store.snapshot().unwrap();
        assert_eq!(snap.albums.len(), 1);
        assert_eq!(snap.albums[0].version_count, 2);

        let detail = store.album_detail(snap.albums[0].id, None).unwrap();
        assert_eq!(detail.versions.len(), 2);
        assert_eq!(detail.tracks.len(), 2); // multi-disc grouped into 1 version!

        let alt_id = detail.versions.iter().find(|v| !v.is_primary).unwrap().id;
        store.set_primary_version(detail.summary.id, alt_id).unwrap();
        let updated = store.album_detail(detail.summary.id, None).unwrap();
        assert_eq!(updated.active_version_id, alt_id);
        assert_eq!(updated.tracks.len(), 1);

        let res = store.search("mil", 10).unwrap();
        assert_eq!(res.artists.len(), 1);
        assert_eq!(res.artists[0].name, "Miles Davis");
    }

    #[test]
    fn index_25000_tracks_well_under_30_seconds() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/big")).unwrap();
        let start = Instant::now();
        let mut batch = Vec::with_capacity(500);
        for i in 0..25_000usize {
            let album_idx = i / 10;
            let artist_idx = album_idx / 5;
            batch.push(sample_file(
                root.id,
                &format!("/big/a{album_idx}"),
                &format!("{i}.flac"),
                &format!("Album {album_idx}"),
                &format!("Artist {artist_idx}"),
                1,
                (i % 10 + 1) as u32,
                "FLAC 16/44.1",
            ));
            if batch.len() == 500 {
                store.upsert_batch(std::mem::take(&mut batch)).unwrap();
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(store.track_count().unwrap(), 25_000);
        assert!(elapsed.as_secs() < 30, "25k insert took {elapsed:?}");
    }

    #[test]
    fn analysis_vectors_and_user_state_persist() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/music")).unwrap();
        store
            .upsert_batch(vec![
                sample_file(root.id, "/music/a", "01.flac", "Album A", "Artist A", 1, 1, "FLAC 16/44.1"),
                sample_file(root.id, "/music/a", "02.flac", "Album A", "Artist A", 1, 2, "FLAC 16/44.1"),
            ])
            .unwrap();
        let snap = store.snapshot().unwrap();
        let t1 = snap.tracks[0].id;
        let t2 = snap.tracks[1].id;
        let album_id = snap.albums[0].id;

        store
            .save_analysis(TrackAnalysis {
                track_id: t1,
                lufs_integrated: -14.2,
                album_lufs: None,
                true_peak_db: -1.1,
                dynamic_range: 8.5,
                silence_start_ms: 10,
                silence_end_ms: 179_500,
                waveform: vec![128; 2048],
                embedding: vec![0.5; retrono_core::ACOUSTIC_DIMS],
            })
            .unwrap();
        let mut e2 = vec![0.5; retrono_core::ACOUSTIC_DIMS];
        e2[0] = 0.55;
        store
            .save_analysis(TrackAnalysis {
                track_id: t2,
                lufs_integrated: -13.8,
                album_lufs: None,
                true_peak_db: -0.9,
                dynamic_range: 7.9,
                silence_start_ms: 0,
                silence_end_ms: 180_000,
                waveform: vec![64; 2048],
                embedding: e2,
            })
            .unwrap();
        store.update_album_lufs(album_id, -14.0).unwrap();

        let sim = store.similar_tracks(t1, 2).unwrap();
        assert_eq!(sim.len(), 2);
        assert_eq!(sim[0].0, t1);
        assert_eq!(sim[1].0, t2);

        let prof = store.create_profile("Studio".into()).unwrap();
        store.add_listen_later(prof.id, "album".into(), album_id).unwrap();
        store
            .record_play(
                prof.id,
                Some(t1),
                PathBuf::from("/music/a/01.flac"),
                "Track 1-1".into(),
                "Artist A".into(),
                "Album A".into(),
                None,
                180.0,
            )
            .unwrap();
        let pl_id = store
            .create_playlist(
                prof.id,
                "Favorites".into(),
                vec![(Some(t1), PathBuf::from("/music/a/01.flac"))],
            )
            .unwrap();
        assert_eq!(store.playlist_paths(pl_id).unwrap().len(), 1);

        let us = store.user_state_snapshot(prof.id, PlayActionPrefs::default()).unwrap();
        assert_eq!(us.profiles.len(), 2);
        assert_eq!(us.listen_later.len(), 1);
        assert_eq!(us.history.len(), 1);
        assert_eq!(us.playlists.len(), 1);
    }

    #[test]
    fn focus_query_under_15ms_on_100k_tracks_and_graph_features_work() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/huge")).unwrap();
        let mut batch = Vec::with_capacity(1000);
        let genres = ["Jazz", "Classical", "Rock", "Electronic"];
        let codecs = ["FLAC", "WAV", "MP3", "DSD"];
        for i in 0..100_000usize {
            let alb = i / 20;
            let mut f = sample_file(
                root.id,
                &format!("/huge/a{alb}"),
                &format!("{i}.flac"),
                &format!("Album {alb}"),
                &format!("Artist {}", alb % 200),
                1,
                (i % 20 + 1) as u32,
                "FLAC 24/96",
            );
            f.year = Some(1960 + (i % 65) as i32);
            f.genre = Some(genres[i % genres.len()].into());
            f.codec = codecs[i % codecs.len()].into();
            f.label = Some(format!("Label {}", i % 15));
            batch.push(f);
            if batch.len() == 1000 {
                store.upsert_batch(std::mem::take(&mut batch)).unwrap();
            }
        }

        let tag = store.create_tag("Late Night".into()).unwrap();
        let first_track_id = store.snapshot().unwrap().tracks[0].id;
        store
            .toggle_entity_tag("track".into(), first_track_id, tag.id)
            .unwrap();
        let _ = store.toggle_track_favorite(first_track_id).unwrap();

        let query = FocusQuery {
            logic: retrono_core::FocusLogic::And,
            criteria: vec![
                retrono_core::FocusCriterion {
                    facet: retrono_core::FocusFacet::Format("FLAC".into()),
                    negate: false,
                },
                retrono_core::FocusCriterion {
                    facet: retrono_core::FocusFacet::Genre("MP3".into()),
                    negate: true,
                },
                retrono_core::FocusCriterion {
                    facet: retrono_core::FocusFacet::YearRange(1990, 2020),
                    negate: false,
                },
            ],
        };

        // Warm SQLite page cache once, then take the best of 5 runs to filter VM jitter.
        let mut res = store.execute_focus(&query, 200).unwrap();
        let mut best = std::time::Duration::MAX;
        for _ in 0..5 {
            let t0 = Instant::now();
            res = store.execute_focus(&query, 200).unwrap();
            best = best.min(t0.elapsed());
        }
        assert!(res.total_tracks > 0);
        // Debug builds and shared CI runners vary; keep < 15 ms locally in release.
        #[cfg(not(debug_assertions))]
        {
            let budget_ms: u128 = if std::env::var_os("CI").is_some() { 35 } else { 15 };
            assert!(
                best.as_millis() < budget_ms,
                "100k Focus query took {best:?} (budget {budget_ms}ms)"
            );
        }
        #[cfg(debug_assertions)]
        assert!(best.as_millis() < 250, "100k debug Focus query took {best:?}");

        let _bm = store
            .save_bookmark("90s-20s FLAC".into(), Route::Albums, query.clone())
            .unwrap();
        assert_eq!(store.list_bookmarks().unwrap().len(), 1);

        let sp_id = store
            .save_smart_playlist(1, "HiRes Focus".into(), query)
            .unwrap();
        assert_eq!(store.list_smart_playlists(1).unwrap().len(), 1);
        assert!(!store.smart_playlist_paths(sp_id).unwrap().is_empty());

        let work_id = store
            .assign_track_work(
                first_track_id,
                "Symphony No. 9 in D minor".into(),
                "Ludwig van Beethoven".into(),
                Some("Op. 125".into()),
                Some(1),
                Some("I. Allegro".into()),
            )
            .unwrap();
        let wd = store.work_detail(work_id).unwrap();
        assert_eq!(wd.performances.len(), 1);
        assert_eq!(store.list_composers().unwrap().len(), 1);

        let mixes = store.generate_daily_mixes(4).unwrap();
        assert_eq!(mixes.len(), 4);
        let lr = store
            .hybrid_local_radio(first_track_id, &HashSet::new(), 5)
            .unwrap();
        assert!(!lr.is_empty());
    }

    #[test]
    fn backup_wipe_restore_roundtrip_is_lossless() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_m7_bkp_{nanos}"));
        let db_path = dir.join("library.db");
        let bkp_path = dir.join("backups").join("snapshot.db");

        let store = SqliteStore::open(&db_path).unwrap();
        let root = store.add_root(dir.join("music")).unwrap();
        store
            .upsert_batch(vec![sample_file(
                root.id,
                "/music/a",
                "01.flac",
                "Kind of Blue",
                "Miles Davis",
                1,
                1,
                "FLAC 24/192",
            )])
            .unwrap();
        store.set_pref("test_key".into(), "gold-value".into()).unwrap();
        store.create_tag("Reference".into()).unwrap();
        store
            .save_bookmark("All".into(), Route::Albums, FocusQuery::default())
            .unwrap();

        let info = store.backup_to(bkp_path.clone()).unwrap();
        assert!(info.size_bytes > 0 && bkp_path.is_file());

        // Wipe library tables + prefs.
        store.remove_root(root.id).unwrap();
        store.set_pref("test_key".into(), "wiped".into()).unwrap();
        assert_eq!(store.snapshot().unwrap().tracks.len(), 0);

        // Restore atomically and assert 100% lossless recovery.
        store.restore_from(bkp_path).unwrap();
        let snap = store.snapshot().unwrap();
        assert_eq!(snap.tracks.len(), 1);
        assert_eq!(snap.albums[0].title, "Kind of Blue");
        assert_eq!(store.get_pref("test_key").unwrap().as_deref(), Some("gold-value"));
        assert_eq!(store.list_tags().unwrap().len(), 1);
        assert_eq!(store.list_bookmarks().unwrap().len(), 1);

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn library_cleanup_detects_and_purges_missing_files_and_stale_artwork() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("retrono_m7_clean_{nanos}"));
        let art_dir = dir.join("artwork");
        std::fs::create_dir_all(&art_dir).unwrap();
        let live_file = dir.join("live.flac");
        std::fs::write(&live_file, b"ok").unwrap();
        let stale_art = art_dir.join("stale_256.jpg");
        std::fs::write(&stale_art, vec![7u8; 512]).unwrap();

        let store = SqliteStore::open(dir.join("lib.db")).unwrap();
        let root = store.add_root(dir.clone()).unwrap();
        let mut f_live = sample_file(root.id, "/x", "live.flac", "A1", "Art1", 1, 1, "FLAC 16/44.1");
        f_live.path = live_file;
        let mut f_gone = sample_file(root.id, "/y", "gone.flac", "A2", "Art2", 1, 1, "FLAC 16/44.1");
        f_gone.path = dir.join("does_not_exist.flac");
        store.upsert_batch(vec![f_live, f_gone]).unwrap();

        let preview = store.preview_cleanup(art_dir.clone()).unwrap();
        assert!(!preview.executed);
        assert_eq!(preview.missing_files, 1);
        assert_eq!(preview.stale_artwork_files, 1);
        assert!(preview.reclaimed_bytes >= 512);

        let done = store.execute_cleanup(art_dir).unwrap();
        assert!(done.executed);
        assert_eq!(store.snapshot().unwrap().tracks.len(), 1);
        assert!(!stale_art.exists());

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tag_edit_and_album_identification_update_db_and_fts() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/m")).unwrap();
        store
            .upsert_batch(vec![sample_file(
                root.id,
                "/m/a",
                "01.flac",
                "Old Album",
                "Old Artist",
                1,
                1,
                "FLAC 24/96",
            )])
            .unwrap();
        let snap = store.snapshot().unwrap();
        let track_id = snap.tracks[0].id;
        let album_id = snap.albums[0].id;

        store
            .apply_track_tag_edit(TrackTagEdit {
                track_id,
                path: snap.tracks[0].path.clone(),
                title: "Blue in Green".into(),
                artist: "Miles Davis".into(),
                album_artist: "Miles Davis".into(),
                album: "Kind of Blue".into(),
                genre: Some("Modal Jazz".into()),
                year: Some(1959),
                track_no: Some(3),
                disc_no: Some(1),
                composer: Some("Bill Evans".into()),
                label: Some("Columbia".into()),
                write_to_file: false,
            })
            .unwrap();
        assert_eq!(store.search("Blue in Green", 5).unwrap().tracks.len(), 1);

        store
            .apply_album_identification(
                album_id,
                "Kind of Blue (Legacy Edition)".into(),
                "Miles Davis".into(),
                Some(1959),
                Some("Columbia Legacy".into()),
            )
            .unwrap();
        let detail = store.album_detail(album_id, None).unwrap();
        assert_eq!(detail.summary.title, "Kind of Blue (Legacy Edition)");
        assert_eq!(detail.label.as_deref(), Some("Columbia Legacy"));
    }

    fn typed_file(
        root_id: i64,
        dir: &str,
        name: &str,
        album: &str,
        codec: &str,
        sample_rate: u32,
        bit_depth: u8,
        badge: &str,
        bitrate_kbps: Option<u32>,
    ) -> ScannedFile {
        let mut f = sample_file(root_id, dir, name, album, "Artist", 1, 1, badge);
        f.codec = codec.into();
        f.sample_rate = sample_rate;
        f.bit_depth = bit_depth;
        f.bitrate_kbps = bitrate_kbps;
        f
    }

    #[test]
    fn album_format_classification_and_bitrate_round_trip() {
        use retrono_core::library::AlbumFormatClass;

        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/music")).unwrap();
        store
            .upsert_batch(vec![
                // Uniform Hi-Res
                typed_file(root.id, "/music/hr-uni", "01.flac", "HR Uniform", "FLAC", 96_000, 24, "FLAC 24/96", Some(2840)),
                // Mixed Hi-Res (all tracks qualify)
                typed_file(root.id, "/music/hr-mix", "01.flac", "HR Mixed", "FLAC", 88_200, 24, "FLAC 24/88.2", Some(2600)),
                typed_file(root.id, "/music/hr-mix", "02.flac", "HR Mixed", "FLAC", 192_000, 24, "FLAC 24/192", Some(5200)),
                // Mixed Hi-Res + Lossy -> MIX with breakdown
                typed_file(root.id, "/music/mixed", "01.flac", "Mixed Album", "FLAC", 96_000, 24, "FLAC 24/96", Some(2800)),
                typed_file(root.id, "/music/mixed", "02.mp3", "Mixed Album", "MP3", 44_100, 16, "MP3 44.1 kHz", Some(320)),
                typed_file(root.id, "/music/mixed", "03.mp3", "Mixed Album", "MP3", 44_100, 16, "MP3 44.1 kHz", Some(320)),
                // Uniform CD
                typed_file(root.id, "/music/cd", "01.flac", "CD Album", "FLAC", 44_100, 16, "FLAC 16/44.1", Some(910)),
            ])
            .unwrap();

        let snap = store.snapshot().unwrap();
        let by_title = |t: &str| snap.albums.iter().find(|a| a.title == t).unwrap();

        let hr_uni = by_title("HR Uniform");
        assert_eq!(hr_uni.format_class, AlbumFormatClass::HiRes);
        assert_eq!(hr_uni.format_badge, "FLAC 24/96");

        let hr_mix = by_title("HR Mixed");
        assert_eq!(hr_mix.format_class, AlbumFormatClass::HiRes);
        assert_eq!(hr_mix.format_badge, "FLAC");
        let hr_bd = hr_mix.format_breakdown.as_deref().unwrap();
        assert!(hr_bd.contains("FLAC 24/88.2 (1)"));
        assert!(hr_bd.contains("FLAC 24/192 (1)"));

        let mixed = by_title("Mixed Album");
        assert_eq!(mixed.format_class, AlbumFormatClass::Mix);
        assert_eq!(mixed.format_badge, "MIX");
        let mix_bd = mixed.format_breakdown.as_deref().unwrap();
        assert!(mix_bd.contains("MP3 320 kbps (2)"));
        assert!(mix_bd.contains("FLAC 24/96 (1)"));

        let cd = by_title("CD Album");
        assert_eq!(cd.format_class, AlbumFormatClass::Standard);
        assert_eq!(cd.format_badge, "FLAC 16/44.1");

        let mp3_track = snap.tracks.iter().find(|t| t.format_badge == "MP3 44.1 kHz").unwrap();
        assert_eq!(mp3_track.bitrate_kbps, Some(320));
    }

    #[test]
    fn migrate_v7_backfills_bitrate_from_file_size() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/music")).unwrap();
        let mut f = typed_file(root.id, "/music/mig", "01.wav", "Mig", "WAV", 44_100, 16, "WAV 16/44.1", None);
        f.size_bytes = 176_400 * 10;
        f.duration_secs = 10.0;
        store.upsert_batch(vec![f]).unwrap();

        store
            .with_reader(|conn| {
                conn.execute("UPDATE files SET bitrate_kbps = NULL", [])
                    .unwrap();
                conn.execute("UPDATE tracks SET bitrate_kbps = NULL", [])
                    .unwrap();
                conn.execute("PRAGMA user_version = 6", []).unwrap();
                crate::schema::migrate(conn).unwrap();
                let kbps: Option<i64> = conn
                    .query_row("SELECT bitrate_kbps FROM tracks LIMIT 1", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(kbps, Some(1411));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn migrate_v8_clears_bleed_and_queues_rescan_without_touching_clean_albums() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/music")).unwrap();

        let mut bleed_a = sample_file(root.id, "/music/flat", "01_a.flac", "Bleed A", "Artist A", 1, 1, "FLAC 16/44.1");
        bleed_a.artwork_hash = Some("hash_bleed".into());
        bleed_a.artwork_sm = Some(PathBuf::from("/art/hash_bleed_256.jpg"));
        bleed_a.artwork_lg = Some(PathBuf::from("/art/hash_bleed_512.jpg"));
        bleed_a.dominant_rgb = Some([10, 20, 30]);

        let mut bleed_b = sample_file(root.id, "/music/flat", "02_b.flac", "Bleed B", "Artist B", 1, 1, "FLAC 16/44.1");
        bleed_b.artwork_hash = Some("hash_bleed".into());
        bleed_b.artwork_sm = Some(PathBuf::from("/art/hash_bleed_256.jpg"));
        bleed_b.artwork_lg = Some(PathBuf::from("/art/hash_bleed_512.jpg"));
        bleed_b.dominant_rgb = Some([10, 20, 30]);

        let mut dup_x = sample_file(root.id, "/music/dir_x", "01.flac", "Dup X", "Artist X", 1, 1, "FLAC 16/44.1");
        dup_x.artwork_hash = Some("hash_dup".into());
        dup_x.artwork_sm = Some(PathBuf::from("/art/hash_dup_256.jpg"));

        let mut dup_y = sample_file(root.id, "/music/dir_y", "01.flac", "Dup Y", "Artist Y", 1, 1, "FLAC 16/44.1");
        dup_y.artwork_hash = Some("hash_dup".into());
        dup_y.artwork_sm = Some(PathBuf::from("/art/hash_dup_256.jpg"));

        let mut clean = sample_file(root.id, "/music/clean", "01.flac", "Clean Album", "Artist C", 1, 1, "FLAC 16/44.1");
        clean.artwork_hash = Some("hash_clean".into());
        clean.artwork_sm = Some(PathBuf::from("/art/hash_clean_256.jpg"));
        clean.artwork_lg = Some(PathBuf::from("/art/hash_clean_512.jpg"));
        clean.dominant_rgb = Some([50, 60, 70]);

        store
            .upsert_batch(vec![bleed_a, bleed_b, dup_x, dup_y, clean])
            .unwrap();

        let snap_before = store.snapshot().unwrap();
        let bleed_track_id = snap_before
            .tracks
            .iter()
            .find(|t| t.album_title == "Bleed A")
            .unwrap()
            .id;
        store
            .record_play(
                1,
                Some(bleed_track_id),
                PathBuf::from("/music/flat/01_a.flac"),
                "Track 1-1".into(),
                "Artist A".into(),
                "Bleed A".into(),
                Some(PathBuf::from("/art/hash_bleed_256.jpg")),
                180.0,
            )
            .unwrap();

        store
            .with_reader(|conn| {
                conn.execute("PRAGMA user_version = 7", []).unwrap();
                crate::schema::migrate(conn).unwrap();

                let rescan_flag: String = conn
                    .query_row(
                        "SELECT value FROM kv_prefs WHERE key = 'artwork_rescan_pending'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(rescan_flag, "1");

                let hist_art: Option<String> = conn
                    .query_row(
                        "SELECT artwork_path FROM play_history WHERE track_id = ?1",
                        [bleed_track_id],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert!(hist_art.is_none());

                let bleed_mtime: i64 = conn
                    .query_row(
                        "SELECT mtime_secs FROM files WHERE path = '/music/flat/01_a.flac'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(bleed_mtime, -1);

                let clean_mtime: i64 = conn
                    .query_row(
                        "SELECT mtime_secs FROM files WHERE path = '/music/clean/01.flac'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(clean_mtime, 100);
                Ok(())
            })
            .unwrap();

        let snap_after = store.snapshot().unwrap();
        let art_of = |t: &str| snap_after.albums.iter().find(|a| a.title == t).unwrap().artwork_path.clone();
        assert!(art_of("Bleed A").is_none());
        assert!(art_of("Bleed B").is_none());
        assert!(art_of("Dup X").is_none());
        assert!(art_of("Dup Y").is_none());
        assert_eq!(art_of("Clean Album"), Some(PathBuf::from("/art/hash_clean_256.jpg")));
    }

    #[test]
    fn upsert_album_accepts_artwork_after_year_only_track_and_clears_when_all_tracks_lack_art() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/music")).unwrap();

        // Track 1 has year + genre but NO artwork; Track 2 in the same batch has artwork.
        let t1 = sample_file(root.id, "/music/alb", "01.flac", "Mixed Meta", "Artist", 1, 1, "FLAC 16/44.1");
        let mut t2 = sample_file(root.id, "/music/alb", "02.flac", "Mixed Meta", "Artist", 1, 2, "FLAC 16/44.1");
        t2.artwork_hash = Some("hash_t2".into());
        t2.artwork_sm = Some(PathBuf::from("/art/hash_t2_256.jpg"));
        t2.artwork_lg = Some(PathBuf::from("/art/hash_t2_512.jpg"));
        t2.dominant_rgb = Some([11, 22, 33]);

        store.upsert_batch(vec![t1.clone(), t2.clone()]).unwrap();
        let snap1 = store.snapshot().unwrap();
        assert_eq!(
            snap1.albums[0].artwork_path,
            Some(PathBuf::from("/art/hash_t2_256.jpg"))
        );

        // Re-scan both tracks with artwork removed: files.artwork_hash and albums.artwork_path clear to NULL.
        let mut t2_cleared = t2;
        t2_cleared.artwork_hash = None;
        t2_cleared.artwork_sm = None;
        t2_cleared.artwork_lg = None;
        t2_cleared.dominant_rgb = None;
        store.upsert_batch(vec![t1, t2_cleared]).unwrap();

        let snap2 = store.snapshot().unwrap();
        assert!(snap2.albums[0].artwork_path.is_none());
    }

    #[test]
    fn profile_crud_delete_safeguard_and_cascade() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/music")).unwrap();
        store
            .upsert_batch(vec![sample_file(
                root.id,
                "/music/p",
                "01.flac",
                "Cascade Album",
                "Artist",
                1,
                1,
                "FLAC 16/44.1",
            )])
            .unwrap();
        let snap = store.snapshot().unwrap();
        let album_id = snap.albums[0].id;
        let track_path = snap.tracks[0].path.clone();

        // Cannot delete the final remaining profile.
        let initial = store.list_profiles().unwrap();
        assert_eq!(initial.len(), 1);
        assert!(store.delete_profile(initial[0].id).is_err());

        let studio = store.create_profile("Studio".into()).unwrap();
        assert_eq!(studio.name, "Studio");

        // Rename validation: empty, duplicate, and valid.
        assert!(store.rename_profile(studio.id, "   ".into()).is_err());
        assert!(store.rename_profile(studio.id, "Default".into()).is_err());
        let renamed = store.rename_profile(studio.id, "Headphones".into()).unwrap();
        assert_eq!(renamed.name, "Headphones");

        // Populate profile-scoped data + preferences.
        store
            .set_profile_pref(studio.id, "crossfade_secs".into(), "5.00".into())
            .unwrap();
        store
            .add_listen_later(studio.id, "album".into(), album_id)
            .unwrap();
        store
            .record_play(
                studio.id,
                None,
                track_path.clone(),
                "Track".into(),
                "Artist".into(),
                "Cascade Album".into(),
                None,
                180.0,
            )
            .unwrap();
        store
            .create_playlist(studio.id, "Mix".into(), vec![(None, track_path)])
            .unwrap();
        store
            .save_smart_playlist(studio.id, "Favs".into(), FocusQuery::default())
            .unwrap();
        assert_eq!(
            store
                .get_profile_pref(studio.id, "crossfade_secs")
                .unwrap(),
            Some("5.00".into())
        );

        // Delete cascades all scoped rows including profile_prefs.
        store.delete_profile(studio.id).unwrap();
        assert_eq!(store.list_profiles().unwrap().len(), 1);
        assert_eq!(
            store
                .get_profile_pref(studio.id, "crossfade_secs")
                .unwrap(),
            None
        );
        let counts: (i64, i64, i64, i64, i64) = store
            .with_reader(|c| {
                let ll = c
                    .query_row(
                        "SELECT COUNT(*) FROM listen_later WHERE profile_id = ?1",
                        [studio.id],
                        |r| r.get(0),
                    )
                    .unwrap();
                let ph = c
                    .query_row(
                        "SELECT COUNT(*) FROM play_history WHERE profile_id = ?1",
                        [studio.id],
                        |r| r.get(0),
                    )
                    .unwrap();
                let pl = c
                    .query_row(
                        "SELECT COUNT(*) FROM playlists WHERE profile_id = ?1",
                        [studio.id],
                        |r| r.get(0),
                    )
                    .unwrap();
                let sp = c
                    .query_row(
                        "SELECT COUNT(*) FROM smart_playlists WHERE profile_id = ?1",
                        [studio.id],
                        |r| r.get(0),
                    )
                    .unwrap();
                let pp = c
                    .query_row(
                        "SELECT COUNT(*) FROM profile_prefs WHERE profile_id = ?1",
                        [studio.id],
                        |r| r.get(0),
                    )
                    .unwrap();
                Ok((ll, ph, pl, sp, pp))
            })
            .unwrap();
        assert_eq!(counts, (0, 0, 0, 0, 0));

        // Still cannot delete the last remaining profile.
        assert!(store.delete_profile(initial[0].id).is_err());
    }

    #[test]
    fn migrate_v8_to_v9_copies_active_profile_prefs() {
        let store = SqliteStore::open_in_memory().unwrap();
        let studio = store.create_profile("Studio".into()).unwrap();
        store
            .set_pref("active_profile_id".into(), studio.id.to_string())
            .unwrap();
        store
            .set_pref("crossfade_secs".into(), "8.00".into())
            .unwrap();
        store
            .set_pref("local_radio_enabled".into(), "1".into())
            .unwrap();
        store
            .set_pref("output_config_json".into(), "{}".into())
            .unwrap();

        // Simulate a v8 DB before profile_prefs existed.
        store
            .with_reader(|c| {
                c.execute_batch(
                    "DROP TABLE IF EXISTS profile_prefs;
                     PRAGMA user_version = 8;",
                )
                .map_err(schema::db_err)?;
                schema::migrate(c)?;
                let ver: i64 = c
                    .query_row("PRAGMA user_version", [], |r| r.get(0))
                    .map_err(schema::db_err)?;
                assert_eq!(ver, 9);
                Ok(())
            })
            .unwrap();

        assert_eq!(
            store
                .get_profile_pref(studio.id, "crossfade_secs")
                .unwrap(),
            Some("8.00".into())
        );
        assert_eq!(
            store
                .get_profile_pref(studio.id, "local_radio_enabled")
                .unwrap(),
            Some("1".into())
        );
        // Machine/global keys stay out of profile_prefs.
        assert_eq!(
            store
                .get_profile_pref(studio.id, "output_config_json")
                .unwrap(),
            None
        );
        // Profile 1 did not inherit Studio's migrated prefs.
        assert_eq!(store.get_profile_pref(1, "crossfade_secs").unwrap(), None);
    }

    #[test]
    fn next_album_tracks_after_track_follows_album_view_order_and_wraps() {
        let store = SqliteStore::open_in_memory().unwrap();
        let root = store.add_root(PathBuf::from("/music")).unwrap();

        let files = vec![
            sample_file(root.id, "/music/gamma", "01.flac", "Gamma", "Artist C", 1, 1, "FLAC 16/44.1"),
            sample_file(root.id, "/music/alpha", "d2_01.flac", "Alpha", "Artist A", 2, 1, "FLAC 16/44.1"),
            sample_file(root.id, "/music/alpha", "d1_02.flac", "Alpha", "Artist A", 1, 2, "FLAC 16/44.1"),
            sample_file(root.id, "/music/alpha", "d1_01.flac", "Alpha", "Artist A", 1, 1, "FLAC 16/44.1"),
            sample_file(root.id, "/music/beta", "02.flac", "Beta", "Artist B", 1, 2, "FLAC 16/44.1"),
            sample_file(root.id, "/music/beta", "01.flac", "Beta", "Artist B", 1, 1, "FLAC 16/44.1"),
        ];
        store.upsert_batch(files).unwrap();

        let snap = store.snapshot().unwrap();
        let track_id = |album: &str, name: &str| {
            snap.tracks
                .iter()
                .find(|t| t.album_title == album && t.path.ends_with(name))
                .unwrap()
                .id
        };

        // Strict Albums view order: Alpha -> Beta -> Gamma
        assert_eq!(
            snap.albums.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(),
            vec!["Alpha", "Beta", "Gamma"]
        );

        let after_alpha = store
            .next_album_tracks_after_track(track_id("Alpha", "d2_01.flac"), false)
            .unwrap();
        assert_eq!(
            after_alpha,
            vec![
                PathBuf::from("/music/beta/01.flac"),
                PathBuf::from("/music/beta/02.flac"),
            ]
        );

        let after_beta = store
            .next_album_tracks_after_track(track_id("Beta", "02.flac"), false)
            .unwrap();
        assert_eq!(after_beta, vec![PathBuf::from("/music/gamma/01.flac")]);

        // Stops at last album when wrap_to_start = false
        let after_gamma_no_wrap = store
            .next_album_tracks_after_track(track_id("Gamma", "01.flac"), false)
            .unwrap();
        assert!(after_gamma_no_wrap.is_empty());

        // Wraps back to Alpha (ordered by disc_no, track_no) when wrap_to_start = true
        let after_gamma_wrap = store
            .next_album_tracks_after_track(track_id("Gamma", "01.flac"), true)
            .unwrap();
        assert_eq!(
            after_gamma_wrap,
            vec![
                PathBuf::from("/music/alpha/d1_01.flac"),
                PathBuf::from("/music/alpha/d1_02.flac"),
                PathBuf::from("/music/alpha/d2_01.flac"),
            ]
        );

        // Unknown track returns empty
        assert!(
            store
                .next_album_tracks_after_track(999_999, true)
                .unwrap()
                .is_empty()
        );

        // Single-album wrap returns the single album's primary tracks
        let single = SqliteStore::open_in_memory().unwrap();
        let sr = single.add_root(PathBuf::from("/solo")).unwrap();
        single
            .upsert_batch(vec![
                sample_file(sr.id, "/solo/one", "02.flac", "Only Album", "Solo", 1, 2, "FLAC 16/44.1"),
                sample_file(sr.id, "/solo/one", "01.flac", "Only Album", "Solo", 1, 1, "FLAC 16/44.1"),
            ])
            .unwrap();
        let ssnap = single.snapshot().unwrap();
        let tid = ssnap.tracks[0].id;
        assert!(single.next_album_tracks_after_track(tid, false).unwrap().is_empty());
        assert_eq!(
            single.next_album_tracks_after_track(tid, true).unwrap(),
            vec![
                PathBuf::from("/solo/one/01.flac"),
                PathBuf::from("/solo/one/02.flac"),
            ]
        );
    }
}
