use crate::graph;
use crate::schema::{db_err, format_rgb, normalize_key, version_folder_key};
use retrono_core::{
    BackupInfo, CoreError, CoreResult, FocusQuery, LibraryCleanupReport, Profile, RadioStation,
    Route, ScannedFile, StorageRoot, TagSummary, TrackAnalysis, TrackTagEdit,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, backup::Backup, params};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub enum WriteOp {
    AddRoot(PathBuf, flume::Sender<CoreResult<StorageRoot>>),
    RemoveRoot(i64, flume::Sender<CoreResult<()>>),
    UpsertBatch(Vec<ScannedFile>, flume::Sender<CoreResult<()>>),
    DeletePath(PathBuf, flume::Sender<CoreResult<()>>),
    DeletePaths(Vec<PathBuf>, flume::Sender<CoreResult<()>>),
    PruneMissing {
        root_id: i64,
        keep_paths: HashSet<String>,
        ack: flume::Sender<CoreResult<usize>>,
    },
    SetPrimaryVersion {
        album_id: i64,
        version_id: i64,
        ack: flume::Sender<CoreResult<()>>,
    },
    SaveAnalysis(TrackAnalysis, flume::Sender<CoreResult<()>>),
    SaveAnalysisBatch(Vec<TrackAnalysis>, flume::Sender<CoreResult<()>>),
    UpdateAlbumLufs {
        album_id: i64,
        album_lufs: f64,
        ack: flume::Sender<CoreResult<()>>,
    },
    RecordPlay {
        profile_id: i64,
        track_id: Option<i64>,
        path: PathBuf,
        title: String,
        artist_name: String,
        album_title: String,
        artwork_path: Option<PathBuf>,
        duration_secs: f64,
        ack: flume::Sender<CoreResult<()>>,
    },
    ClearHistory {
        profile_id: i64,
        ack: flume::Sender<CoreResult<()>>,
    },
    CreateProfile(String, flume::Sender<CoreResult<Profile>>),
    RenameProfile {
        id: i64,
        name: String,
        ack: flume::Sender<CoreResult<Profile>>,
    },
    DeleteProfile(i64, flume::Sender<CoreResult<()>>),
    SetProfilePref {
        profile_id: i64,
        key: String,
        value: String,
        ack: flume::Sender<CoreResult<()>>,
    },
    AddListenLater {
        profile_id: i64,
        entity_type: String,
        entity_id: i64,
        ack: flume::Sender<CoreResult<()>>,
    },
    RemoveListenLater(i64, flume::Sender<CoreResult<()>>),
    CreatePlaylist {
        profile_id: i64,
        name: String,
        paths: Vec<(Option<i64>, PathBuf)>,
        ack: flume::Sender<CoreResult<i64>>,
    },
    SetPref {
        key: String,
        value: String,
        ack: flume::Sender<CoreResult<()>>,
    },
    CreateTag(String, flume::Sender<CoreResult<TagSummary>>),
    DeleteTag(i64, flume::Sender<CoreResult<()>>),
    ToggleEntityTag {
        entity_type: String,
        entity_id: i64,
        tag_id: i64,
        ack: flume::Sender<CoreResult<()>>,
    },
    SaveBookmark {
        name: String,
        route: Route,
        focus: FocusQuery,
        ack: flume::Sender<CoreResult<i64>>,
    },
    DeleteBookmark(i64, flume::Sender<CoreResult<()>>),
    SaveSmartPlaylist {
        profile_id: i64,
        name: String,
        focus: FocusQuery,
        ack: flume::Sender<CoreResult<i64>>,
    },
    DeleteSmartPlaylist(i64, flume::Sender<CoreResult<()>>),
    AssignTrackWork {
        track_id: i64,
        work_title: String,
        composer_name: String,
        catalog_no: Option<String>,
        movement_no: Option<u32>,
        movement_title: Option<String>,
        ack: flume::Sender<CoreResult<i64>>,
    },
    ToggleTrackFavorite(i64, flume::Sender<CoreResult<bool>>),
    UpsertRadioStation(RadioStation, flume::Sender<CoreResult<i64>>),
    ToggleRadioFavorite(i64, flume::Sender<CoreResult<()>>),
    SetMetadataCache {
        key: String,
        provider: String,
        payload: String,
        ack: flume::Sender<CoreResult<()>>,
    },
    SavePersonBio {
        person_id: i64,
        bio: String,
        ack: flume::Sender<CoreResult<()>>,
    },
    SaveTrackLyrics {
        track_id: i64,
        synced_lrc: Option<String>,
        plain: Option<String>,
        ack: flume::Sender<CoreResult<()>>,
    },
    BackupTo {
        dest: PathBuf,
        ack: flume::Sender<CoreResult<BackupInfo>>,
    },
    RestoreFrom {
        src: PathBuf,
        ack: flume::Sender<CoreResult<()>>,
    },
    CleanupLibrary {
        artwork_dir: PathBuf,
        execute: bool,
        ack: flume::Sender<CoreResult<LibraryCleanupReport>>,
    },
    DeleteFileIds {
        ids: Vec<i64>,
        run_orphan_cleanup: bool,
        ack: flume::Sender<CoreResult<()>>,
    },
    ApplyTrackTagEdit {
        edit: TrackTagEdit,
        ack: flume::Sender<CoreResult<()>>,
    },
    ApplyAlbumIdentification {
        album_id: i64,
        title: String,
        artist: String,
        year: Option<i32>,
        label: Option<String>,
        ack: flume::Sender<CoreResult<()>>,
    },
    Flush(flume::Sender<CoreResult<()>>),
}

