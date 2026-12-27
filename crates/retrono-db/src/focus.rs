use crate::schema::db_err;
use retrono_core::{
    CoreResult, FocusFacet, FocusFacetsSummary, FocusLogic, FocusQuery, FocusResult,
    TagSummary, TrackRow,
};
use rusqlite::{Connection, types::Value};
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::path::PathBuf;

pub fn build_where(query: &FocusQuery) -> (String, Vec<Value>) {
    if query.criteria.is_empty() {
        return ("1 = 1".into(), Vec::new());
    }
    let joiner = match query.logic {
        FocusLogic::And => " AND ",
        FocusLogic::Or => " OR ",
    };
    let mut clauses = Vec::with_capacity(query.criteria.len());
    let mut params: Vec<Value> = Vec::with_capacity(query.criteria.len() * 2);

    for crit in &query.criteria {
        let expr = match &crit.facet {
            FocusFacet::Format(f) => {
                params.push(Value::Text(f.to_ascii_uppercase()));
                format!("t.codec = ?{}", params.len())
            }
            FocusFacet::SampleRate(sr) => {
                params.push(Value::Integer(*sr as i64));
                format!("t.sample_rate = ?{}", params.len())
            }
            FocusFacet::BitDepth(bd) => {
                params.push(Value::Integer(*bd as i64));
                format!("t.bit_depth = ?{}", params.len())
            }
            FocusFacet::Genre(g) => {
                params.push(Value::Text(g.clone()));
                format!("t.genre = ?{}", params.len())
            }
            FocusFacet::YearRange(a, b) => {
                params.push(Value::Integer(*a as i64));
                let p1 = params.len();
                params.push(Value::Integer(*b as i64));
                let p2 = params.len();
                format!("(t.year >= ?{p1} AND t.year <= ?{p2})")
            }
            FocusFacet::MinDynamicRange(dr) => {
                params.push(Value::Real(*dr as f64));
                format!("t.dynamic_range >= ?{}", params.len())
            }
            FocusFacet::Label(l) => {
                params.push(Value::Text(l.clone()));
                format!("t.label = ?{}", params.len())
            }
            FocusFacet::Composer(id, _) => {
                params.push(Value::Integer(*id));
                format!("t.composer_id = ?{}", params.len())
            }
            FocusFacet::Tag(tag_id, _) => {
                params.push(Value::Integer(*tag_id));
                let p = params.len();
                format!(
                    "(EXISTS (SELECT 1 FROM entity_tags et WHERE et.tag_id = ?{p} AND et.entity_type = 'track' AND et.entity_id = t.id) OR EXISTS (SELECT 1 FROM entity_tags et WHERE et.tag_id = ?{p} AND et.entity_type = 'album' AND et.entity_id = t.album_id))"
                )
            }
            FocusFacet::Root(root_id, _) => {
                params.push(Value::Integer(*root_id));
                format!("t.root_id = ?{}", params.len())
            }
            FocusFacet::Played(true) => "t.play_count > 0".into(),
            FocusFacet::Played(false) => "t.play_count = 0".into(),
            FocusFacet::Favorite(true) => "t.is_favorite = 1".into(),
            FocusFacet::Favorite(false) => "t.is_favorite = 0".into(),
        };
        if crit.negate {
            clauses.push(format!("NOT ({expr})"));
        } else {
            clauses.push(expr);
        }
    }
    (format!("({})", clauses.join(joiner)), params)
}

