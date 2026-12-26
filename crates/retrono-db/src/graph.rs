use crate::focus::{build_where, execute_focus};
use crate::queries::similar_tracks;
use crate::schema::{db_err, normalize_key, parse_rgb};
use retrono_core::{
    AlbumSummary, AlbumWorkGroup, ArtistCreditAppearance, Bookmark, ComposerSummary, CoreError,
    CoreResult, CreditEntry, DailyMix, FocusQuery, PerformanceSummary, RadioStation, Route,
    SmartPlaylistSummary, TagSummary, TrackLyrics, TrackRow, WorkDetail, WorkSummary,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn upsert_work_and_performance(
    conn: &Connection,
    work_title: &str,
    composer_id: Option<i64>,
    composer_name: &str,
    catalog_no: Option<&str>,
    musical_key: Option<&str>,
    album_id: i64,
    version_id: i64,
    conductor: Option<&str>,
    ensemble: Option<&str>,
    recording_year: Option<i32>,
    format_badge: &str,
) -> CoreResult<i64> {
    let norm = normalize_key(work_title);
    let comp = if composer_name.trim().is_empty() {
        "Unknown Composer"
    } else {
        composer_name.trim()
    };
    let work_id: i64 = conn
        .prepare_cached(
            "INSERT INTO works (title, norm_title, composer_id, composer_name, catalog_no, musical_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(norm_title, composer_name) DO UPDATE SET
               composer_id = COALESCE(excluded.composer_id, works.composer_id),
               catalog_no = COALESCE(excluded.catalog_no, works.catalog_no),
               musical_key = COALESCE(excluded.musical_key, works.musical_key)
             RETURNING id",
        )
        .map_err(db_err)?
        .query_row(
            params![work_title.trim(), norm, composer_id, comp, catalog_no, musical_key],
            |r| r.get(0),
        )
        .map_err(db_err)?;

    conn.prepare_cached(
        "INSERT INTO performances (work_id, album_id, version_id, conductor, ensemble, recording_year, format_badge)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(work_id, album_id, version_id) DO UPDATE SET
           conductor = COALESCE(excluded.conductor, performances.conductor),
           ensemble = COALESCE(excluded.ensemble, performances.ensemble),
           recording_year = COALESCE(excluded.recording_year, performances.recording_year)",
    )
    .map_err(db_err)?
    .execute(params![
        work_id,
        album_id,
        version_id,
        conductor,
        ensemble,
        recording_year,
        format_badge
    ])
    .map_err(db_err)?;
    Ok(work_id)
}

pub fn assign_track_work(
    conn: &mut Connection,
    track_id: i64,
    work_title: &str,
    composer_name: &str,
    catalog_no: Option<&str>,
    movement_no: Option<u32>,
    movement_title: Option<&str>,
) -> CoreResult<i64> {
    let tx = conn.transaction().map_err(db_err)?;
    let (album_id, version_id, year, badge): (i64, i64, Option<i32>, String) = tx
        .query_row(
            "SELECT album_id, version_id, year, format_badge FROM tracks WHERE id = ?1",
            params![track_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(db_err)?;
    let comp_norm = normalize_key(composer_name);
    let comp_id: i64 = tx
        .query_row(
            "INSERT INTO people (name, norm_name) VALUES (?1, ?2)
             ON CONFLICT(norm_name) DO UPDATE SET name = people.name
             RETURNING id",
            params![composer_name.trim(), comp_norm],
            |r| r.get(0),
        )
        .map_err(db_err)?;

    let work_id = upsert_work_and_performance(
        &tx,
        work_title,
        Some(comp_id),
        composer_name,
        catalog_no,
        None,
        album_id,
        version_id,
        None,
        None,
        year,
        &badge,
    )?;

    tx.execute(
        "UPDATE tracks SET composer_id = ?1, composer_name = ?2, work_id = ?3, work_title = ?4, movement_no = ?5, movement_title = ?6 WHERE id = ?7",
        params![
            comp_id,
            composer_name.trim(),
            work_id,
            work_title.trim(),
            movement_no.map(|n| n as i64),
            movement_title,
            track_id
        ],
    )
    .map_err(db_err)?;
    tx.commit().map_err(db_err)?;
    Ok(work_id)
}

pub fn list_composers(conn: &Connection) -> CoreResult<Vec<ComposerSummary>> {
    let mut stmt = conn
        .prepare(
            "SELECT
                w.composer_id,
                w.composer_name,
                COUNT(DISTINCT w.id) AS work_count,
                COUNT(DISTINCT p.id) AS perf_count
             FROM works w
             LEFT JOIN performances p ON p.work_id = w.id
             WHERE w.composer_id IS NOT NULL
             GROUP BY w.composer_id, w.composer_name
             ORDER BY work_count DESC, w.composer_name ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ComposerSummary {
                person_id: r.get(0)?,
                name: r.get(1)?,
                work_count: r.get::<_, i64>(2)? as u32,
                performance_count: r.get::<_, i64>(3)? as u32,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn list_works(conn: &Connection) -> CoreResult<Vec<WorkSummary>> {
    let mut stmt = conn
        .prepare(
            "SELECT w.id, w.title, w.composer_id, w.composer_name, w.catalog_no, w.musical_key,
                    COUNT(p.id) AS perf_count
             FROM works w
             LEFT JOIN performances p ON p.work_id = w.id
             GROUP BY w.id
             ORDER BY w.composer_name ASC, w.title ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(WorkSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                composer_id: r.get(2)?,
                composer_name: r.get(3)?,
                catalog_no: r.get(4)?,
                musical_key: r.get(5)?,
                performance_count: r.get::<_, i64>(6)? as u32,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn works_by_composer(conn: &Connection, person_id: i64) -> CoreResult<Vec<WorkSummary>> {
    let mut stmt = conn
        .prepare(
            "SELECT w.id, w.title, w.composer_id, w.composer_name, w.catalog_no, w.musical_key,
                    COUNT(p.id) AS perf_count
             FROM works w
             LEFT JOIN performances p ON p.work_id = w.id
             WHERE w.composer_id = ?1
             GROUP BY w.id
             ORDER BY w.title ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![person_id], |r| {
            Ok(WorkSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                composer_id: r.get(2)?,
                composer_name: r.get(3)?,
                catalog_no: r.get(4)?,
                musical_key: r.get(5)?,
                performance_count: r.get::<_, i64>(6)? as u32,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn work_detail(conn: &Connection, work_id: i64) -> CoreResult<WorkDetail> {
    let summary = conn
        .query_row(
            "SELECT w.id, w.title, w.composer_id, w.composer_name, w.catalog_no, w.musical_key,
                    (SELECT COUNT(*) FROM performances p WHERE p.work_id = w.id)
             FROM works w WHERE w.id = ?1",
            params![work_id],
            |r| {
                Ok(WorkSummary {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    composer_id: r.get(2)?,
                    composer_name: r.get(3)?,
                    catalog_no: r.get(4)?,
                    musical_key: r.get(5)?,
                    performance_count: r.get::<_, i64>(6)? as u32,
                })
            },
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| CoreError::Backend("work not found".into()))?;

    let mut pstmt = conn
        .prepare(
            "SELECT p.id, p.work_id, p.album_id, p.version_id, a.title, a.artwork_path,
                    p.conductor, p.ensemble, p.recording_year, p.format_badge
             FROM performances p
             JOIN albums a ON a.id = p.album_id
             WHERE p.work_id = ?1
             ORDER BY COALESCE(p.recording_year, 9999) ASC, a.norm_title ASC",
        )
        .map_err(db_err)?;
    let perf_rows: Vec<(i64, i64, i64, i64, String, Option<PathBuf>, Option<String>, Option<String>, Option<i32>, String)> =
        pstmt
            .query_map(params![work_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, Option<String>>(5)?.map(PathBuf::from),
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                ))
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;

    let mut tstmt = conn
        .prepare(
            "SELECT t.id, t.album_id, t.version_id, t.artist_id, f.path, t.title, t.artist_name,
                    a.title, t.disc_no, t.track_no, t.duration_secs, t.format_badge, t.genre,
                    t.is_favorite, t.play_count, t.composer_name, t.work_title, t.movement_title
             FROM tracks t
             JOIN files f ON f.id = t.file_id
             JOIN albums a ON a.id = t.album_id
             WHERE t.work_id = ?1
             ORDER BY t.disc_no ASC, COALESCE(t.movement_no, t.track_no) ASC, t.track_no ASC",
        )
        .map_err(db_err)?;
    let mut tracks_by_perf: HashMap<(i64, i64), Vec<TrackRow>> = HashMap::new();
    for tr in tstmt
        .query_map(params![work_id], map_full_track_row)
        .map_err(db_err)?
    {
        let t = tr.map_err(db_err)?;
        tracks_by_perf
            .entry((t.album_id, t.version_id))
            .or_default()
            .push(t);
    }

    let mut performances = Vec::with_capacity(perf_rows.len());
    for (id, w_id, album_id, version_id, album_title, artwork_path, conductor, ensemble, recording_year, format_badge) in perf_rows {
        let tracks = tracks_by_perf
            .remove(&(album_id, version_id))
            .unwrap_or_default();
        performances.push(PerformanceSummary {
            id,
            work_id: w_id,
            album_id,
            album_title,
            artwork_path,
            conductor,
            ensemble,
            recording_year,
            format_badge,
            tracks,
        });
    }
    Ok(WorkDetail {
        summary,
        performances,
    })
}

pub fn album_credits(conn: &Connection, album_id: i64) -> CoreResult<Vec<CreditEntry>> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT c.person_id, p.name, c.role_category, c.role_name
             FROM credits c
             JOIN people p ON p.id = c.person_id
             WHERE (c.entity_type = 'album' AND c.entity_id = ?1)
                OR (c.entity_type = 'track' AND c.entity_id IN (SELECT id FROM tracks WHERE album_id = ?1))
             ORDER BY c.role_category ASC, c.role_name ASC, p.norm_name ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![album_id], |r| {
            Ok(CreditEntry {
                person_id: r.get(0)?,
                person_name: r.get(1)?,
                role_category: r.get(2)?,
                role_name: r.get(3)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn album_works(
    conn: &Connection,
    album_id: i64,
    tracks: &[TrackRow],
) -> CoreResult<Vec<AlbumWorkGroup>> {
    let mut groups: HashMap<String, Vec<TrackRow>> = HashMap::new();
    let mut order = Vec::new();
    for t in tracks {
        if let Some(ref wt) = t.work_title {
            if !groups.contains_key(wt) {
                order.push(wt.clone());
            }
            groups.entry(wt.clone()).or_default().push(t.clone());
        }
    }
    let mut work_info: HashMap<String, (i64, Option<String>)> = HashMap::new();
    if !order.is_empty() {
        let norm_keys: Vec<String> = order.iter().map(|wt| normalize_key(wt)).collect();
        for chunk in norm_keys.chunks(500) {
            let ph = vec!["?"; chunk.len()].join(",");
            if let Ok(mut stmt) = conn.prepare(&format!(
                "SELECT norm_title, id, catalog_no FROM works WHERE norm_title IN ({ph})"
            )) {
                if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                }) {
                    for (nt, id, cat) in rows.flatten() {
                        work_info.entry(nt).or_insert((id, cat));
                    }
                }
            }
        }
    }
    let mut out = Vec::with_capacity(order.len());
    for wt in order {
        let g_tracks = groups.remove(&wt).unwrap_or_default();
        let composer = g_tracks
            .first()
            .and_then(|t| t.composer_name.clone())
            .unwrap_or_default();
        let info = work_info.get(&normalize_key(&wt)).cloned();
        out.push(AlbumWorkGroup {
            work_id: info.as_ref().map(|x| x.0).unwrap_or(0),
            work_title: wt,
            composer_name: composer,
            catalog_no: info.and_then(|x| x.1),
            tracks: g_tracks,
        });
    }
    let _ = album_id;
    Ok(out)
}

pub fn artist_credits(conn: &Connection, person_id: i64) -> CoreResult<Vec<ArtistCreditAppearance>> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT a.id, a.title,
                    CASE WHEN c.entity_type = 'track' THEN t.id ELSE NULL END,
                    CASE WHEN c.entity_type = 'track' THEN t.title ELSE NULL END,
                    c.role_category, c.role_name
             FROM credits c
             LEFT JOIN tracks t ON c.entity_type = 'track' AND t.id = c.entity_id
             JOIN albums a ON a.id = CASE WHEN c.entity_type = 'album' THEN c.entity_id ELSE t.album_id END
             WHERE c.person_id = ?1
             ORDER BY a.norm_title ASC
             LIMIT 100",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![person_id], |r| {
            Ok(ArtistCreditAppearance {
                album_id: r.get(0)?,
                album_title: r.get(1)?,
                track_id: r.get(2)?,
                track_title: r.get(3)?,
                role_category: r.get(4)?,
                role_name: r.get(5)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn create_tag(conn: &mut Connection, name: &str) -> CoreResult<TagSummary> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Backend("tag name cannot be empty".into()));
    }
    conn.execute(
        "INSERT INTO tags (name) VALUES (?1) ON CONFLICT(name) DO NOTHING",
        params![trimmed],
    )
    .map_err(db_err)?;
    conn.query_row(
        "SELECT id, name FROM tags WHERE name = ?1",
        params![trimmed],
        |r| {
            Ok(TagSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                item_count: 0,
            })
        },
    )
    .map_err(db_err)
}

pub fn delete_tag(conn: &mut Connection, tag_id: i64) -> CoreResult<()> {
    conn.execute("DELETE FROM tags WHERE id = ?1", params![tag_id])
        .map_err(db_err)?;
    Ok(())
}

pub fn toggle_entity_tag(
    conn: &mut Connection,
    entity_type: &str,
    entity_id: i64,
    tag_id: i64,
) -> CoreResult<()> {
    let exists: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM entity_tags WHERE entity_type = ?1 AND entity_id = ?2 AND tag_id = ?3",
            params![entity_type, entity_id, tag_id],
            |r| Ok(r.get::<_, i64>(0)? > 0),
        )
        .map_err(db_err)?;
    if exists {
        conn.execute(
            "DELETE FROM entity_tags WHERE entity_type = ?1 AND entity_id = ?2 AND tag_id = ?3",
            params![entity_type, entity_id, tag_id],
        )
        .map_err(db_err)?;
    } else {
        conn.execute(
            "INSERT INTO entity_tags (entity_type, entity_id, tag_id) VALUES (?1, ?2, ?3)",
            params![entity_type, entity_id, tag_id],
        )
        .map_err(db_err)?;
    }
    Ok(())
}

pub fn list_tags(conn: &Connection) -> CoreResult<Vec<TagSummary>> {
    let mut stmt = conn
        .prepare(
            "SELECT tg.id, tg.name, COUNT(et.tag_id)
             FROM tags tg
             LEFT JOIN entity_tags et ON et.tag_id = tg.id
             GROUP BY tg.id
             ORDER BY tg.name ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(TagSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                item_count: r.get::<_, i64>(2)? as u32,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn entity_tags(conn: &Connection, entity_type: &str, entity_id: i64) -> CoreResult<Vec<TagSummary>> {
    let mut stmt = conn
        .prepare(
            "SELECT tg.id, tg.name, 0
             FROM entity_tags et
             JOIN tags tg ON tg.id = et.tag_id
             WHERE et.entity_type = ?1 AND et.entity_id = ?2
             ORDER BY tg.name ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![entity_type, entity_id], |r| {
            Ok(TagSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                item_count: 0,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn tag_items(conn: &Connection, tag_id: i64) -> CoreResult<(Vec<AlbumSummary>, Vec<TrackRow>)> {
    let mut astmt = conn
        .prepare(
            "SELECT a.id, a.title, a.artist_id, a.artist_name, a.year, a.genre, '', a.artwork_path, a.dominant_rgb, 1, 0
             FROM entity_tags et
             JOIN albums a ON a.id = et.entity_id
             WHERE et.tag_id = ?1 AND et.entity_type = 'album'
             ORDER BY a.norm_title ASC",
        )
        .map_err(db_err)?;
    let albums = astmt
        .query_map(params![tag_id], |r| {
            Ok(AlbumSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                artist_id: r.get(2)?,
                artist_name: r.get(3)?,
                year: r.get(4)?,
                genre: r.get(5)?,
                format_badge: r.get(6)?,
                artwork_path: r.get::<_, Option<String>>(7)?.map(PathBuf::from),
                dominant_rgb: parse_rgb(r.get(8)?),
                version_count: 1,
                track_count: 0,
            })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let mut tstmt = conn
        .prepare(
            "SELECT t.id, t.album_id, t.version_id, t.artist_id, f.path, t.title, t.artist_name,
                    a.title, t.disc_no, t.track_no, t.duration_secs, t.format_badge, t.genre,
                    t.is_favorite, t.play_count, t.composer_name, t.work_title, t.movement_title
             FROM entity_tags et
             JOIN tracks t ON t.id = et.entity_id
             JOIN files f ON f.id = t.file_id
             JOIN albums a ON a.id = t.album_id
             WHERE et.tag_id = ?1 AND et.entity_type = 'track'
             ORDER BY a.norm_title ASC, t.disc_no ASC, t.track_no ASC",
        )
        .map_err(db_err)?;
    let tracks = tstmt
        .query_map(params![tag_id], map_full_track_row)
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    Ok((albums, tracks))
}

pub fn save_bookmark(
    conn: &mut Connection,
    name: &str,
    route: &Route,
    focus: &FocusQuery,
) -> CoreResult<i64> {
    let route_json = serde_json::to_string(route).map_err(|e| CoreError::Backend(e.to_string()))?;
    let focus_json = serde_json::to_string(focus).map_err(|e| CoreError::Backend(e.to_string()))?;
    conn.execute(
        "INSERT INTO bookmarks (name, route_json, focus_json, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![name.trim(), route_json, focus_json, now_secs()],
    )
    .map_err(db_err)?;
    Ok(conn.last_insert_rowid())
}

pub fn delete_bookmark(conn: &mut Connection, id: i64) -> CoreResult<()> {
    conn.execute("DELETE FROM bookmarks WHERE id = ?1", params![id])
        .map_err(db_err)?;
    Ok(())
}

pub fn list_bookmarks(conn: &Connection) -> CoreResult<Vec<Bookmark>> {
    let mut stmt = conn
        .prepare("SELECT id, name, route_json, focus_json FROM bookmarks ORDER BY created_at DESC")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            let route_s: String = r.get(2)?;
            let focus_s: String = r.get(3)?;
            Ok(Bookmark {
                id: r.get(0)?,
                name: r.get(1)?,
                route: serde_json::from_str(&route_s).unwrap_or(Route::Albums),
                focus: serde_json::from_str(&focus_s).unwrap_or_default(),
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn save_smart_playlist(
    conn: &mut Connection,
    profile_id: i64,
    name: &str,
    focus: &FocusQuery,
) -> CoreResult<i64> {
    let focus_json = serde_json::to_string(focus).map_err(|e| CoreError::Backend(e.to_string()))?;
    conn.execute(
        "INSERT INTO smart_playlists (profile_id, name, focus_json, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![profile_id, name.trim(), focus_json, now_secs()],
    )
    .map_err(db_err)?;
    Ok(conn.last_insert_rowid())
}

pub fn delete_smart_playlist(conn: &mut Connection, id: i64) -> CoreResult<()> {
    conn.execute("DELETE FROM smart_playlists WHERE id = ?1", params![id])
        .map_err(db_err)?;
    Ok(())
}

pub fn list_smart_playlists(conn: &Connection, profile_id: i64) -> CoreResult<Vec<SmartPlaylistSummary>> {
    let mut stmt = conn
        .prepare("SELECT id, name, focus_json FROM smart_playlists WHERE profile_id = ?1 ORDER BY created_at DESC")
        .map_err(db_err)?;
    let raw: Vec<(i64, String, FocusQuery)> = stmt
        .query_map(params![profile_id], |r| {
            let fs: String = r.get(2)?;
            Ok((r.get(0)?, r.get(1)?, serde_json::from_str(&fs).unwrap_or_default()))
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(raw.len());
    for (id, name, focus) in raw {
        let (where_sql, params) = build_where(&focus);
        let cnt: i64 = conn
            .prepare_cached(&format!("SELECT COUNT(*) FROM tracks t WHERE {where_sql}"))
            .and_then(|mut s| s.query_row(rusqlite::params_from_iter(params.iter()), |r| r.get(0)))
            .unwrap_or(0);
        out.push(SmartPlaylistSummary {
            id,
            name,
            focus,
            track_count: cnt as u32,
        });
    }
    Ok(out)
}

pub fn smart_playlist_paths(conn: &Connection, id: i64) -> CoreResult<Vec<PathBuf>> {
    let focus_s: String = conn
        .query_row(
            "SELECT focus_json FROM smart_playlists WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    let focus: FocusQuery = serde_json::from_str(&focus_s).unwrap_or_default();
    let res = execute_focus(conn, &focus, 1000)?;
    Ok(res.tracks.into_iter().map(|t| t.path).collect())
}

pub fn toggle_track_favorite(conn: &mut Connection, track_id: i64) -> CoreResult<bool> {
    conn.execute(
        "UPDATE tracks SET is_favorite = CASE WHEN is_favorite = 0 THEN 1 ELSE 0 END WHERE id = ?1",
        params![track_id],
    )
    .map_err(db_err)?;
    let fav: i64 = conn
        .query_row(
            "SELECT is_favorite FROM tracks WHERE id = ?1",
            params![track_id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    Ok(fav != 0)
}

pub fn upsert_radio_station(conn: &mut Connection, st: &RadioStation) -> CoreResult<i64> {
    conn.execute(
        "INSERT INTO radio_stations (name, stream_url, country, codec, bitrate, tags, is_favorite, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(stream_url) DO UPDATE SET
           name = excluded.name,
           country = excluded.country,
           codec = excluded.codec,
           bitrate = excluded.bitrate,
           tags = excluded.tags",
        params![
            st.name,
            st.stream_url,
            st.country,
            st.codec,
            st.bitrate as i64,
            st.tags,
            if st.is_favorite { 1 } else { 0 },
            now_secs()
        ],
    )
    .map_err(db_err)?;
    conn.query_row(
        "SELECT id FROM radio_stations WHERE stream_url = ?1",
        params![st.stream_url],
        |r| r.get(0),
    )
    .map_err(db_err)
}

pub fn toggle_radio_favorite(conn: &mut Connection, id: i64) -> CoreResult<()> {
    conn.execute(
        "UPDATE radio_stations SET is_favorite = CASE WHEN is_favorite = 0 THEN 1 ELSE 0 END WHERE id = ?1",
        params![id],
    )
    .map_err(db_err)?;
    Ok(())
}

pub fn list_radio_stations(conn: &Connection) -> CoreResult<Vec<RadioStation>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, name, stream_url, country, codec, bitrate, tags, is_favorite
             FROM radio_stations
             ORDER BY is_favorite DESC, name ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(RadioStation {
                id: r.get(0)?,
                name: r.get(1)?,
                stream_url: r.get(2)?,
                country: r.get(3)?,
                codec: r.get(4)?,
                bitrate: r.get::<_, i64>(5)? as u32,
                tags: r.get(6)?,
                is_favorite: r.get::<_, i64>(7)? != 0,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn get_metadata_cache(conn: &Connection, key: &str) -> CoreResult<Option<String>> {
    conn.query_row(
        "SELECT payload_json FROM metadata_cache WHERE cache_key = ?1",
        params![key],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_err)
}

pub fn set_metadata_cache(conn: &mut Connection, key: &str, provider: &str, payload: &str) -> CoreResult<()> {
    conn.execute(
        "INSERT INTO metadata_cache (cache_key, provider, payload_json, fetched_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(cache_key) DO UPDATE SET
           payload_json = excluded.payload_json,
           fetched_at = excluded.fetched_at",
        params![key, provider, payload, now_secs()],
    )
    .map_err(db_err)?;
    Ok(())
}

pub fn save_person_bio(conn: &mut Connection, person_id: i64, bio: &str) -> CoreResult<()> {
    conn.execute(
        "UPDATE people SET bio = ?1 WHERE id = ?2",
        params![bio, person_id],
    )
    .map_err(db_err)?;
    Ok(())
}

pub fn get_person_bio(conn: &Connection, person_id: i64) -> CoreResult<Option<String>> {
    conn.query_row(
        "SELECT bio FROM people WHERE id = ?1",
        params![person_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_err)
    .map(Option::flatten)
}

pub fn save_track_lyrics(
    conn: &mut Connection,
    track_id: i64,
    synced_lrc: Option<&str>,
    plain: Option<&str>,
) -> CoreResult<()> {
    conn.execute(
        "INSERT INTO track_lyrics (track_id, synced_lrc, plain_lyrics, fetched_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(track_id) DO UPDATE SET
           synced_lrc = COALESCE(excluded.synced_lrc, track_lyrics.synced_lrc),
           plain_lyrics = COALESCE(excluded.plain_lyrics, track_lyrics.plain_lyrics),
           fetched_at = excluded.fetched_at",
        params![track_id, synced_lrc, plain, now_secs()],
    )
    .map_err(db_err)?;
    Ok(())
}

pub fn get_track_lyrics(conn: &Connection, track_id: i64) -> CoreResult<Option<(Option<String>, Option<String>)>> {
    conn.query_row(
        "SELECT synced_lrc, plain_lyrics FROM track_lyrics WHERE track_id = ?1",
        params![track_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(db_err)
}

pub fn parse_lrc_lines(lrc: &str) -> Vec<retrono_core::LyricLine> {
    let mut out = Vec::new();
    for line in lrc.lines() {
        let s = line.trim();
        let Some(rest) = s.strip_prefix('[') else {
            continue;
        };
        let Some((ts, text)) = rest.split_once(']') else {
            continue;
        };
        let Some((mm, ss)) = ts.split_once(':') else {
            continue;
        };
        let Ok(mins) = mm.trim().parse::<u64>() else {
            continue;
        };
        let Ok(secs) = ss.trim().parse::<f64>() else {
            continue;
        };
        let time_ms = mins * 60_000 + (secs * 1000.0).round() as u64;
        out.push(retrono_core::LyricLine {
            time_ms,
            text: text.trim().to_string(),
        });
    }
    out.sort_by_key(|l| l.time_ms);
    out
}

pub fn load_track_lyrics_struct(conn: &Connection, track_id: i64) -> CoreResult<Option<TrackLyrics>> {
    let Some((synced, plain)) = get_track_lyrics(conn, track_id)? else {
        return Ok(None);
    };
    let lines = synced.as_deref().map(parse_lrc_lines).unwrap_or_default();
    if lines.is_empty() && plain.as_deref().is_none_or(|p| p.trim().is_empty()) {
        return Ok(None);
    }
    Ok(Some(TrackLyrics {
        synced: lines,
        plain,
    }))
}

/// Hybrid Local Radio: blends `sqlite-vec` 23D acoustic similarity with metadata-graph affinity
/// (shared genre, artist, composer, era) completely offline.
pub fn hybrid_local_radio(
    conn: &Connection,
    seed_track_id: i64,
    exclude_ids: &HashSet<i64>,
    limit: usize,
) -> CoreResult<Vec<TrackRow>> {
    let seed: Option<(Option<String>, Option<i64>, Option<i64>, Option<i32>)> = conn
        .query_row(
            "SELECT genre, artist_id, composer_id, year FROM tracks WHERE id = ?1",
            params![seed_track_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(db_err)?;
    let (seed_genre, seed_artist, seed_composer, seed_year) = seed.unwrap_or((None, None, None, None));

    let mut scores: HashMap<i64, f64> = HashMap::new();
    if let Ok(vec_hits) = similar_tracks(conn, seed_track_id, 40) {
        for (tid, dist) in vec_hits {
            if tid != seed_track_id && !exclude_ids.contains(&tid) {
                let sim = 1.0 / (1.0 + dist.max(0.0) as f64);
                *scores.entry(tid).or_insert(0.0) += sim * 2.0;
            }
        }
    }

    if let Some(ref g) = seed_genre {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, artist_id, composer_id, year FROM tracks WHERE genre = ?1 AND id != ?2 LIMIT 80",
        ) {
            if let Ok(rows) = stmt.query_map(params![g, seed_track_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i32>>(3)?,
                ))
            }) {
                for row in rows.flatten() {
                    let (tid, art, comp, yr) = row;
                    if exclude_ids.contains(&tid) {
                        continue;
                    }
                    let mut bonus = 0.6;
                    if seed_composer.is_some() && seed_composer == comp {
                        bonus += 0.9;
                    }
                    if seed_artist.is_some() && seed_artist == art {
                        bonus += 0.5;
                    }
                    if let (Some(sy), Some(ty)) = (seed_year, yr) {
                        let diff = (sy - ty).abs();
                        if diff <= 10 {
                            bonus += 0.4;
                        }
                    }
                    *scores.entry(tid).or_insert(0.0) += bonus;
                }
            }
        }
    }

    let mut ranked: Vec<(i64, f64)> = scores.into_iter().collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let top_ids: Vec<i64> = ranked.into_iter().take(limit).map(|(tid, _)| tid).collect();
    if top_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ph = vec!["?"; top_ids.len()].join(",");
    let mut by_id: HashMap<i64, TrackRow> = HashMap::with_capacity(top_ids.len());
    if let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT t.id, t.album_id, t.version_id, t.artist_id, f.path, t.title, t.artist_name,
                a.title, t.disc_no, t.track_no, t.duration_secs, t.format_badge, t.genre,
                t.is_favorite, t.play_count, t.composer_name, t.work_title, t.movement_title
         FROM tracks t
         JOIN files f ON f.id = t.file_id
         JOIN albums a ON a.id = t.album_id
         WHERE t.id IN ({ph})"
    )) {
        if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(top_ids.iter()), map_full_track_row) {
            for row in rows.flatten() {
                by_id.insert(row.id, row);
            }
        }
    }
    let mut out = Vec::with_capacity(top_ids.len());
    for tid in top_ids {
        if let Some(row) = by_id.remove(&tid) {
            out.push(row);
        }
    }
    Ok(out)
}

pub fn generate_daily_mixes(conn: &Connection, max_mixes: usize) -> CoreResult<Vec<DailyMix>> {
    let mut gstmt = conn
        .prepare(
            "SELECT genre, COUNT(*) AS cnt FROM tracks
             WHERE genre IS NOT NULL AND genre != ''
             GROUP BY genre ORDER BY cnt DESC LIMIT ?1",
        )
        .map_err(db_err)?;
    let genres: Vec<(String, i64)> = gstmt
        .query_map(params![max_mixes as i64], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let mut mixes = Vec::new();
    for (idx, (genre, cnt)) in genres.into_iter().enumerate() {
        let mut tstmt = conn
            .prepare_cached(
                "SELECT t.id, t.album_id, t.version_id, t.artist_id, f.path, t.title, t.artist_name,
                        a.title, t.disc_no, t.track_no, t.duration_secs, t.format_badge, t.genre,
                        t.is_favorite, t.play_count, t.composer_name, t.work_title, t.movement_title,
                        a.artwork_path
                 FROM tracks t
                 JOIN files f ON f.id = t.file_id
                 JOIN albums a ON a.id = t.album_id
                 WHERE t.genre = ?1
                 ORDER BY t.play_count DESC, t.is_favorite DESC, t.id ASC
                 LIMIT 20",
            )
            .map_err(db_err)?;
        let rows: Vec<(TrackRow, Option<PathBuf>)> = tstmt
            .query_map(params![genre], |r| {
                Ok((
                    map_full_track_row(r)?,
                    r.get::<_, Option<String>>(18)?.map(PathBuf::from),
                ))
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        if rows.is_empty() {
            continue;
        }
        let art = rows.first().and_then(|(_, ap)| ap.clone());
        let tracks: Vec<TrackRow> = rows.into_iter().map(|(t, _)| t).collect();
        mixes.push(DailyMix {
            id: format!("mix-{}", idx + 1),
            title: format!("Daily Mix {}: {genre}", idx + 1),
            subtitle: format!("{cnt} tracks in library"),
            artwork_path: art,
            tracks,
        });
    }
    Ok(mixes)
}

fn map_full_track_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackRow> {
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
        genre: r.get(12)?,
        is_favorite: r.get::<_, i64>(13)? != 0,
        play_count: r.get::<_, i64>(14)? as u32,
        composer_name: r.get(15)?,
        work_title: r.get(16)?,
        movement_title: r.get(17)?,
    })
}