#[derive(Default)]
struct BatchCaches {
    people: HashMap<String, i64>,
    albums: HashMap<(String, String), i64>,
    albums_year_genre_set: HashSet<i64>,
    albums_artwork_set: HashSet<i64>,
    versions: HashMap<(i64, String), i64>,
    genres: HashMap<String, i64>,
    album_genres: HashSet<(i64, i64)>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn apply_op(conn: &mut Connection, op: WriteOp) {
    match op {
        WriteOp::AddRoot(path, ack) => {
            let _ = ack.send(add_root(conn, &path));
        }
        WriteOp::RemoveRoot(id, ack) => {
            let _ = ack.send(remove_root(conn, id));
        }
        WriteOp::UpsertBatch(batch, ack) => {
            let _ = ack.send(upsert_batch(conn, &batch));
        }
        WriteOp::DeletePath(path, ack) => {
            let _ = ack.send(delete_path(conn, &path));
        }
        WriteOp::DeletePaths(paths, ack) => {
            let _ = ack.send(delete_paths(conn, &paths));
        }
        WriteOp::PruneMissing {
            root_id,
            keep_paths,
            ack,
        } => {
            let _ = ack.send(prune_missing(conn, root_id, &keep_paths));
        }
        WriteOp::SetPrimaryVersion {
            album_id,
            version_id,
            ack,
        } => {
            let _ = ack.send(set_primary_version(conn, album_id, version_id));
        }
        WriteOp::SaveAnalysis(analysis, ack) => {
            let _ = ack.send(save_analysis(conn, &analysis));
        }
        WriteOp::SaveAnalysisBatch(batch, ack) => {
            let _ = ack.send(save_analysis_batch(conn, &batch));
        }
        WriteOp::UpdateAlbumLufs {
            album_id,
            album_lufs,
            ack,
        } => {
            let _ = ack.send(update_album_lufs(conn, album_id, album_lufs));
        }
        WriteOp::RecordPlay {
            profile_id,
            track_id,
            path,
            title,
            artist_name,
            album_title,
            artwork_path,
            duration_secs,
            ack,
        } => {
            let _ = ack.send(record_play(
                conn,
                profile_id,
                track_id,
                &path,
                &title,
                &artist_name,
                &album_title,
                artwork_path.as_deref(),
                duration_secs,
            ));
        }
        WriteOp::ClearHistory { profile_id, ack } => {
            let _ = ack.send(clear_history(conn, profile_id));
        }
        WriteOp::CreateProfile(name, ack) => {
            let _ = ack.send(create_profile(conn, &name));
        }
        WriteOp::RenameProfile { id, name, ack } => {
            let _ = ack.send(rename_profile(conn, id, &name));
        }
        WriteOp::DeleteProfile(id, ack) => {
            let _ = ack.send(delete_profile(conn, id));
        }
        WriteOp::SetProfilePref {
            profile_id,
            key,
            value,
            ack,
        } => {
            let _ = ack.send(set_profile_pref(conn, profile_id, &key, &value));
        }
        WriteOp::AddListenLater {
            profile_id,
            entity_type,
            entity_id,
            ack,
        } => {
            let _ = ack.send(add_listen_later(conn, profile_id, &entity_type, entity_id));
        }
        WriteOp::RemoveListenLater(id, ack) => {
            let _ = ack.send(remove_listen_later(conn, id));
        }
        WriteOp::CreatePlaylist {
            profile_id,
            name,
            paths,
            ack,
        } => {
            let _ = ack.send(create_playlist(conn, profile_id, &name, &paths));
        }
        WriteOp::SetPref { key, value, ack } => {
            let _ = ack.send(set_pref(conn, &key, &value));
        }
        WriteOp::Flush(ack) => {
            let res = conn
                .execute_batch("PRAGMA wal_checkpoint(PASSIVE);")
                .map_err(db_err);
            let _ = ack.send(res);
        }
        WriteOp::CreateTag(name, ack) => {
            let _ = ack.send(graph::create_tag(conn, &name));
        }
        WriteOp::DeleteTag(id, ack) => {
            let _ = ack.send(graph::delete_tag(conn, id));
        }
        WriteOp::ToggleEntityTag {
            entity_type,
            entity_id,
            tag_id,
            ack,
        } => {
            let _ = ack.send(graph::toggle_entity_tag(conn, &entity_type, entity_id, tag_id));
        }
        WriteOp::SaveBookmark {
            name,
            route,
            focus,
            ack,
        } => {
            let _ = ack.send(graph::save_bookmark(conn, &name, &route, &focus));
        }
        WriteOp::DeleteBookmark(id, ack) => {
            let _ = ack.send(graph::delete_bookmark(conn, id));
        }
        WriteOp::SaveSmartPlaylist {
            profile_id,
            name,
            focus,
            ack,
        } => {
            let _ = ack.send(graph::save_smart_playlist(conn, profile_id, &name, &focus));
        }
        WriteOp::DeleteSmartPlaylist(id, ack) => {
            let _ = ack.send(graph::delete_smart_playlist(conn, id));
        }
        WriteOp::AssignTrackWork {
            track_id,
            work_title,
            composer_name,
            catalog_no,
            movement_no,
            movement_title,
            ack,
        } => {
            let _ = ack.send(graph::assign_track_work(
                conn,
                track_id,
                &work_title,
                &composer_name,
                catalog_no.as_deref(),
                movement_no,
                movement_title.as_deref(),
            ));
        }
        WriteOp::ToggleTrackFavorite(id, ack) => {
            let _ = ack.send(graph::toggle_track_favorite(conn, id));
        }
        WriteOp::UpsertRadioStation(st, ack) => {
            let _ = ack.send(graph::upsert_radio_station(conn, &st));
        }
        WriteOp::ToggleRadioFavorite(id, ack) => {
            let _ = ack.send(graph::toggle_radio_favorite(conn, id));
        }
        WriteOp::SetMetadataCache {
            key,
            provider,
            payload,
            ack,
        } => {
            let _ = ack.send(graph::set_metadata_cache(conn, &key, &provider, &payload));
        }
        WriteOp::SavePersonBio {
            person_id,
            bio,
            ack,
        } => {
            let _ = ack.send(graph::save_person_bio(conn, person_id, &bio));
        }
        WriteOp::SaveTrackLyrics {
            track_id,
            synced_lrc,
            plain,
            ack,
        } => {
            let _ = ack.send(graph::save_track_lyrics(
                conn,
                track_id,
                synced_lrc.as_deref(),
                plain.as_deref(),
            ));
        }
        WriteOp::BackupTo { dest, ack } => {
            let _ = ack.send(backup_to(conn, &dest));
        }
        WriteOp::RestoreFrom { src, ack } => {
            let _ = ack.send(restore_from(conn, &src));
        }
        WriteOp::CleanupLibrary {
            artwork_dir,
            execute,
            ack,
        } => {
            let _ = ack.send(cleanup_library(conn, &artwork_dir, execute));
        }
        WriteOp::DeleteFileIds {
            ids,
            run_orphan_cleanup,
            ack,
        } => {
            let _ = ack.send(delete_file_ids(conn, &ids, run_orphan_cleanup));
        }
        WriteOp::ApplyTrackTagEdit { edit, ack } => {
            let _ = ack.send(apply_track_tag_edit(conn, &edit));
        }
        WriteOp::ApplyAlbumIdentification {
            album_id,
            title,
            artist,
            year,
            label,
            ack,
        } => {
            let _ = ack.send(apply_album_identification(
                conn,
                album_id,
                &title,
                &artist,
                year,
                label.as_deref(),
            ));
        }
    }
}

fn add_root(conn: &mut Connection, path: &PathBuf) -> CoreResult<StorageRoot> {
    let path_str = path.to_string_lossy().to_string();
    let ts = now_secs();
    conn.execute(
        "INSERT INTO storage_roots (path, added_at) VALUES (?1, ?2)
         ON CONFLICT(path) DO NOTHING",
        params![path_str, ts],
    )
    .map_err(db_err)?;
    conn.query_row(
        "SELECT id, path, added_at FROM storage_roots WHERE path = ?1",
        params![path_str],
        |r| {
            Ok(StorageRoot {
                id: r.get(0)?,
                path: PathBuf::from(r.get::<_, String>(1)?),
                added_at: r.get(2)?,
            })
        },
    )
    .map_err(db_err)
}

fn remove_root(conn: &mut Connection, id: i64) -> CoreResult<()> {
    let tx = conn.transaction().map_err(db_err)?;
    tx.execute("DELETE FROM storage_roots WHERE id = ?1", params![id])
        .map_err(db_err)?;
    cleanup_orphans(&tx)?;
    tx.commit().map_err(db_err)
}

fn upsert_batch(conn: &mut Connection, batch: &[ScannedFile]) -> CoreResult<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction().map_err(db_err)?;
    let ts = now_secs();
    let mut caches = BatchCaches::default();
    let mut touched_albums_without_art: HashSet<i64> = HashSet::new();