pub fn execute_focus(conn: &Connection, query: &FocusQuery, limit: usize) -> CoreResult<FocusResult> {
    let (where_sql, params) = build_where(query);
    let mut scan_stmt = conn
        .prepare(&format!(
            "SELECT t.id, t.album_id, t.year FROM tracks t WHERE {where_sql}"
        ))
        .map_err(db_err)?;

    let mut total_tracks = 0u64;
    let mut album_counts: HashMap<i64, u32> = HashMap::new();
    let mut decade_counts: BTreeMap<i32, u32> = BTreeMap::new();
    let mut top_tracks: BinaryHeap<(i64, i64)> = BinaryHeap::with_capacity(limit.saturating_add(1));

    let mut rows = scan_stmt
        .query(rusqlite::params_from_iter(params.iter()))
        .map_err(db_err)?;
    while let Some(r) = rows.next().map_err(db_err)? {
        let track_id: i64 = r.get(0).map_err(db_err)?;
        let album_id: i64 = r.get(1).map_err(db_err)?;
        let year: Option<i32> = r.get(2).map_err(db_err)?;

        total_tracks += 1;
        *album_counts.entry(album_id).or_insert(0) += 1;
        if let Some(y) = year {
            *decade_counts.entry((y / 10) * 10).or_insert(0) += 1;
        }
        if limit > 0 {
            let key = (album_id, track_id);
            if top_tracks.len() < limit {
                top_tracks.push(key);
            } else if let Some(&worst) = top_tracks.peek()
                && key < worst
            {
                top_tracks.pop();
                top_tracks.push(key);
            }
        }
    }

    let total_albums = album_counts.len() as u64;
    let decades: Vec<(i32, u32)> = decade_counts.into_iter().collect();

    let tracks = if top_tracks.is_empty() {
        Vec::new()
    } else {
        let track_ids: Vec<i64> = top_tracks.into_iter().map(|(_, tid)| tid).collect();
        let placeholders = vec!["?"; track_ids.len()].join(",");
        let mut tr_stmt = conn
            .prepare(&format!(
                "SELECT t.id, t.album_id, t.version_id, t.artist_id, f.path, t.title, t.artist_name,
                        a.title, t.disc_no, t.track_no, t.duration_secs, t.format_badge, t.genre,
                        t.is_favorite, t.play_count, t.composer_name, t.work_title, t.movement_title,
                        COALESCE(t.bitrate_kbps, f.bitrate_kbps)
                 FROM tracks t
                 JOIN files f ON f.id = t.file_id
                 JOIN albums a ON a.id = t.album_id
                 WHERE t.id IN ({placeholders})
                 ORDER BY t.album_id, t.disc_no, t.track_no"
            ))
            .map_err(db_err)?;
        tr_stmt
            .query_map(rusqlite::params_from_iter(track_ids.iter()), |r| {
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
                    bitrate_kbps: r
                        .get::<_, Option<i64>>(18)?
                        .filter(|&b| b > 0)
                        .map(|b| b as u32),
                    genre: r.get(12)?,
                    is_favorite: r.get::<_, i64>(13)? != 0,
                    play_count: r.get::<_, i64>(14)? as u32,
                    composer_name: r.get(15)?,
                    work_title: r.get(16)?,
                    movement_title: r.get(17)?,
                })
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?
    };

    let mut albums = Vec::new();
    if limit > 0 && !album_counts.is_empty() {
        let mut id_stmt = conn
            .prepare(&format!(
                "SELECT DISTINCT a.id
                 FROM albums a
                 JOIN tracks t ON t.album_id = a.id
                 WHERE {where_sql}
                 ORDER BY a.norm_title ASC
                 LIMIT ?{}",
                params.len() + 1
            ))
            .map_err(db_err)?;
        let mut alb_params = params.clone();
        alb_params.push(rusqlite::types::Value::Integer(limit as i64));
        let album_ids: Vec<i64> = id_stmt
            .query_map(rusqlite::params_from_iter(alb_params.iter()), |r| r.get::<_, i64>(0))
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        albums = crate::queries::load_albums_by_ids(conn, &album_ids)?;
    }

    Ok(FocusResult {
        query: query.clone(),
        albums,
        tracks,
        total_albums,
        total_tracks,
        decades,
    })
}

pub fn focus_facets_summary(conn: &Connection) -> CoreResult<FocusFacetsSummary> {
    let formats = query_strings(
        conn,
        "SELECT DISTINCT codec FROM tracks WHERE codec != '' ORDER BY codec LIMIT 20",
    )?;
    let genres = query_strings(
        conn,
        "SELECT DISTINCT genre FROM tracks WHERE genre IS NOT NULL AND genre != '' ORDER BY genre LIMIT 32",
    )?;
    let labels = query_strings(
        conn,
        "SELECT DISTINCT label FROM tracks WHERE label IS NOT NULL AND label != '' ORDER BY label LIMIT 32",
    )?;

    let sample_rates = conn
        .prepare("SELECT DISTINCT sample_rate FROM tracks WHERE sample_rate > 0 ORDER BY sample_rate LIMIT 16")
        .map_err(db_err)?
        .query_map([], |r| Ok(r.get::<_, i64>(0)? as u32))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let bit_depths = conn
        .prepare("SELECT DISTINCT bit_depth FROM tracks WHERE bit_depth > 0 ORDER BY bit_depth LIMIT 8")
        .map_err(db_err)?
        .query_map([], |r| Ok(r.get::<_, i64>(0)? as u8))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let composers = conn
        .prepare(
            "SELECT DISTINCT composer_id, composer_name FROM tracks
             WHERE composer_id IS NOT NULL AND composer_name IS NOT NULL AND composer_name != ''
             ORDER BY composer_name LIMIT 40",
        )
        .map_err(db_err)?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let tags = conn
        .prepare(
            "SELECT tg.id, tg.name, COUNT(et.tag_id)
             FROM tags tg
             LEFT JOIN entity_tags et ON et.tag_id = tg.id
             GROUP BY tg.id
             ORDER BY tg.name ASC",
        )
        .map_err(db_err)?
        .query_map([], |r| {
            Ok(TagSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                item_count: r.get::<_, i64>(2)? as u32,
            })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    let decades = conn
        .prepare(
            "SELECT (year / 10) * 10 AS dec, COUNT(*)
             FROM tracks WHERE year IS NOT NULL
             GROUP BY dec ORDER BY dec ASC",
        )
        .map_err(db_err)?
        .query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i64>(1)? as u32)))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;

    Ok(FocusFacetsSummary {
        formats,
        sample_rates,
        bit_depths,
        genres,
        labels,
        tags,
        composers,
        decades,
    })
}

fn query_strings(conn: &Connection, sql: &str) -> CoreResult<Vec<String>> {
    let mut stmt = conn.prepare(sql).map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}
