pub mod queries;
pub mod schema;
pub mod writer;

use retrono_core::{
    AlbumDetail, ArtistDetail, CoreError, CoreResult, FolderEntry, LibrarySnapshot, LibraryStore,
    PlayActionPrefs, Profile, QueueEntry, ScannedFile, SearchResults, StorageRoot, TrackAnalysis,
    UserStateSnapshot,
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

    pub fn album_detail(
        &self,
        album_id: i64,
        version_id: Option<i64>,
    ) -> CoreResult<AlbumDetail> {
        self.with_reader(|c| queries::album_detail(c, album_id, version_id))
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

    pub fn user_state_snapshot(
        &self,
        active_profile_id: i64,
        play_actions: PlayActionPrefs,
    ) -> CoreResult<UserStateSnapshot> {
        self.with_reader(|c| queries::user_state_snapshot(c, active_profile_id, play_actions))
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
            artwork_hash: None,
            artwork_sm: None,
            artwork_lg: None,
            dominant_rgb: Some([40, 60, 120]),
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
}