    for item in batch {
        let artist_id = upsert_person(&tx, &mut caches, &item.artist)?;
        let album_artist_name = if item.album_artist.trim().is_empty() {
            item.artist.as_str()
        } else {
            item.album_artist.as_str()
        };
        let album_artist_id = upsert_person(&tx, &mut caches, album_artist_name)?;

        let album_id = upsert_album(
            &tx,
            &mut caches,
            &item.album,
            album_artist_id,
            album_artist_name,
            item.year,
            item.genre.as_deref(),
            item.artwork_sm.as_deref(),
            item.artwork_lg.as_deref(),
            item.dominant_rgb,
            ts,
        )?;

        let (folder_key, folder_label) = version_folder_key(&item.dir_path);
        let version_id = upsert_version(
            &tx,
            &mut caches,
            album_id,
            &folder_key,
            &folder_label,
            &item.format_badge,
        )?;

        if let Some(ref g) = item.genre {
            let trimmed = g.trim();
            if !trimmed.is_empty() {
                let genre_id = upsert_genre(&tx, &mut caches, trimmed)?;
                if caches.album_genres.insert((album_id, genre_id)) {
                    tx.prepare_cached(
                        "INSERT INTO entity_genres (entity_type, entity_id, genre_id)
                         VALUES ('album', ?1, ?2) ON CONFLICT DO NOTHING",
                    )
                    .map_err(db_err)?
                    .execute(params![album_id, genre_id])
                    .map_err(db_err)?;
                }
            }
        }

        let path_str = item.path.to_string_lossy().to_string();
        let dir_str = item.dir_path.to_string_lossy().to_string();
        let file_id: i64 = tx
            .prepare_cached(
                "INSERT INTO files (root_id, path, dir_path, mtime_secs, size_bytes, codec, sample_rate, bit_depth, channels, format_badge, bitrate_kbps, duration_secs, artwork_hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(path) DO UPDATE SET
                   root_id = excluded.root_id,
                   dir_path = excluded.dir_path,
                   mtime_secs = excluded.mtime_secs,
                   size_bytes = excluded.size_bytes,
                   codec = excluded.codec,
                   sample_rate = excluded.sample_rate,
                   bit_depth = excluded.bit_depth,
                   channels = excluded.channels,
                   format_badge = excluded.format_badge,
                   bitrate_kbps = excluded.bitrate_kbps,
                   duration_secs = excluded.duration_secs,
                   artwork_hash = excluded.artwork_hash
                 RETURNING id",
            )
            .map_err(db_err)?
            .query_row(
                params![
                    item.root_id,
                    path_str,
                    dir_str,
                    item.mtime_secs,
                    item.size_bytes as i64,
                    item.codec,
                    item.sample_rate as i64,
                    item.bit_depth as i64,
                    item.channels as i64,
                    item.format_badge,
                    item.bitrate_kbps.map(|b| b as i64),
                    item.duration_secs,
                    item.artwork_hash,
                ],
                |r| r.get(0),
            )
            .map_err(db_err)?;

        let composer_id = match item.composer.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(c) => Some(upsert_person(&tx, &mut caches, c)?),
            None => None,
        };
        let work_id = if let Some(ref wt) = item.work_title {
            let comp_name = item.composer.as_deref().unwrap_or(album_artist_name);
            Some(graph::upsert_work_and_performance(
                &tx,
                wt,
                composer_id,
                comp_name,
                None,
                None,
                album_id,
                version_id,
                item.conductor.as_deref(),
                item.ensemble.as_deref(),
                item.year,
                &item.format_badge,
            )?)
        } else {
            None
        };

        let track_id: i64 = tx
            .prepare_cached(
                "INSERT INTO tracks (file_id, album_id, version_id, artist_id, title, artist_name, disc_no, track_no, genre, duration_secs, format_badge,
                                     codec, sample_rate, bit_depth, channels, bitrate_kbps, year, label, root_id,
                                     composer_id, composer_name, work_id, work_title, movement_no, movement_title)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)
                 ON CONFLICT(file_id) DO UPDATE SET
                   album_id = excluded.album_id,
                   version_id = excluded.version_id,
                   artist_id = excluded.artist_id,
                   title = excluded.title,
                   artist_name = excluded.artist_name,
                   disc_no = excluded.disc_no,
                   track_no = excluded.track_no,
                   genre = excluded.genre,
                   duration_secs = excluded.duration_secs,
                   format_badge = excluded.format_badge,
                   codec = excluded.codec,
                   sample_rate = excluded.sample_rate,
                   bit_depth = excluded.bit_depth,
                   channels = excluded.channels,
                   bitrate_kbps = excluded.bitrate_kbps,
                   year = excluded.year,
                   label = excluded.label,
                   root_id = excluded.root_id,
                   composer_id = COALESCE(excluded.composer_id, tracks.composer_id),
                   composer_name = COALESCE(excluded.composer_name, tracks.composer_name),
                   work_id = COALESCE(excluded.work_id, tracks.work_id),
                   work_title = COALESCE(excluded.work_title, tracks.work_title),
                   movement_no = COALESCE(excluded.movement_no, tracks.movement_no),
                   movement_title = COALESCE(excluded.movement_title, tracks.movement_title)
                 RETURNING id",
            )
            .map_err(db_err)?
            .query_row(
                params![
                    file_id,
                    album_id,
                    version_id,
                    artist_id,
                    item.title,
                    item.artist,
                    item.disc_no as i64,
                    item.track_no as i64,
                    item.genre,
                    item.duration_secs,
                    item.format_badge,
                    item.codec,
                    item.sample_rate as i64,
                    item.bit_depth as i64,
                    item.channels as i64,
                    item.bitrate_kbps.map(|b| b as i64),
                    item.year,
                    item.label,
                    item.root_id,
                    composer_id,
                    item.composer,
                    work_id,
                    item.work_title,
                    item.movement_no.map(|n| n as i64),
                    item.movement_title,
                ],
                |r| r.get(0),
            )
            .map_err(db_err)?;

        if !item.credits.is_empty() {
            tx.prepare_cached("DELETE FROM credits WHERE entity_type = 'track' AND entity_id = ?1")
                .map_err(db_err)?
                .execute(params![track_id])
                .map_err(db_err)?;
            for (person, cat, role) in &item.credits {
                let pid = upsert_person(&tx, &mut caches, person)?;
                tx.prepare_cached(
                    "INSERT INTO credits (entity_type, entity_id, person_id, role_category, role_name)
                     VALUES ('track', ?1, ?2, ?3, ?4)",
                )
                .map_err(db_err)?
                .execute(params![track_id, pid, cat, role])
                .map_err(db_err)?;
            }
        }
        if item.label.is_some() {
            tx.prepare_cached("UPDATE albums SET label = COALESCE(?1, label) WHERE id = ?2")
                .map_err(db_err)?
                .execute(params![item.label, album_id])
                .map_err(db_err)?;
        }

        if item.artwork_sm.is_none() && item.artwork_hash.is_none() {
            touched_albums_without_art.insert(album_id);
        }

        upsert_fts_track(
            &tx,
            track_id,
            &item.title,
            &format!("{} {}", item.artist, item.album),
        )?;
    }

    for album_id in touched_albums_without_art {
        if caches.albums_artwork_set.contains(&album_id) {
            continue;
        }
        tx.prepare_cached(
            "UPDATE albums
             SET artwork_path = NULL, artwork_large_path = NULL, dominant_rgb = NULL
             WHERE id = ?1
               AND artwork_path IS NOT NULL
               AND NOT EXISTS (
                   SELECT 1 FROM tracks t
                   JOIN files f ON f.id = t.file_id
                   WHERE t.album_id = ?1 AND f.artwork_hash IS NOT NULL
               )",
        )
        .map_err(db_err)?
        .execute(params![album_id])
        .map_err(db_err)?;
    }

    tx.commit().map_err(db_err)
}

