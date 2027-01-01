use retrono_core::{MetadataProvider, TrackLyrics};
use retrono_db::{SqliteStore, graph::parse_lrc_lines};
use serde_json::Value;

pub struct LrclibProvider {
    db: SqliteStore,
    client: reqwest::Client,
}

impl LrclibProvider {
    pub fn new(db: SqliteStore, client: reqwest::Client) -> Self {
        Self { db, client }
    }

    pub async fn fetch_lyrics(
        &self,
        track_id: Option<i64>,
        artist: &str,
        title: &str,
        duration_secs: f64,
        offline_mode: bool,
    ) -> Option<TrackLyrics> {
        if let Some(tid) = track_id {
            if let Ok(Some(stored)) = self.db.load_track_lyrics(tid) {
                return Some(stored);
            }
        }
        let key = format!("lrc:{}:{}", artist.to_lowercase(), title.to_lowercase());
        if let Ok(Some(cached)) = self.db.get_metadata_cache(&key) {
            return parse_lrclib_json(&cached);
        }
        if offline_mode || artist.trim().is_empty() || title.trim().is_empty() {
            return None;
        }
        let dur_s = duration_secs.round().max(1.0) as u64;
        let resp = self
            .client
            .get("https://lrclib.net/api/get")
            .query(&[
                ("artist_name", artist),
                ("track_name", title),
                ("duration", &dur_s.to_string()),
            ])
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        let body = crate::read_response_text_limited(resp, crate::MAX_METADATA_BODY_BYTES)
            .await
            .ok()?;
        let _ = self
            .db
            .set_metadata_cache(key, self.id().into(), body.clone());
        let val: Value = serde_json::from_str(&body).ok()?;
        let synced = val
            .get("syncedLyrics")
            .and_then(Value::as_str)
            .map(str::to_string);
        let plain = val
            .get("plainLyrics")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(tid) = track_id {
            let _ = self
                .db
                .save_track_lyrics(tid, synced.clone(), plain.clone());
        }
        let lines = synced.as_deref().map(parse_lrc_lines).unwrap_or_default();
        if lines.is_empty() && plain.is_none() {
            None
        } else {
            Some(TrackLyrics {
                synced: lines,
                plain,
            })
        }
    }
}

fn parse_lrclib_json(json: &str) -> Option<TrackLyrics> {
    let val: Value = serde_json::from_str(json).ok()?;
    let synced = val.get("syncedLyrics").and_then(Value::as_str);
    let plain = val
        .get("plainLyrics")
        .and_then(Value::as_str)
        .map(str::to_string);
    let lines = synced.map(parse_lrc_lines).unwrap_or_default();
    if lines.is_empty() && plain.is_none() {
        None
    } else {
        Some(TrackLyrics {
            synced: lines,
            plain,
        })
    }
}

impl MetadataProvider for LrclibProvider {
    fn id(&self) -> &'static str {
        "lrclib"
    }
}
