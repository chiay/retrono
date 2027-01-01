use crate::schema::{db_err, parse_rgb};
use retrono_core::{
    AlbumDetail, AlbumSummary, AlbumVersionInfo, ArtistDetail, ArtistSummary, CoreError,
    CoreResult, FolderEntry, GenreSummary, HistoryEntry, LibrarySnapshot, LibraryStats,
    ListenLaterItem, PlayActionPrefs, PlaylistSummary, Profile, QueueEntry, SearchResults,
    StorageRoot, TrackAnalysis, TrackRow, UserStateSnapshot,
    library::{AlbumFormatClass, is_lossless_codec},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn stats(conn: &Connection) -> CoreResult<LibraryStats> {
    let albums: i64 = conn
        .query_row("SELECT COUNT(*) FROM albums", [], |r| r.get(0))
        .map_err(db_err)?;
    let tracks: i64 = conn
        .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
        .map_err(db_err)?;
    let artists: i64 = conn
        .query_row("SELECT COUNT(*) FROM people", [], |r| r.get(0))
        .map_err(db_err)?;
    let genres: i64 = conn
        .query_row(
            "SELECT COUNT(DISTINCT genre) FROM tracks WHERE genre IS NOT NULL AND genre != ''",
            [],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    let total_dur: f64 = conn
        .query_row(
            "SELECT COALESCE(SUM(duration_secs), 0.0) FROM tracks",
            [],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    Ok(LibraryStats {
        albums: albums as u64,
        tracks: tracks as u64,
        artists: artists as u64,
        genres: genres as u64,
        total_duration_secs: total_dur as u64,
    })
}

pub fn list_roots(conn: &Connection) -> CoreResult<Vec<StorageRoot>> {
    let mut stmt = conn
        .prepare("SELECT id, path, added_at FROM storage_roots ORDER BY added_at ASC")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(StorageRoot {
                id: r.get(0)?,
                path: PathBuf::from(r.get::<_, String>(1)?),
                added_at: r.get(2)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn existing_file_mtimes(conn: &Connection, root_id: i64) -> CoreResult<HashMap<String, (i64, u64)>> {
    let mut stmt = conn
        .prepare("SELECT path, mtime_secs, size_bytes FROM files WHERE root_id = ?1")
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![root_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)? as u64))
        })
        .map_err(db_err)?;
    let mut map = HashMap::new();
    for row in rows {
        let (path, mtime, size) = row.map_err(db_err)?;
        map.insert(path, (mtime, size));
    }
    Ok(map)
}

const ALBUM_SELECT: &str = "
    SELECT
        a.id,
        a.title,
        a.artist_id,
        a.artist_name,
        a.year,
        a.genre,
        COALESCE(va.format_badge, '') AS format_badge,
        a.artwork_path,
        a.dominant_rgb,
        COALESCE(va.version_count, 0) AS version_count,
        COALESCE(pt.track_count, 0) AS track_count,
        COALESCE(pt.hires_count, 0) AS hires_count,
        COALESCE(pt.distinct_codecs, 0) AS distinct_codecs,
        COALESCE(pt.min_codec, '') AS min_codec,
        COALESCE(pt.distinct_specs, 0) AS distinct_specs,
        pt.track_specs
    FROM albums a
    LEFT JOIN (
        SELECT
            album_id,
            COUNT(*) AS version_count,
            COALESCE(
                MAX(CASE WHEN is_primary = 1 THEN format_badge END),
                MIN(format_badge),
                ''
            ) AS format_badge
        FROM album_versions
        GROUP BY album_id
    ) va ON va.album_id = a.id
    LEFT JOIN (
        SELECT
            t.album_id,
            COUNT(*) AS track_count,
            SUM(CASE
                WHEN UPPER(t.codec) = 'DSD'
                  OR (UPPER(t.codec) IN ('FLAC', 'ALAC', 'WAV', 'AIFF')
                      AND (t.bit_depth >= 24 OR t.sample_rate >= 88200))
                THEN 1 ELSE 0
            END) AS hires_count,
            COUNT(DISTINCT UPPER(t.codec)) AS distinct_codecs,
            MIN(UPPER(t.codec)) AS min_codec,
            COUNT(DISTINCT t.format_badge) AS distinct_specs,
            GROUP_CONCAT(
                UPPER(t.codec) || '|' || t.format_badge || '|' || COALESCE(t.bitrate_kbps, 0),
                CHAR(31)
            ) AS track_specs
        FROM tracks t
        JOIN album_versions v ON v.id = t.version_id
        WHERE v.is_primary = 1
        GROUP BY t.album_id
    ) pt ON pt.album_id = a.id";

fn build_format_breakdown(track_specs: &str) -> (String, Option<String>) {
    let mut lossless_counts: HashMap<String, usize> = HashMap::new();
    let mut lossy_groups: HashMap<(String, String), (usize, HashSet<u32>)> = HashMap::new();
    let mut single_badge: Option<String> = None;

    for item in track_specs.split('\x1f') {
        let mut parts = item.splitn(3, '|');
        let Some(codec) = parts.next() else { continue };
        let Some(badge) = parts.next() else { continue };
        let kbps = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        if badge.is_empty() {
            continue;
        }
        if single_badge.is_none() {
            single_badge = Some(badge.to_string());
        }
        if is_lossless_codec(codec) {
            *lossless_counts.entry(badge.to_string()).or_insert(0) += 1;
        } else {
            let entry = lossy_groups
                .entry((codec.to_string(), badge.to_string()))
                .or_insert_with(|| (0, HashSet::new()));
            entry.0 += 1;
            if kbps > 0 {
                entry.1.insert(kbps);
            }
        }
    }

    let mut entries: Vec<(String, usize)> = lossless_counts.into_iter().collect();
    for ((codec, badge), (count, rates)) in lossy_groups {
        let label = if rates.len() == 1 {
            let kbps = *rates.iter().next().unwrap();
            format!("{codec} {kbps} kbps")
        } else {
            badge
        };
        entries.push((label, count));
    }
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let fallback = single_badge.unwrap_or_default();
    if entries.is_empty() {
        (fallback, None)
    } else {
        let text = entries
            .into_iter()
            .map(|(label, count)| format!("{label} ({count})"))
            .collect::<Vec<_>>()
            .join(", ");
        (fallback, Some(text))
    }
}

fn classify_album_format(
    fallback_badge: String,
    track_count: u32,
    hires_count: u32,
    distinct_codecs: u32,
    min_codec: &str,
    distinct_specs: u32,
    track_specs: Option<&str>,
) -> (String, AlbumFormatClass, Option<String>) {
    if track_count == 0 {
        return (fallback_badge, AlbumFormatClass::Standard, None);
    }
    let (first_spec, breakdown) = track_specs
        .map(build_format_breakdown)
        .unwrap_or_else(|| (String::new(), None));
    let single_spec = if !first_spec.is_empty() {
        first_spec
    } else {
        fallback_badge
    };

    if hires_count == track_count {
        if distinct_specs <= 1 {
            (single_spec, AlbumFormatClass::HiRes, None)
        } else if distinct_codecs == 1 {
            (min_codec.to_string(), AlbumFormatClass::HiRes, breakdown)
        } else {
            (String::new(), AlbumFormatClass::HiRes, breakdown)
        }
    } else if distinct_specs > 1 {
        ("MIX".into(), AlbumFormatClass::Mix, breakdown)
    } else {
        (single_spec, AlbumFormatClass::Standard, None)
    }
}

fn map_album_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AlbumSummary> {
    let raw_badge: String = r.get(6)?;
    let track_count = r.get::<_, i64>(10)? as u32;
    let hires_count = r.get::<_, i64>(11)? as u32;
    let distinct_codecs = r.get::<_, i64>(12)? as u32;
    let min_codec: String = r.get(13)?;
    let distinct_specs = r.get::<_, i64>(14)? as u32;
    let track_specs: Option<String> = r.get(15)?;
    let (format_badge, format_class, format_breakdown) = classify_album_format(
        raw_badge,
        track_count,
        hires_count,
        distinct_codecs,
        &min_codec,
        distinct_specs,
        track_specs.as_deref(),
    );

    Ok(AlbumSummary {
        id: r.get(0)?,
        title: r.get(1)?,
        artist_id: r.get(2)?,
        artist_name: r.get(3)?,
        year: r.get(4)?,
        genre: r.get(5)?,
        format_badge,
        format_class,
        format_breakdown,
        artwork_path: r.get::<_, Option<String>>(7)?.map(PathBuf::from),
        dominant_rgb: parse_rgb(r.get(8)?),
        version_count: r.get::<_, i64>(9)? as u32,
        track_count,
    })
}

pub fn list_albums(conn: &Connection) -> CoreResult<Vec<AlbumSummary>> {
    let sql = format!("{ALBUM_SELECT} ORDER BY a.norm_title ASC, a.id ASC");
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt.query_map([], map_album_row).map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

/// Returns the primary-version tracks (ordered by disc, track, title, id) of the next
/// album after `track_id`'s album in strict Albums view order (`norm_title ASC, id ASC`).
/// When `wrap_to_start` is true, wraps around from the final album back to the first.
pub fn next_album_tracks_after_track(
    conn: &Connection,
    track_id: i64,
    wrap_to_start: bool,
) -> CoreResult<Vec<PathBuf>> {
    let Some(current_album_id): Option<i64> = conn
        .query_row(
            "SELECT album_id FROM tracks WHERE id = ?1",
            params![track_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
    else {
        return Ok(Vec::new());
    };

    let mut astmt = conn
        .prepare("SELECT id FROM albums ORDER BY norm_title ASC, id ASC")
        .map_err(db_err)?;
    let album_ids: Vec<i64> = astmt
        .query_map([], |r| r.get::<_, i64>(0))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let Some(pos) = album_ids.iter().position(|&id| id == current_album_id) else {
        return Ok(Vec::new());
    };

    let wrap_slice = if wrap_to_start {
        &album_ids[..=pos]
    } else {
        &[]
    };
    let candidates = album_ids[pos + 1..].iter().chain(wrap_slice.iter());

    let mut vstmt = conn
        .prepare(
            "SELECT id FROM album_versions WHERE album_id = ?1 ORDER BY is_primary DESC, id ASC LIMIT 1",
        )
        .map_err(db_err)?;
    let mut tstmt = conn
        .prepare(
            "SELECT f.path FROM tracks t
             JOIN files f ON f.id = t.file_id
             WHERE t.album_id = ?1 AND t.version_id = ?2
             ORDER BY t.disc_no ASC, t.track_no ASC, t.title ASC, t.id ASC",
        )
        .map_err(db_err)?;

    for &cand_id in candidates {
        let Some(version_id): Option<i64> = vstmt
            .query_row(params![cand_id], |r| r.get(0))
            .optional()
            .map_err(db_err)?
        else {
            continue;
        };
        let paths: Vec<PathBuf> = tstmt
            .query_map(params![cand_id, version_id], |r| {
                let s: String = r.get(0)?;
                Ok(PathBuf::from(s))
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        if !paths.is_empty() {
            return Ok(paths);
        }
    }

    Ok(Vec::new())
}

pub fn load_albums_by_ids(conn: &Connection, ids: &[i64]) -> CoreResult<Vec<AlbumSummary>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_id: HashMap<i64, AlbumSummary> = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT
                a.id,
                a.title,
                a.artist_id,
                a.artist_name,
                a.year,
                a.genre,
                COALESCE(va.format_badge, '') AS format_badge,
                a.artwork_path,
                a.dominant_rgb,
                COALESCE(va.version_count, 0) AS version_count,
                COALESCE(pt.track_count, 0) AS track_count,
                COALESCE(pt.hires_count, 0) AS hires_count,
                COALESCE(pt.distinct_codecs, 0) AS distinct_codecs,
                COALESCE(pt.min_codec, '') AS min_codec,
                COALESCE(pt.distinct_specs, 0) AS distinct_specs,
                pt.track_specs
            FROM albums a
            LEFT JOIN (
                SELECT
                    album_id,
                    COUNT(*) AS version_count,
                    COALESCE(
                        MAX(CASE WHEN is_primary = 1 THEN format_badge END),
                        MIN(format_badge),
                        ''
                    ) AS format_badge
                FROM album_versions
                WHERE album_id IN ({ph})
                GROUP BY album_id
            ) va ON va.album_id = a.id
            LEFT JOIN (
                SELECT
                    t.album_id,
                    COUNT(*) AS track_count,
                    SUM(CASE
                        WHEN UPPER(t.codec) = 'DSD'
                          OR (UPPER(t.codec) IN ('FLAC', 'ALAC', 'WAV', 'AIFF')
                              AND (t.bit_depth >= 24 OR t.sample_rate >= 88200))
                        THEN 1 ELSE 0
                    END) AS hires_count,
                    COUNT(DISTINCT UPPER(t.codec)) AS distinct_codecs,
                    MIN(UPPER(t.codec)) AS min_codec,
                    COUNT(DISTINCT t.format_badge) AS distinct_specs,
                    GROUP_CONCAT(
                        UPPER(t.codec) || '|' || t.format_badge || '|' || COALESCE(t.bitrate_kbps, 0),
                        CHAR(31)
                    ) AS track_specs
                FROM tracks t
                JOIN album_versions v ON v.id = t.version_id
                WHERE v.is_primary = 1 AND t.album_id IN ({ph})
                GROUP BY t.album_id
            ) pt ON pt.album_id = a.id
            WHERE a.id IN ({ph})"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let repeated: Vec<i64> = chunk
            .iter()
            .chain(chunk.iter())
            .chain(chunk.iter())
            .copied()
            .collect();
        let rows = stmt
            .query_map(rusqlite::params_from_iter(repeated.iter()), map_album_row)
            .map_err(db_err)?;
        for row in rows {
            let alb = row.map_err(db_err)?;
            by_id.insert(alb.id, alb);
        }
    }
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(alb) = by_id.remove(id) {
            out.push(alb);
        }
    }
    Ok(out)
}

pub fn list_recent_albums(conn: &Connection, limit: usize) -> CoreResult<Vec<AlbumSummary>> {
    let mut stmt = conn
        .prepare("SELECT id FROM albums ORDER BY added_at DESC, id DESC LIMIT ?1")
        .map_err(db_err)?;
    let ids: Vec<i64> = stmt
        .query_map(params![limit as i64], |r| r.get::<_, i64>(0))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    load_albums_by_ids(conn, &ids)
}

const TRACK_SELECT: &str = "
    SELECT
        t.id,
        t.album_id,
        t.version_id,
        t.artist_id,
        f.path,
        t.title,
        t.artist_name,
        a.title,
        t.disc_no,
        t.track_no,
        t.duration_secs,
        t.format_badge,
        t.genre,
        t.is_favorite,
        t.play_count,
        t.composer_name,
        t.work_title,
        t.movement_title,
        COALESCE(t.bitrate_kbps, f.bitrate_kbps)
    FROM tracks t
    JOIN files f ON f.id = t.file_id
    JOIN albums a ON a.id = t.album_id";

fn map_track_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackRow> {
    Ok(TrackRow {
        id: r.get(0)?,
        album_id: r.get(1)?,
        version_id: r.get(2)?,
        artist_id: r.get(3)?,
        path: PathBuf::from(r.get::<_, String>(4)?),
        title: r.get(5)?,
        artist_name: r.get(6)?,
        album_title: r.get(7)?,
        disc_no: r.get::<_, i64>(8)? as u32,
        track_no: r.get::<_, i64>(9)? as u32,
        duration_secs: r.get(10)?,
        format_badge: r.get(11)?,
        bitrate_kbps: r.get::<_, Option<i64>>(18)?.filter(|&b| b > 0).map(|b| b as u32),
        genre: r.get(12)?,
        is_favorite: r.get::<_, i64>(13)? != 0,
        play_count: r.get::<_, i64>(14)? as u32,
        composer_name: r.get(15)?,
        work_title: r.get(16)?,
        movement_title: r.get(17)?,
    })
}

pub fn list_tracks(conn: &Connection, limit: usize) -> CoreResult<Vec<TrackRow>> {
    let sql = format!(
        "{TRACK_SELECT}
         JOIN album_versions v ON v.id = t.version_id
         WHERE v.is_primary = 1
         ORDER BY a.norm_title ASC, t.disc_no ASC, t.track_no ASC, t.title ASC
         LIMIT ?1"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params![limit as i64], map_track_row)
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn list_artists(conn: &Connection) -> CoreResult<Vec<ArtistSummary>> {
    let mut stmt = conn
        .prepare(
            "SELECT
                p.id,
                p.name,
                COALESCE(aa.album_count, 0) AS album_count,
                COALESCE(ta.track_count, 0) AS track_count,
                aa.artwork_path
             FROM people p
             LEFT JOIN (
                 SELECT artist_id, COUNT(*) AS album_count, MIN(artwork_path) AS artwork_path
                 FROM albums
                 WHERE artist_id IS NOT NULL
                 GROUP BY artist_id
             ) aa ON aa.artist_id = p.id
             LEFT JOIN (
                 SELECT artist_id, COUNT(*) AS track_count
                 FROM tracks
                 WHERE artist_id IS NOT NULL
                 GROUP BY artist_id
             ) ta ON ta.artist_id = p.id
             ORDER BY p.norm_name ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ArtistSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                album_count: r.get::<_, i64>(2)? as u32,
                track_count: r.get::<_, i64>(3)? as u32,
                artwork_path: r.get::<_, Option<String>>(4)?.map(PathBuf::from),
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn list_genres(conn: &Connection) -> CoreResult<Vec<GenreSummary>> {
    let mut stmt = conn
        .prepare(
            "SELECT
                t.genre,
                COUNT(DISTINCT t.album_id) AS album_count,
                COUNT(*) AS track_count
             FROM tracks t
             WHERE t.genre IS NOT NULL AND t.genre != ''
             GROUP BY t.genre
             ORDER BY track_count DESC, t.genre ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(GenreSummary {
                name: r.get(0)?,
                album_count: r.get::<_, i64>(1)? as u32,
                track_count: r.get::<_, i64>(2)? as u32,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn album_detail(
    conn: &Connection,
    album_id: i64,
    requested_version_id: Option<i64>,
) -> CoreResult<AlbumDetail> {
    let summary = load_albums_by_ids(conn, &[album_id])?
        .into_iter()
        .next()
        .ok_or_else(|| CoreError::Backend("album not found".into()))?;

    let artwork_large_path = conn
        .query_row(
            "SELECT artwork_large_path FROM albums WHERE id = ?1",
            params![album_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .map_err(db_err)?
        .map(PathBuf::from);

    let mut vstmt = conn
        .prepare(
            "SELECT
                v.id,
                v.label,
                v.format_badge,
                v.is_primary,
                (SELECT COUNT(*) FROM tracks t WHERE t.version_id = v.id) AS track_count
             FROM album_versions v
             WHERE v.album_id = ?1
             ORDER BY v.is_primary DESC, v.id ASC",
        )
        .map_err(db_err)?;
    let versions: Vec<AlbumVersionInfo> = vstmt
        .query_map(params![album_id], |r| {
            Ok(AlbumVersionInfo {
                id: r.get(0)?,
                label: r.get(1)?,
                format_badge: r.get(2)?,
                is_primary: r.get::<_, i64>(3)? != 0,
                track_count: r.get::<_, i64>(4)? as u32,
            })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let active_version_id = requested_version_id
        .filter(|id| versions.iter().any(|v| v.id == *id))
        .or_else(|| versions.first().map(|v| v.id))
        .unwrap_or(0);

    let tsql = format!(
        "{TRACK_SELECT}
         WHERE t.album_id = ?1 AND t.version_id = ?2
         ORDER BY t.disc_no ASC, t.track_no ASC, t.title ASC"
    );
    let mut tstmt = conn.prepare(&tsql).map_err(db_err)?;
    let tracks = tstmt
        .query_map(params![album_id, active_version_id], map_track_row)
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let credits = crate::graph::album_credits(conn, album_id).unwrap_or_default();
    let works = crate::graph::album_works(conn, album_id, &tracks).unwrap_or_default();
    let tags = crate::graph::entity_tags(conn, "album", album_id).unwrap_or_default();
    let label = conn
        .query_row(
            "SELECT label FROM albums WHERE id = ?1",
            params![album_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten();

    Ok(AlbumDetail {
        summary,
        versions,
        active_version_id,
        artwork_large_path,
        tracks,
        credits,
        works,
        tags,
        label,
    })
}

pub fn artist_detail(conn: &Connection, artist_id: i64) -> CoreResult<ArtistDetail> {
    let (id, name): (i64, String) = conn
        .query_row(
            "SELECT id, name FROM people WHERE id = ?1",
            params![artist_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| CoreError::Backend("artist not found".into()))?;

    let mut id_stmt = conn
        .prepare("SELECT id FROM albums WHERE artist_id = ?1 ORDER BY year DESC, norm_title ASC")
        .map_err(db_err)?;
    let album_ids: Vec<i64> = id_stmt
        .query_map(params![artist_id], |r| r.get::<_, i64>(0))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    let albums = load_albums_by_ids(conn, &album_ids)?;
    let track_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tracks WHERE artist_id = ?1",
            params![artist_id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    let artwork_path = albums.iter().find_map(|a| a.artwork_path.clone());
    let summary = ArtistSummary {
        id,
        name,
        album_count: albums.len() as u32,
        track_count: track_count as u32,
        artwork_path,
    };

    let tsql = format!(
        "{TRACK_SELECT}
         JOIN album_versions v ON v.id = t.version_id
         WHERE t.artist_id = ?1 AND v.is_primary = 1
         ORDER BY a.norm_title ASC, t.disc_no ASC, t.track_no ASC
         LIMIT 200"
    );
    let mut tstmt = conn.prepare(&tsql).map_err(db_err)?;
    let tracks = tstmt
        .query_map(params![artist_id], map_track_row)
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let bio = crate::graph::get_person_bio(conn, artist_id).ok().flatten();
    let credits = crate::graph::artist_credits(conn, artist_id).unwrap_or_default();
    let compositions = crate::graph::works_by_composer(conn, artist_id).unwrap_or_default();

    Ok(ArtistDetail {
        summary,
        albums,
        tracks,
        bio,
        credits,
        compositions,
    })
}

pub fn folder_entries(conn: &Connection, current: Option<&Path>) -> CoreResult<Vec<FolderEntry>> {
    let Some(dir) = current else {
        return Ok(list_roots(conn)?
            .into_iter()
            .map(|r| FolderEntry {
                name: r.path.to_string_lossy().to_string(),
                path: r.path,
                is_dir: true,
                format_badge: None,
                duration_secs: None,
            })
            .collect());
    };

    let canon_dir = std::fs::canonicalize(dir).map_err(|e| {
        CoreError::Unsupported(format!(
            "cannot access folder '{}': {e}",
            dir.display()
        ))
    })?;
    if !canon_dir.is_dir() {
        return Err(CoreError::Unsupported(format!(
            "path is not a directory: {}",
            dir.display()
        )));
    }
    let allowed = list_roots(conn)?.into_iter().any(|r| {
        std::fs::canonicalize(&r.path).is_ok_and(|canon_root| canon_dir.starts_with(&canon_root))
    });
    if !allowed {
        return Err(CoreError::Unsupported(format!(
            "folder is outside configured storage roots: {}",
            dir.display()
        )));
    }

    let mut entries = Vec::new();
    let dir_str = dir.to_string_lossy().to_string();
    let canon_dir_str = canon_dir.to_string_lossy().to_string();
    let mut file_stmt = conn
        .prepare(
            "SELECT path, format_badge, duration_secs FROM files WHERE dir_path = ?1 OR dir_path = ?2 ORDER BY path ASC",
        )
        .map_err(db_err)?;
    let indexed: HashMap<String, (String, f64)> = file_stmt
        .query_map(params![dir_str, canon_dir_str], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
            ))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .flat_map(|(p, b, d)| {
            let mut pairs = vec![(p.clone(), (b.clone(), d))];
            if let Ok(cp) = std::fs::canonicalize(&p) {
                pairs.push((cp.to_string_lossy().to_string(), (b, d)));
            }
            pairs
        })
        .collect();

    if let Ok(read_dir) = std::fs::read_dir(&canon_dir) {
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                dirs.push(FolderEntry {
                    name,
                    path,
                    is_dir: true,
                    format_badge: None,
                    duration_secs: None,
                });
            } else {
                let key = path.to_string_lossy().to_string();
                if let Some((badge, dur)) = indexed.get(&key) {
                    files.push(FolderEntry {
                        name,
                        path,
                        is_dir: false,
                        format_badge: Some(badge.clone()),
                        duration_secs: Some(*dur),
                    });
                }
            }
        }
        dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        entries.extend(dirs);
        entries.extend(files);
    }

    Ok(entries)
}

fn fts_query_string(raw: &str) -> String {
    raw.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| format!("{t}*"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn search_fts(conn: &Connection, query: &str, limit: usize) -> CoreResult<SearchResults> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(SearchResults {
            query: String::new(),
            ..Default::default()
        });
    }
    let fts_q = fts_query_string(trimmed);
    if fts_q.is_empty() {
        return Ok(SearchResults {
            query: trimmed.to_string(),
            ..Default::default()
        });
    }

    let mut astmt = conn
        .prepare(
            "SELECT p.id, p.name
             FROM fts_artists
             JOIN people p ON p.id = fts_artists.rowid
             WHERE fts_artists MATCH ?1
             ORDER BY fts_artists.rank
             LIMIT ?2",
        )
        .map_err(db_err)?;
    let artist_rows: Vec<(i64, String)> = astmt
        .query_map(params![fts_q, limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    let artists: Vec<ArtistSummary> = if artist_rows.is_empty() {
        Vec::new()
    } else {
        let a_ids: Vec<i64> = artist_rows.iter().map(|(id, _)| *id).collect();
        let ph = vec!["?"; a_ids.len()].join(",");
        let mut alb_counts: HashMap<i64, (u32, Option<PathBuf>)> = HashMap::new();
        if let Ok(mut s) = conn.prepare(&format!(
            "SELECT artist_id, COUNT(*), MIN(artwork_path)
             FROM albums
             WHERE artist_id IN ({ph})
             GROUP BY artist_id"
        )) {
            if let Ok(rows) = s.query_map(rusqlite::params_from_iter(a_ids.iter()), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)? as u32,
                    r.get::<_, Option<String>>(2)?.map(PathBuf::from),
                ))
            }) {
                for (id, cnt, art) in rows.flatten() {
                    alb_counts.insert(id, (cnt, art));
                }
            }
        }
        let mut trk_counts: HashMap<i64, u32> = HashMap::new();
        if let Ok(mut s) = conn.prepare(&format!(
            "SELECT artist_id, COUNT(*)
             FROM tracks
             WHERE artist_id IN ({ph})
             GROUP BY artist_id"
        )) {
            if let Ok(rows) = s.query_map(rusqlite::params_from_iter(a_ids.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32))
            }) {
                for (id, cnt) in rows.flatten() {
                    trk_counts.insert(id, cnt);
                }
            }
        }
        artist_rows
            .into_iter()
            .map(|(id, name)| {
                let (album_count, artwork_path) = alb_counts.remove(&id).unwrap_or((0, None));
                let track_count = trk_counts.remove(&id).unwrap_or(0);
                ArtistSummary {
                    id,
                    name,
                    album_count,
                    track_count,
                    artwork_path,
                }
            })
            .collect()
    };

    let mut alstmt = conn
        .prepare(
            "SELECT fts_albums.rowid
             FROM fts_albums
             WHERE fts_albums MATCH ?1
             ORDER BY fts_albums.rank
             LIMIT ?2",
        )
        .map_err(db_err)?;
    let album_ids: Vec<i64> = alstmt
        .query_map(params![fts_q, limit as i64], |r| r.get::<_, i64>(0))
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    let albums: Vec<AlbumSummary> = load_albums_by_ids(conn, &album_ids).unwrap_or_default();

    let mut tstmt = conn
        .prepare(
            "SELECT
                t.id,
                t.album_id,
                t.version_id,
                t.artist_id,
                f.path,
                t.title,
                t.artist_name,
                a.title,
                t.disc_no,
                t.track_no,
                t.duration_secs,
                t.format_badge,
                t.genre,
                t.is_favorite,
                t.play_count,
                t.composer_name,
                t.work_title,
                t.movement_title,
                COALESCE(t.bitrate_kbps, f.bitrate_kbps)
             FROM fts_tracks
             JOIN tracks t ON t.id = fts_tracks.rowid
             JOIN files f ON f.id = t.file_id
             JOIN albums a ON a.id = t.album_id
             WHERE fts_tracks MATCH ?1
             ORDER BY fts_tracks.rank
             LIMIT ?2",
        )
        .map_err(db_err)?;
    let tracks: Vec<TrackRow> = tstmt
        .query_map(params![fts_q, limit as i64], map_track_row)
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();

    Ok(SearchResults {
        query: trimmed.to_string(),
        artists,
        albums,
        tracks,
    })
}

pub fn track_display_by_path(
    conn: &Connection,
    path: &Path,
) -> CoreResult<Option<(String, String, String, Option<PathBuf>)>> {
    let path_str = path.to_string_lossy().to_string();
    conn.query_row(
        "SELECT t.title, t.artist_name, a.title, a.artwork_path
         FROM files f
         JOIN tracks t ON t.file_id = f.id
         JOIN albums a ON a.id = t.album_id
         WHERE f.path = ?1",
        params![path_str],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, Option<String>>(3)?.map(PathBuf::from),
            ))
        },
    )
    .optional()
    .map_err(db_err)
}

pub fn snapshot(conn: &Connection) -> CoreResult<LibrarySnapshot> {
    Ok(LibrarySnapshot {
        stats: stats(conn)?,
        roots: list_roots(conn)?,
        recent_albums: list_recent_albums(conn, 12)?,
        albums: Arc::from(list_albums(conn)?),
        tracks: Arc::from(list_tracks(conn, 50_000)?),
        artists: Arc::from(list_artists(conn)?),
        genres: list_genres(conn)?,
    })
}

pub fn list_file_ids_and_paths(conn: &Connection) -> CoreResult<Vec<(i64, String)>> {
    let mut stmt = conn.prepare("SELECT id, path FROM files").map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn count_orphaned_albums(conn: &Connection) -> CoreResult<usize> {
    conn.query_row(
        "SELECT COUNT(*) FROM albums a
         WHERE NOT EXISTS (SELECT 1 FROM tracks t WHERE t.album_id = a.id)",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|v| v as usize)
    .map_err(db_err)
}

pub fn list_referenced_artwork(conn: &Connection) -> CoreResult<HashSet<PathBuf>> {
    let mut referenced = HashSet::new();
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
            referenced.insert(PathBuf::from(p));
        }
        if let Some(p) = row.1 {
            referenced.insert(PathBuf::from(p));
        }
    }
    Ok(referenced)
}

pub fn track_analysis_by_path(conn: &Connection, path: &Path) -> CoreResult<Option<TrackAnalysis>> {
    let path_str = path.to_string_lossy().to_string();
    let row = conn
        .query_row(
            "SELECT a.track_id, a.lufs_integrated, a.album_lufs, a.true_peak_db, a.dynamic_range,
                    a.silence_start_ms, a.silence_end_ms, a.waveform_blob
             FROM files f
             JOIN tracks t ON t.file_id = f.id
             JOIN audio_analysis a ON a.track_id = t.id
             WHERE f.path = ?1",
            params![path_str],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<f64>>(1)?.unwrap_or(-70.0),
                    r.get::<_, Option<f64>>(2)?,
                    r.get::<_, Option<f64>>(3)?.unwrap_or(-96.0),
                    r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                    r.get::<_, Option<i64>>(5)?.unwrap_or(0) as u64,
                    r.get::<_, Option<i64>>(6)?.unwrap_or(0) as u64,
                    r.get::<_, Option<Vec<u8>>>(7)?.unwrap_or_default(),
                ))
            },
        )
        .optional()
        .map_err(db_err)?;
    Ok(row.map(
        |(
            track_id,
            lufs_integrated,
            album_lufs,
            true_peak_db,
            dynamic_range,
            silence_start_ms,
            silence_end_ms,
            waveform,
        )| TrackAnalysis {
            track_id,
            lufs_integrated,
            album_lufs,
            true_peak_db,
            dynamic_range,
            silence_start_ms,
            silence_end_ms,
            waveform,
            embedding: Vec::new(),
        },
    ))
}

pub fn track_info_by_path(conn: &Connection, path: &Path) -> CoreResult<Option<QueueEntry>> {
    let path_str = path.to_string_lossy().to_string();
    conn.query_row(
        "SELECT t.id, t.title, t.artist_name, a.title, a.artwork_path, t.duration_secs, t.format_badge
         FROM files f
         JOIN tracks t ON t.file_id = f.id
         JOIN albums a ON a.id = t.album_id
         WHERE f.path = ?1",
        params![path_str],
        |r| {
            Ok(QueueEntry {
                path: path.to_path_buf(),
                track_id: Some(r.get(0)?),
                title: r.get(1)?,
                artist: r.get(2)?,
                album: r.get(3)?,
                artwork_path: r.get::<_, Option<String>>(4)?.map(PathBuf::from),
                duration_secs: r.get(5)?,
                format_badge: r.get(6)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub fn count_unanalyzed_tracks(conn: &Connection) -> CoreResult<u64> {
    conn.query_row(
        "SELECT COUNT(*)
         FROM tracks t
         WHERE NOT EXISTS (SELECT 1 FROM audio_analysis aa WHERE aa.track_id = t.id)",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|v| v as u64)
    .map_err(db_err)
}

pub fn list_unanalyzed_tracks(conn: &Connection, limit: usize) -> CoreResult<Vec<(i64, i64, PathBuf)>> {
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.album_id, f.path
             FROM tracks t
             JOIN files f ON f.id = t.file_id
             WHERE NOT EXISTS (SELECT 1 FROM audio_analysis aa WHERE aa.track_id = t.id)
             ORDER BY t.id ASC
             LIMIT ?1",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, PathBuf::from(r.get::<_, String>(2)?)))
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn track_ids_by_paths(conn: &Connection, paths: &[PathBuf]) -> CoreResult<HashMap<String, i64>> {
    let mut out = HashMap::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let path_strs: Vec<String> = paths.iter().map(|p| p.to_string_lossy().to_string()).collect();
    for chunk in path_strs.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT f.path, t.id
                 FROM files f
                 JOIN tracks t ON t.file_id = f.id
                 WHERE f.path IN ({ph})"
            ))
            .map_err(db_err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for (p, id) in rows.flatten() {
            out.insert(p, id);
        }
    }
    Ok(out)
}

pub fn track_by_id(conn: &Connection, track_id: i64) -> CoreResult<Option<TrackRow>> {
    let sql = format!("{TRACK_SELECT} WHERE t.id = ?1");
    conn.query_row(&sql, params![track_id], map_track_row)
        .optional()
        .map_err(db_err)
}

pub fn album_summary_by_id(conn: &Connection, album_id: i64) -> CoreResult<Option<AlbumSummary>> {
    Ok(load_albums_by_ids(conn, &[album_id])?.into_iter().next())
}

pub fn album_track_lufs(conn: &Connection, album_id: i64) -> CoreResult<Vec<f64>> {
    let mut stmt = conn
        .prepare(
            "SELECT a.lufs_integrated
             FROM audio_analysis a
             JOIN tracks t ON t.id = a.track_id
             WHERE t.album_id = ?1 AND a.lufs_integrated IS NOT NULL",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![album_id], |r| r.get::<_, f64>(0))
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn similar_tracks(conn: &Connection, track_id: i64, limit: usize) -> CoreResult<Vec<(i64, f32)>> {
    let mut stmt = conn
        .prepare(
            "SELECT track_id, distance
             FROM vec_tracks
             WHERE embedding MATCH (SELECT embedding FROM vec_tracks WHERE track_id = ?1)
               AND k = ?2",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![track_id, limit as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, f32>(1)?))
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn playlist_paths(conn: &Connection, playlist_id: i64) -> CoreResult<Vec<PathBuf>> {
    let mut stmt = conn
        .prepare("SELECT path FROM playlist_items WHERE playlist_id = ?1 ORDER BY position ASC")
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![playlist_id], |r| {
            Ok(PathBuf::from(r.get::<_, String>(0)?))
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn get_pref(conn: &Connection, key: &str) -> CoreResult<Option<String>> {
    conn.query_row(
        "SELECT value FROM kv_prefs WHERE key = ?1",
        params![key],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_err)
}

pub fn list_profiles(conn: &Connection) -> CoreResult<Vec<Profile>> {
    let mut stmt = conn
        .prepare("SELECT id, name, created_at FROM profiles ORDER BY id ASC")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Profile {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn get_profile_pref(
    conn: &Connection,
    profile_id: i64,
    key: &str,
) -> CoreResult<Option<String>> {
    conn.query_row(
        "SELECT value FROM profile_prefs WHERE profile_id = ?1 AND key = ?2",
        params![profile_id, key],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_err)
}

pub fn user_state_snapshot(
    conn: &Connection,
    active_profile_id: i64,
    play_actions: PlayActionPrefs,
) -> CoreResult<UserStateSnapshot> {
    let mut prof_stmt = conn
        .prepare("SELECT id, name, created_at FROM profiles ORDER BY id ASC")
        .map_err(db_err)?;
    let profiles: Vec<Profile> = prof_stmt
        .query_map([], |r| {
            Ok(Profile {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
            })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let mut ll_stmt = conn
        .prepare(
            "SELECT l.id, l.profile_id, l.entity_type, l.entity_id, l.added_at,
                    CASE WHEN l.entity_type = 'album' THEN COALESCE(a.title, 'Album')
                         ELSE COALESCE(t.title, 'Track') END,
                    CASE WHEN l.entity_type = 'album' THEN COALESCE(a.artist_name, '')
                         ELSE COALESCE(t.artist_name, '') END,
                    CASE WHEN l.entity_type = 'album' THEN a.artwork_path
                         ELSE ta.artwork_path END
             FROM listen_later l
             LEFT JOIN albums a ON l.entity_type = 'album' AND a.id = l.entity_id
             LEFT JOIN tracks t ON l.entity_type = 'track' AND t.id = l.entity_id
             LEFT JOIN albums ta ON t.album_id = ta.id
             WHERE l.profile_id = ?1
             ORDER BY l.added_at DESC",
        )
        .map_err(db_err)?;
    let listen_later: Vec<ListenLaterItem> = ll_stmt
        .query_map(params![active_profile_id], |r| {
            Ok(ListenLaterItem {
                id: r.get(0)?,
                profile_id: r.get(1)?,
                entity_type: r.get(2)?,
                entity_id: r.get(3)?,
                added_at: r.get(4)?,
                title: r.get(5)?,
                subtitle: r.get(6)?,
                artwork_path: r.get::<_, Option<String>>(7)?.map(PathBuf::from),
            })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let mut h_stmt = conn
        .prepare(
            "SELECT id, profile_id, track_id, path, title, artist_name, album_title, artwork_path, duration_secs, played_at
             FROM play_history
             WHERE profile_id = ?1
             ORDER BY played_at DESC, id DESC
             LIMIT 200",
        )
        .map_err(db_err)?;
    let history: Vec<HistoryEntry> = h_stmt
        .query_map(params![active_profile_id], |r| {
            Ok(HistoryEntry {
                id: r.get(0)?,
                profile_id: r.get(1)?,
                track_id: r.get(2)?,
                path: PathBuf::from(r.get::<_, String>(3)?),
                title: r.get(4)?,
                artist_name: r.get(5)?,
                album_title: r.get(6)?,
                artwork_path: r.get::<_, Option<String>>(7)?.map(PathBuf::from),
                duration_secs: r.get(8)?,
                played_at: r.get(9)?,
            })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let mut pl_stmt = conn
        .prepare(
            "SELECT p.id, p.name, p.created_at,
                    (SELECT COUNT(*) FROM playlist_items i WHERE i.playlist_id = p.id)
             FROM playlists p
             WHERE p.profile_id = ?1
             ORDER BY p.created_at DESC",
        )
        .map_err(db_err)?;
    let playlists: Vec<PlaylistSummary> = pl_stmt
        .query_map(params![active_profile_id], |r| {
            Ok(PlaylistSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                track_count: r.get::<_, i64>(3)? as u64,
            })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    Ok(UserStateSnapshot {
        profiles,
        active_profile_id,
        listen_later,
        history,
        playlists,
        play_actions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn folder_entries_restricts_access_to_configured_roots() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("retrono_folder_sec_{nanos}"));
        let root = base.join("music");
        let sub = root.join("jazz");
        let outside = base.join("secret");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let conn = Connection::open_in_memory().unwrap();
        crate::schema::configure_connection(&conn).unwrap();
        crate::schema::migrate(&conn).unwrap();

        // No roots configured -> outside folder rejected.
        assert!(folder_entries(&conn, Some(&outside)).is_err());

        conn.execute(
            "INSERT INTO storage_roots (path, added_at) VALUES (?1, 0)",
            params![root.to_string_lossy().to_string()],
        )
        .unwrap();

        // Root and subdirectory succeed.
        assert!(folder_entries(&conn, Some(&root)).is_ok());
        assert!(folder_entries(&conn, Some(&sub)).is_ok());
        assert_eq!(folder_entries(&conn, None).unwrap().len(), 1);

        // Outside directory and traversal escaping root are rejected.
        assert!(folder_entries(&conn, Some(&outside)).is_err());
        let traversal = root.join("..").join("secret");
        assert!(folder_entries(&conn, Some(&traversal)).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