fn upsert_person(tx: &Connection, caches: &mut BatchCaches, name: &str) -> CoreResult<i64> {
    let display = if name.trim().is_empty() {
        "Unknown Artist"
    } else {
        name.trim()
    };
    let norm = normalize_key(display);
    if let Some(&id) = caches.people.get(&norm) {
        return Ok(id);
    }
    if let Some(id) = tx
        .prepare_cached("SELECT id FROM people WHERE norm_name = ?1")
        .map_err(db_err)?
        .query_row(params![norm], |r| r.get::<_, i64>(0))
        .optional()
        .map_err(db_err)?
    {
        caches.people.insert(norm, id);
        return Ok(id);
    }
    tx.prepare_cached("INSERT INTO people (name, norm_name) VALUES (?1, ?2)")
        .map_err(db_err)?
        .execute(params![display, norm])
        .map_err(db_err)?;
    let id = tx.last_insert_rowid();
    upsert_fts_artist(tx, id, display)?;
    caches.people.insert(norm, id);
    Ok(id)
}

fn upsert_genre(tx: &Connection, caches: &mut BatchCaches, name: &str) -> CoreResult<i64> {
    if let Some(&id) = caches.genres.get(name) {
        return Ok(id);
    }
    tx.prepare_cached("INSERT INTO genres (name) VALUES (?1) ON CONFLICT(name) DO NOTHING")
        .map_err(db_err)?
        .execute(params![name])
        .map_err(db_err)?;
    let id: i64 = tx
        .prepare_cached("SELECT id FROM genres WHERE name = ?1")
        .map_err(db_err)?
        .query_row(params![name], |r| r.get(0))
        .map_err(db_err)?;
    caches.genres.insert(name.to_string(), id);
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
fn upsert_album(
    tx: &Connection,
    caches: &mut BatchCaches,
    title: &str,
    artist_id: i64,
    artist_name: &str,
    year: Option<i32>,
    genre: Option<&str>,
    artwork_sm: Option<&std::path::Path>,
    artwork_lg: Option<&std::path::Path>,
    dominant_rgb: Option<[u8; 3]>,
    ts: i64,
) -> CoreResult<i64> {
    let display_title = if title.trim().is_empty() {
        "Unknown Album"
    } else {
        title.trim()
    };
    let norm_title = normalize_key(display_title);
    let norm_artist = normalize_key(artist_name);
    let key = (norm_title, norm_artist);

    let update_existing_album =
        |id: i64, caches: &mut BatchCaches| -> CoreResult<()> {
            let need_yg = (year.is_some() || genre.is_some())
                && caches.albums_year_genre_set.insert(id);
            let need_art = artwork_sm.is_some() && caches.albums_artwork_set.insert(id);
            if need_yg || need_art {
                let sm = artwork_sm.map(|p| p.to_string_lossy().to_string());
                let lg = artwork_lg.map(|p| p.to_string_lossy().to_string());
                let rgb = dominant_rgb.map(format_rgb);
                tx.prepare_cached(
                    "UPDATE albums SET
                       year = COALESCE(year, ?1),
                       genre = COALESCE(genre, ?2),
                       artwork_path = COALESCE(artwork_path, ?3),
                       artwork_large_path = COALESCE(artwork_large_path, ?4),
                       dominant_rgb = COALESCE(dominant_rgb, ?5)
                     WHERE id = ?6",
                )
                .map_err(db_err)?
                .execute(params![year, genre, sm, lg, rgb, id])
                .map_err(db_err)?;
            }
            Ok(())
        };

    if let Some(&id) = caches.albums.get(&key) {
        update_existing_album(id, caches)?;
        return Ok(id);
    }

    if let Some(id) = tx
        .prepare_cached("SELECT id FROM albums WHERE norm_title = ?1 AND norm_artist = ?2")
        .map_err(db_err)?
        .query_row(params![key.0, key.1], |r| r.get::<_, i64>(0))
        .optional()
        .map_err(db_err)?
    {
        update_existing_album(id, caches)?;
        caches.albums.insert(key, id);
        return Ok(id);
    }

    let sm = artwork_sm.map(|p| p.to_string_lossy().to_string());
    let lg = artwork_lg.map(|p| p.to_string_lossy().to_string());
    let rgb = dominant_rgb.map(format_rgb);

    tx.prepare_cached(
        "INSERT INTO albums (title, norm_title, artist_id, artist_name, norm_artist, year, genre, artwork_path, artwork_large_path, dominant_rgb, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )
    .map_err(db_err)?
    .execute(params![
        display_title,
        key.0,
        artist_id,
        artist_name,
        key.1,
        year,
        genre,
        sm,
        lg,
        rgb,
        ts
    ])
    .map_err(db_err)?;
    let id = tx.last_insert_rowid();
    upsert_fts_album(tx, id, display_title, artist_name)?;
    caches.albums.insert(key, id);
    if year.is_some() || genre.is_some() {
        caches.albums_year_genre_set.insert(id);
    }
    if sm.is_some() {
        caches.albums_artwork_set.insert(id);
    }
    Ok(id)
}

fn upsert_version(
    tx: &Connection,
    caches: &mut BatchCaches,
    album_id: i64,
    folder_key: &str,
    label: &str,
    format_badge: &str,
) -> CoreResult<i64> {
    let key = (album_id, folder_key.to_string());
    if let Some(&id) = caches.versions.get(&key) {
        return Ok(id);
    }
    if let Some(id) = tx
        .prepare_cached(
            "SELECT id FROM album_versions WHERE album_id = ?1 AND folder_key = ?2",
        )
        .map_err(db_err)?
        .query_row(params![album_id, key.1], |r| r.get::<_, i64>(0))
        .optional()
        .map_err(db_err)?
    {
        caches.versions.insert(key, id);
        return Ok(id);
    }
    let has_primary: i64 = tx
        .prepare_cached("SELECT COUNT(*) FROM album_versions WHERE album_id = ?1 AND is_primary = 1")
        .map_err(db_err)?
        .query_row(params![album_id], |r| r.get(0))
        .map_err(db_err)?;
    tx.prepare_cached(
        "INSERT INTO album_versions (album_id, folder_key, label, format_badge, is_primary)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .map_err(db_err)?
    .execute(params![
        album_id,
        key.1,
        label,
        format_badge,
        i64::from(has_primary == 0)
    ])
    .map_err(db_err)?;
    let id = tx.last_insert_rowid();
    caches.versions.insert(key, id);
    Ok(id)
}

fn upsert_fts_track(tx: &Connection, id: i64, title: &str, subtitle: &str) -> CoreResult<()> {
    tx.prepare_cached("DELETE FROM fts_tracks WHERE rowid = ?1")
        .map_err(db_err)?
        .execute(params![id])
        .map_err(db_err)?;
    tx.prepare_cached("INSERT INTO fts_tracks (rowid, title, subtitle) VALUES (?1, ?2, ?3)")
        .map_err(db_err)?
        .execute(params![id, title, subtitle])
        .map_err(db_err)?;
    Ok(())
}

fn upsert_fts_album(tx: &Connection, id: i64, title: &str, subtitle: &str) -> CoreResult<()> {
    tx.prepare_cached("DELETE FROM fts_albums WHERE rowid = ?1")
        .map_err(db_err)?
        .execute(params![id])
        .map_err(db_err)?;
    tx.prepare_cached("INSERT INTO fts_albums (rowid, title, subtitle) VALUES (?1, ?2, ?3)")
        .map_err(db_err)?
        .execute(params![id, title, subtitle])
        .map_err(db_err)?;
    Ok(())
}

fn upsert_fts_artist(tx: &Connection, id: i64, title: &str) -> CoreResult<()> {
    tx.prepare_cached("DELETE FROM fts_artists WHERE rowid = ?1")
        .map_err(db_err)?
        .execute(params![id])
        .map_err(db_err)?;
    tx.prepare_cached("INSERT INTO fts_artists (rowid, title) VALUES (?1, ?2)")
        .map_err(db_err)?
        .execute(params![id, title])
        .map_err(db_err)?;
    Ok(())
}

fn delete_path(conn: &mut Connection, path: &PathBuf) -> CoreResult<()> {
    let path_str = path.to_string_lossy().to_string();
    let tx = conn.transaction().map_err(db_err)?;
    tx.execute("DELETE FROM files WHERE path = ?1", params![path_str])
        .map_err(db_err)?;
    cleanup_orphans(&tx)?;
    tx.commit().map_err(db_err)
}

fn delete_paths(conn: &mut Connection, paths: &[PathBuf]) -> CoreResult<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction().map_err(db_err)?;
    for path in paths {
        let path_str = path.to_string_lossy().to_string();
        tx.prepare_cached("DELETE FROM files WHERE path = ?1")
            .map_err(db_err)?
            .execute(params![path_str])
            .map_err(db_err)?;
    }
    cleanup_orphans(&tx)?;
    tx.commit().map_err(db_err)
}

fn prune_missing(
    conn: &mut Connection,
    root_id: i64,
    keep_paths: &HashSet<String>,
) -> CoreResult<usize> {
    let existing: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT path FROM files WHERE root_id = ?1")
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![root_id], |r| r.get::<_, String>(0))
            .map_err(db_err)?;
        rows.filter_map(Result::ok).collect()
    };

    let missing: Vec<String> = existing
        .into_iter()
        .filter(|p| !keep_paths.contains(p))
        .collect();
    if missing.is_empty() {
        return Ok(0);
    }

    let tx = conn.transaction().map_err(db_err)?;
    for p in &missing {
        tx.prepare_cached("DELETE FROM files WHERE path = ?1")
            .map_err(db_err)?
            .execute(params![p])
            .map_err(db_err)?;
    }
    cleanup_orphans(&tx)?;
    tx.commit().map_err(db_err)?;
    Ok(missing.len())
}

