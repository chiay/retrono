use retrono_core::{CoreError, CoreResult};
use rusqlite::{Connection, ffi::sqlite3_auto_extension};
use std::sync::Once;

static VEC_INIT: Once = Once::new();

pub fn register_sqlite_vec() {
    VEC_INIT.call_once(|| {
        // SAFETY: `sqlite3_vec_init` matches SQLite's auto-extension entrypoint ABI.
        unsafe {
            sqlite3_auto_extension(Some(std::mem::transmute::<
                *const (),
                unsafe extern "C" fn(
                    *mut rusqlite::ffi::sqlite3,
                    *mut *mut std::ffi::c_char,
                    *const rusqlite::ffi::sqlite3_api_routines,
                ) -> std::ffi::c_int,
            >(sqlite_vec::sqlite3_vec_init as *const ())));
        }
    });
}

pub fn configure_connection(conn: &Connection) -> CoreResult<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA mmap_size = 268435456;
         PRAGMA cache_size = -64000;
         PRAGMA temp_store = MEMORY;
         PRAGMA busy_timeout = 5000;",
    )
    .map_err(db_err)
}

pub fn migrate(conn: &Connection) -> CoreResult<()> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(db_err)?;

    if version < 1 {
        migrate_v1(conn)?;
    }
    if version < 2 {
        migrate_v2(conn)?;
    }
    if version < 3 {
        migrate_v3(conn)?;
    }
    Ok(())
}

fn migrate_v3(conn: &Connection) -> CoreResult<()> {
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_albums_artist ON albums(artist_id);
         CREATE INDEX IF NOT EXISTS idx_album_versions_album_primary ON album_versions(album_id, is_primary);
         CREATE INDEX IF NOT EXISTS idx_tracks_version ON tracks(version_id);
         PRAGMA user_version = 3;",
    )
    .map_err(db_err)
}