fn set_primary_version(conn: &mut Connection, album_id: i64, version_id: i64) -> CoreResult<()> {
    let tx = conn.transaction().map_err(db_err)?;
    let exists: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM album_versions WHERE id = ?1 AND album_id = ?2",
            params![version_id, album_id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    if exists == 0 {
        return Err(CoreError::Backend("album version not found".into()));
    }
    tx.execute(
        "UPDATE album_versions SET is_primary = 0 WHERE album_id = ?1",
        params![album_id],
    )
    .map_err(db_err)?;
    tx.execute(
        "UPDATE album_versions SET is_primary = 1 WHERE id = ?1 AND album_id = ?2",
        params![version_id, album_id],
    )
    .map_err(db_err)?;
    tx.commit().map_err(db_err)
}

fn cleanup_orphans(tx: &Connection) -> CoreResult<()> {
    tx.execute(
        "DELETE FROM album_versions
         WHERE NOT EXISTS (SELECT 1 FROM tracks t WHERE t.version_id = album_versions.id)",
        [],
    )
    .map_err(db_err)?;
    tx.execute(
        "DELETE FROM albums
         WHERE NOT EXISTS (SELECT 1 FROM album_versions v WHERE v.album_id = albums.id)",
        [],
    )
    .map_err(db_err)?;
    tx.execute(
        "DELETE FROM people
         WHERE NOT EXISTS (SELECT 1 FROM tracks t WHERE t.artist_id = people.id)
           AND NOT EXISTS (SELECT 1 FROM albums a WHERE a.artist_id = people.id)",
        [],
    )
    .map_err(db_err)?;
    tx.execute(
        "DELETE FROM fts_tracks
         WHERE NOT EXISTS (SELECT 1 FROM tracks t WHERE t.id = fts_tracks.rowid)",
        [],
    )
    .map_err(db_err)?;
    tx.execute(
        "DELETE FROM fts_albums
         WHERE NOT EXISTS (SELECT 1 FROM albums a WHERE a.id = fts_albums.rowid)",
        [],
    )
    .map_err(db_err)?;
    tx.execute(
        "DELETE FROM fts_artists
         WHERE NOT EXISTS (SELECT 1 FROM people p WHERE p.id = fts_artists.rowid)",
        [],
    )
    .map_err(db_err)?;
    tx.execute(
        "DELETE FROM genres
         WHERE NOT EXISTS (SELECT 1 FROM entity_genres eg WHERE eg.genre_id = genres.id)",
        [],
    )
    .map_err(db_err)?;
    Ok(())
}

fn save_analysis_one(tx: &Connection, a: &TrackAnalysis) -> CoreResult<()> {
    tx.prepare_cached(
        "INSERT INTO audio_analysis (track_id, lufs_integrated, album_lufs, true_peak_db, dynamic_range, silence_start_ms, silence_end_ms, waveform_blob)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(track_id) DO UPDATE SET
           lufs_integrated = excluded.lufs_integrated,
           album_lufs = COALESCE(excluded.album_lufs, audio_analysis.album_lufs),
           true_peak_db = excluded.true_peak_db,
           dynamic_range = excluded.dynamic_range,
           silence_start_ms = excluded.silence_start_ms,
           silence_end_ms = excluded.silence_end_ms,
           waveform_blob = excluded.waveform_blob",
    )
    .map_err(db_err)?
    .execute(params![
        a.track_id,
        a.lufs_integrated,
        a.album_lufs,
        a.true_peak_db,
        a.dynamic_range,
        a.silence_start_ms as i64,
        a.silence_end_ms as i64,
        a.waveform,
    ])
    .map_err(db_err)?;

    if a.embedding.len() == retrono_core::ACOUSTIC_DIMS {
        let mut bytes = Vec::with_capacity(a.embedding.len() * 4);
        for &v in &a.embedding {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        tx.prepare_cached("DELETE FROM vec_tracks WHERE track_id = ?1")
            .map_err(db_err)?
            .execute(params![a.track_id])
            .map_err(db_err)?;
        tx.prepare_cached("INSERT INTO vec_tracks (track_id, embedding) VALUES (?1, ?2)")
            .map_err(db_err)?
            .execute(params![a.track_id, bytes])
            .map_err(db_err)?;
    }

    tx.prepare_cached("UPDATE tracks SET dynamic_range = ?1 WHERE id = ?2")
        .map_err(db_err)?
        .execute(params![a.dynamic_range, a.track_id])
        .map_err(db_err)?;
    Ok(())
}

fn save_analysis(conn: &mut Connection, a: &TrackAnalysis) -> CoreResult<()> {
    let tx = conn.transaction().map_err(db_err)?;
    save_analysis_one(&tx, a)?;
    tx.commit().map_err(db_err)
}

fn save_analysis_batch(conn: &mut Connection, batch: &[TrackAnalysis]) -> CoreResult<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction().map_err(db_err)?;
    for a in batch {
        save_analysis_one(&tx, a)?;
    }
    tx.commit().map_err(db_err)
}

fn update_album_lufs(conn: &mut Connection, album_id: i64, album_lufs: f64) -> CoreResult<()> {
    conn.execute(
        "UPDATE audio_analysis SET album_lufs = ?1
         WHERE track_id IN (SELECT id FROM tracks WHERE album_id = ?2)",
        params![album_lufs, album_id],
    )
    .map_err(db_err)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn record_play(
    conn: &mut Connection,
    profile_id: i64,
    track_id: Option<i64>,
    path: &std::path::Path,
    title: &str,
    artist_name: &str,
    album_title: &str,
    artwork_path: Option<&std::path::Path>,
    duration_secs: f64,
) -> CoreResult<()> {
    let ts = now_secs();
    let path_str = path.to_string_lossy().to_string();
    let art_str = artwork_path.map(|p| p.to_string_lossy().to_string());
    conn.execute(
        "INSERT INTO play_history (profile_id, track_id, path, title, artist_name, album_title, artwork_path, duration_secs, played_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![profile_id, track_id, path_str, title, artist_name, album_title, art_str, duration_secs, ts],
    )
    .map_err(db_err)?;
    if let Some(tid) = track_id {
        let _ = conn.execute(
            "UPDATE tracks SET play_count = play_count + 1 WHERE id = ?1",
            params![tid],
        );
    }
    Ok(())
}

fn clear_history(conn: &mut Connection, profile_id: i64) -> CoreResult<()> {
    conn.execute("DELETE FROM play_history WHERE profile_id = ?1", params![profile_id])
        .map_err(db_err)?;
    Ok(())
}

fn create_profile(conn: &mut Connection, name: &str) -> CoreResult<Profile> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Backend("profile name cannot be empty".into()));
    }
    let ts = now_secs();
    conn.execute(
        "INSERT INTO profiles (name, created_at) VALUES (?1, ?2) ON CONFLICT(name) DO NOTHING",
        params![trimmed, ts],
    )
    .map_err(db_err)?;
    conn.query_row(
        "SELECT id, name, created_at FROM profiles WHERE name = ?1",
        params![trimmed],
        |r| {
            Ok(Profile {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
            })
        },
    )
    .map_err(db_err)
}

fn rename_profile(conn: &mut Connection, id: i64, name: &str) -> CoreResult<Profile> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Backend("profile name cannot be empty".into()));
    }
    let conflict: Option<i64> = conn
        .query_row(
            "SELECT id FROM profiles WHERE name = ?1 AND id != ?2",
            params![trimmed, id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    if conflict.is_some() {
        return Err(CoreError::Backend(format!(
            "profile '{trimmed}' already exists"
        )));
    }
    let updated = conn
        .execute(
            "UPDATE profiles SET name = ?1 WHERE id = ?2",
            params![trimmed, id],
        )
        .map_err(db_err)?;
    if updated == 0 {
        return Err(CoreError::Backend("profile not found".into()));
    }
    conn.query_row(
        "SELECT id, name, created_at FROM profiles WHERE id = ?1",
        params![id],
        |r| {
            Ok(Profile {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
            })
        },
    )
    .map_err(db_err)
}

fn delete_profile(conn: &mut Connection, id: i64) -> CoreResult<()> {
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))
        .map_err(db_err)?;
    if count <= 1 {
        return Err(CoreError::Backend(
            "cannot delete the last remaining profile".into(),
        ));
    }
    let deleted = conn
        .execute("DELETE FROM profiles WHERE id = ?1", params![id])
        .map_err(db_err)?;
    if deleted == 0 {
        return Err(CoreError::Backend("profile not found".into()));
    }
    Ok(())
}