fn migrate_v1(conn: &Connection) -> CoreResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS storage_roots (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            path TEXT NOT NULL UNIQUE,
            added_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS people (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            norm_name TEXT NOT NULL UNIQUE
        );

        CREATE TABLE IF NOT EXISTS albums (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            norm_title TEXT NOT NULL,
            artist_id INTEGER REFERENCES people(id) ON DELETE SET NULL,
            artist_name TEXT NOT NULL,
            norm_artist TEXT NOT NULL,
            year INTEGER,
            genre TEXT,
            artwork_path TEXT,
            artwork_large_path TEXT,
            dominant_rgb TEXT,
            added_at INTEGER NOT NULL,
            UNIQUE(norm_title, norm_artist)
        );

        CREATE TABLE IF NOT EXISTS album_versions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
            folder_key TEXT NOT NULL,
            label TEXT NOT NULL,
            format_badge TEXT NOT NULL,
            is_primary INTEGER NOT NULL DEFAULT 0,
            UNIQUE(album_id, folder_key)
        );

        CREATE TABLE IF NOT EXISTS files (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            root_id INTEGER NOT NULL REFERENCES storage_roots(id) ON DELETE CASCADE,
            path TEXT NOT NULL UNIQUE,
            dir_path TEXT NOT NULL,
            mtime_secs INTEGER NOT NULL,
            size_bytes INTEGER NOT NULL,
            codec TEXT NOT NULL,
            sample_rate INTEGER NOT NULL,
            bit_depth INTEGER NOT NULL,
            channels INTEGER NOT NULL,
            format_badge TEXT NOT NULL,
            duration_secs REAL NOT NULL,
            artwork_hash TEXT
        );

        CREATE TABLE IF NOT EXISTS tracks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_id INTEGER NOT NULL UNIQUE REFERENCES files(id) ON DELETE CASCADE,
            album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
            version_id INTEGER NOT NULL REFERENCES album_versions(id) ON DELETE CASCADE,
            artist_id INTEGER REFERENCES people(id) ON DELETE SET NULL,
            title TEXT NOT NULL,
            artist_name TEXT NOT NULL,
            disc_no INTEGER NOT NULL DEFAULT 1,
            track_no INTEGER NOT NULL DEFAULT 0,
            genre TEXT,
            duration_secs REAL NOT NULL,
            format_badge TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS credits (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            entity_type TEXT NOT NULL,
            entity_id INTEGER NOT NULL,
            person_id INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
            role_category TEXT NOT NULL,
            role_name TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS genres (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            parent_id INTEGER REFERENCES genres(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS entity_genres (
            entity_type TEXT NOT NULL,
            entity_id INTEGER NOT NULL,
            genre_id INTEGER NOT NULL REFERENCES genres(id) ON DELETE CASCADE,
            PRIMARY KEY (entity_type, entity_id, genre_id)
        );

        CREATE TABLE IF NOT EXISTS audio_analysis (
            track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
            lufs_integrated REAL,
            true_peak_db REAL,
            dynamic_range REAL,
            silence_start_ms INTEGER,
            silence_end_ms INTEGER,
            waveform_blob BLOB
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS vec_tracks USING vec0(
            track_id INTEGER PRIMARY KEY,
            embedding float[23]
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS fts_tracks USING fts5(
            title,
            subtitle,
            tokenize='unicode61'
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS fts_albums USING fts5(
            title,
            subtitle,
            tokenize='unicode61'
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS fts_artists USING fts5(
            title,
            tokenize='unicode61'
        );

        CREATE INDEX IF NOT EXISTS idx_tracks_album_ver ON tracks(album_id, version_id, disc_no, track_no);
        CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist_id);
        CREATE INDEX IF NOT EXISTS idx_tracks_genre ON tracks(genre);
        CREATE INDEX IF NOT EXISTS idx_files_root_path ON files(root_id, path);
        CREATE INDEX IF NOT EXISTS idx_files_dir ON files(dir_path);
        CREATE INDEX IF NOT EXISTS idx_albums_added ON albums(added_at DESC);

        PRAGMA user_version = 1;",
    )
    .map_err(db_err)
}

fn migrate_v2(conn: &Connection) -> CoreResult<()> {
    let has_album_lufs: bool = {
        let mut stmt = conn
            .prepare("PRAGMA table_info('audio_analysis')")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(db_err)?;
        rows.filter_map(Result::ok).any(|name| name == "album_lufs")
    };
    if !has_album_lufs {
        conn.execute(
            "ALTER TABLE audio_analysis ADD COLUMN album_lufs REAL",
            [],
        )
        .map_err(db_err)?;
    }

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS profiles (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS play_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile_id INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            track_id INTEGER REFERENCES tracks(id) ON DELETE SET NULL,
            path TEXT NOT NULL,
            title TEXT NOT NULL,
            artist_name TEXT NOT NULL,
            album_title TEXT NOT NULL,
            artwork_path TEXT,
            duration_secs REAL NOT NULL,
            played_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_history_profile_time ON play_history(profile_id, played_at DESC);

        CREATE TABLE IF NOT EXISTS listen_later (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile_id INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            entity_type TEXT NOT NULL,
            entity_id INTEGER NOT NULL,
            added_at INTEGER NOT NULL,
            UNIQUE(profile_id, entity_type, entity_id)
        );

        CREATE TABLE IF NOT EXISTS playlists (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile_id INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS playlist_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            track_id INTEGER REFERENCES tracks(id) ON DELETE SET NULL,
            path TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS kv_prefs (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (1, 'Default', strftime('%s', 'now'));

        PRAGMA user_version = 2;",
    )
    .map_err(db_err)
}

pub fn db_err(err: rusqlite::Error) -> CoreError {
    CoreError::Backend(format!("sqlite: {err}"))
}

pub fn normalize_key(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Group multi-disc subdirectories (e.g. `.../Album/CD 1`) under one version key while keeping
/// distinct edition folders (e.g. `.../Album (24-96)` vs `.../Album (CD)`) separate.
pub fn version_folder_key(dir_path: &std::path::Path) -> (String, String) {
    let dir_name = dir_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    let lower = dir_name.to_lowercase();
    let is_disc_subdir = lower.starts_with("cd")
        || lower.starts_with("disc")
        || lower.starts_with("disk")
        || lower.starts_with("vol");
    if is_disc_subdir && dir_name.chars().any(|c| c.is_ascii_digit()) && dir_name.len() <= 10 {
        if let Some(parent) = dir_path.parent() {
            let label = parent
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Standard")
                .to_string();
            return (parent.to_string_lossy().to_lowercase(), label);
        }
    }
    let label = if dir_name.is_empty() {
        "Standard".into()
    } else {
        dir_name.to_string()
    };
    (dir_path.to_string_lossy().to_lowercase(), label)
}

pub fn format_rgb(rgb: [u8; 3]) -> String {
    format!("{},{},{}", rgb[0], rgb[1], rgb[2])
}

pub fn parse_rgb(s: Option<String>) -> Option<[u8; 3]> {
    let s = s?;
    let mut parts = s.split(',').filter_map(|p| p.parse::<u8>().ok());
    Some([parts.next()?, parts.next()?, parts.next()?])
}