fn set_profile_pref(
    conn: &mut Connection,
    profile_id: i64,
    key: &str,
    value: &str,
) -> CoreResult<()> {
    conn.execute(
        "INSERT INTO profile_prefs (profile_id, key, value) VALUES (?1, ?2, ?3)
         ON CONFLICT(profile_id, key) DO UPDATE SET value = excluded.value",
        params![profile_id, key, value],
    )
    .map_err(db_err)?;
    Ok(())
}

fn add_listen_later(
    conn: &mut Connection,
    profile_id: i64,
    entity_type: &str,
    entity_id: i64,
) -> CoreResult<()> {
    let ts = now_secs();
    conn.execute(
        "INSERT INTO listen_later (profile_id, entity_type, entity_id, added_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(profile_id, entity_type, entity_id) DO NOTHING",
        params![profile_id, entity_type, entity_id, ts],
    )
    .map_err(db_err)?;
    Ok(())
}

fn remove_listen_later(conn: &mut Connection, id: i64) -> CoreResult<()> {
    conn.execute("DELETE FROM listen_later WHERE id = ?1", params![id])
        .map_err(db_err)?;
    Ok(())
}

fn create_playlist(
    conn: &mut Connection,
    profile_id: i64,
    name: &str,
    paths: &[(Option<i64>, PathBuf)],
) -> CoreResult<i64> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Backend("playlist name cannot be empty".into()));
    }
    let ts = now_secs();
    let tx = conn.transaction().map_err(db_err)?;
    tx.execute(
        "INSERT INTO playlists (profile_id, name, created_at) VALUES (?1, ?2, ?3)",
        params![profile_id, trimmed, ts],
    )
    .map_err(db_err)?;
    let playlist_id = tx.last_insert_rowid();
    for (pos, (track_id, path)) in paths.iter().enumerate() {
        tx.prepare_cached(
            "INSERT INTO playlist_items (playlist_id, position, track_id, path)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(db_err)?
        .execute(params![
            playlist_id,
            pos as i64,
            track_id,
            path.to_string_lossy().to_string()
        ])
        .map_err(db_err)?;
    }
    tx.commit().map_err(db_err)?;
    Ok(playlist_id)
}

fn set_pref(conn: &mut Connection, key: &str, value: &str) -> CoreResult<()> {
    conn.execute(
        "INSERT INTO kv_prefs (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(db_err)?;
    Ok(())
}

fn backup_to(conn: &mut Connection, dest: &Path) -> CoreResult<BackupInfo> {
    if dest
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CoreError::Unsupported(
            "backup destination must not contain parent directory traversal ('..')".into(),
        ));
    }
    if dest.file_name().is_none() {
        return Err(CoreError::Unsupported(
            "backup destination must include a file name".into(),
        ));
    }
    if let Ok(meta) = std::fs::symlink_metadata(dest) {
        if meta.file_type().is_symlink() {
            return Err(CoreError::Unsupported(
                "backup destination must not be a symlink".into(),
            ));
        }
    }
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut tmp_os = dest.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);
    if let Ok(meta) = std::fs::symlink_metadata(&tmp) {
        if meta.file_type().is_symlink() {
            return Err(CoreError::Unsupported(
                "backup temporary file must not be a symlink".into(),
            ));
        }
    }
    let _ = std::fs::remove_file(&tmp);
    let tmp_str = tmp.to_string_lossy().to_string();
    conn.execute("VACUUM INTO ?1", params![tmp_str])
        .map_err(db_err)?;
    std::fs::rename(&tmp, dest)?;
    let size_bytes = std::fs::metadata(dest)?.len();
    Ok(BackupInfo {
        path: dest.to_path_buf(),
        size_bytes,
        created_epoch_secs: now_secs(),
    })
}

fn restore_from(conn: &mut Connection, src: &Path) -> CoreResult<()> {
    if !src.is_file() {
        return Err(CoreError::Backend(format!(
            "backup file not found: {}",
            src.display()
        )));
    }
    let src_conn = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(db_err)?;
    let check: String = src_conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(db_err)?;
    if !check.eq_ignore_ascii_case("ok") {
        return Err(CoreError::Backend(format!("backup integrity check failed: {check}")));
    }
    let has_tracks: i64 = src_conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('tracks','albums')",
            [],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    if has_tracks < 2 {
        return Err(CoreError::Backend(
            "backup database is missing required library tables".into(),
        ));
    }

    {
        let backup = Backup::new(&src_conn, conn).map_err(db_err)?;
        backup
            .run_to_completion(256, Duration::from_millis(5), None)
            .map_err(db_err)?;
    }
    drop(src_conn);
    crate::schema::migrate(conn)?;
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    Ok(())
}

fn delete_file_ids(
    conn: &mut Connection,
    ids: &[i64],
    run_orphan_cleanup: bool,
) -> CoreResult<()> {
    if !ids.is_empty() {
        let tx = conn.transaction().map_err(db_err)?;
        for fid in ids {
            tx.prepare_cached("DELETE FROM tracks WHERE file_id = ?1")
                .map_err(db_err)?
                .execute(params![fid])
                .map_err(db_err)?;
            tx.prepare_cached("DELETE FROM files WHERE id = ?1")
                .map_err(db_err)?
                .execute(params![fid])
                .map_err(db_err)?;
        }
        cleanup_orphans(&tx)?;
        tx.commit().map_err(db_err)?;
    } else if run_orphan_cleanup {
        let tx = conn.transaction().map_err(db_err)?;
        cleanup_orphans(&tx)?;
        tx.commit().map_err(db_err)?;
    }
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA optimize;");
    Ok(())
}

fn cleanup_library(
    conn: &mut Connection,
    artwork_dir: &Path,
    execute: bool,
) -> CoreResult<LibraryCleanupReport> {
    let mut missing_file_ids: Vec<i64> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, path FROM files")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(db_err)?;
        for row in rows.flatten() {
            if !Path::new(&row.1).exists() {
                missing_file_ids.push(row.0);
            }
        }
    }

    let orphaned_albums: usize = conn
        .query_row(
            "SELECT COUNT(*) FROM albums a
             WHERE NOT EXISTS (SELECT 1 FROM tracks t WHERE t.album_id = a.id)",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map_err(db_err)? as usize;

    let mut referenced_art = HashSet::new();
    {
        let mut stmt = conn
            .prepare("SELECT artwork_path, artwork_large_path FROM albums")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(db_err)?;
        for row in rows.flatten() {
            if let Some(p) = row.0 {
                referenced_art.insert(PathBuf::from(p));
            }
            if let Some(p) = row.1 {
                referenced_art.insert(PathBuf::from(p));
            }
        }
    }

    let mut stale_art = Vec::new();
    let mut reclaimed_bytes = 0u64;
    if artwork_dir.is_dir() {
        for entry in std::fs::read_dir(artwork_dir)?.flatten() {
            let p = entry.path();
            if p.is_file() && !referenced_art.contains(&p) {
                reclaimed_bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                stale_art.push(p);
            }
        }
    }

    if execute {
        if !missing_file_ids.is_empty() {
            let tx = conn.transaction().map_err(db_err)?;
            for fid in &missing_file_ids {
                tx.execute("DELETE FROM tracks WHERE file_id = ?1", params![fid])
                    .map_err(db_err)?;
                tx.execute("DELETE FROM files WHERE id = ?1", params![fid])
                    .map_err(db_err)?;
            }
            cleanup_orphans(&tx)?;
            tx.commit().map_err(db_err)?;
        } else if orphaned_albums > 0 {
            let tx = conn.transaction().map_err(db_err)?;
            cleanup_orphans(&tx)?;
            tx.commit().map_err(db_err)?;
        }
        for p in &stale_art {
            let _ = std::fs::remove_file(p);
        }
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA optimize;");
    }

    Ok(LibraryCleanupReport {
        missing_files: missing_file_ids.len(),
        orphaned_albums,
        stale_artwork_files: stale_art.len(),
        reclaimed_bytes,
        executed: execute,
    })
}

fn ensure_person_simple(tx: &Connection, name: &str) -> CoreResult<i64> {
    let norm = normalize_key(name);
    if let Some(id) = tx
        .query_row(
            "SELECT id FROM people WHERE norm_name = ?1",
            params![norm],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
    {
        return Ok(id);
    }
    tx.execute(
        "INSERT INTO people (name, norm_name) VALUES (?1, ?2)",
        params![name.trim(), norm],
    )
    .map_err(db_err)?;
    let id = tx.last_insert_rowid();
    let _ = tx.execute(
        "INSERT INTO fts_artists (rowid, title) VALUES (?1, ?2)",
        params![id, name.trim()],
    );
    Ok(id)
}

fn apply_track_tag_edit(conn: &mut Connection, edit: &TrackTagEdit) -> CoreResult<()> {
    let tx = conn.transaction().map_err(db_err)?;
    let (album_id, file_id): (i64, i64) = tx
        .query_row(
            "SELECT album_id, file_id FROM tracks WHERE id = ?1",
            params![edit.track_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db_err)?;

    let artist_name = if edit.artist.trim().is_empty() {
        "Unknown Artist"
    } else {
        edit.artist.trim()
    };
    let aa_name = if edit.album_artist.trim().is_empty() {
        artist_name
    } else {
        edit.album_artist.trim()
    };
    let artist_id = ensure_person_simple(&tx, artist_name)?;
    let aa_id = ensure_person_simple(&tx, aa_name)?;
    let title = edit.title.trim();
    let album_title = edit.album.trim();
    let genre = edit
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let composer = edit
        .composer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let label = edit
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    tx.execute(
        "UPDATE tracks
         SET title = ?1, artist_id = ?2, artist_name = ?3, genre = ?4, year = ?5,
             track_no = COALESCE(?6, track_no), disc_no = COALESCE(?7, disc_no),
             composer_name = ?8, label = ?9
         WHERE id = ?10",
        params![
            title,
            artist_id,
            artist_name,
            genre,
            edit.year,
            edit.track_no,
            edit.disc_no,
            composer,
            label,
            edit.track_id
        ],
    )
    .map_err(db_err)?;

    if !album_title.is_empty() {
        tx.execute(
            "UPDATE albums
             SET title = ?1, norm_title = ?2, artist_id = ?3, artist_name = ?4, norm_artist = ?5,
                 year = COALESCE(?6, year), genre = COALESCE(?7, genre),
                 label = COALESCE(?8, label)
             WHERE id = ?9",
            params![
                album_title,
                normalize_key(album_title),
                aa_id,
                aa_name,
                normalize_key(aa_name),
                edit.year,
                genre,
                label,
                album_id
            ],
        )
        .map_err(db_err)?;
    }

    if let Ok(meta) = std::fs::metadata(&edit.path) {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let _ = tx.execute(
            "UPDATE files SET mtime_secs = ?1, size_bytes = ?2 WHERE id = ?3",
            params![mtime, meta.len() as i64, file_id],
        );
    }

    tx.execute("DELETE FROM fts_tracks WHERE rowid = ?1", params![edit.track_id])
        .map_err(db_err)?;
    tx.execute(
        "INSERT INTO fts_tracks (rowid, title, subtitle) VALUES (?1, ?2, ?3)",
        params![edit.track_id, title, format!("{artist_name} {album_title}")],
    )
    .map_err(db_err)?;
    tx.execute("DELETE FROM fts_albums WHERE rowid = ?1", params![album_id])
        .map_err(db_err)?;
    tx.execute(
        "INSERT INTO fts_albums (rowid, title, subtitle) VALUES (?1, ?2, ?3)",
        params![album_id, album_title, aa_name],
    )
    .map_err(db_err)?;

    tx.commit().map_err(db_err)?;
    Ok(())
}

fn apply_album_identification(
    conn: &mut Connection,
    album_id: i64,
    title: &str,
    artist: &str,
    year: Option<i32>,
    label: Option<&str>,
) -> CoreResult<()> {
    let tx = conn.transaction().map_err(db_err)?;
    let artist_id = ensure_person_simple(&tx, artist)?;
    let trimmed_title = title.trim();
    let trimmed_artist = artist.trim();
    let norm = normalize_key(trimmed_title);
    tx.execute(
        "UPDATE albums
         SET title = ?1, norm_title = ?2, artist_id = ?3, artist_name = ?4, norm_artist = ?5,
             year = COALESCE(?6, year), label = COALESCE(?7, label)
         WHERE id = ?8",
        params![
            trimmed_title,
            norm,
            artist_id,
            trimmed_artist,
            normalize_key(trimmed_artist),
            year,
            label,
            album_id
        ],
    )
    .map_err(db_err)?;
    tx.execute(
        "UPDATE tracks SET year = COALESCE(?1, year), label = COALESCE(?2, label) WHERE album_id = ?3",
        params![year, label, album_id],
    )
    .map_err(db_err)?;
    tx.execute("DELETE FROM fts_albums WHERE rowid = ?1", params![album_id])
        .map_err(db_err)?;
    tx.execute(
        "INSERT INTO fts_albums (rowid, title, subtitle) VALUES (?1, ?2, ?3)",
        params![album_id, trimmed_title, trimmed_artist],
    )
    .map_err(db_err)?;
    tx.commit().map_err(db_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_to_rejects_parent_dir_traversal() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::schema::configure_connection(&conn).unwrap();
        crate::schema::migrate(&conn).unwrap();
        let err = backup_to(&mut conn, Path::new("backups/../escape.db")).unwrap_err();
        assert!(err.to_string().contains(".."), "unexpected error: {err}");
    }
}
