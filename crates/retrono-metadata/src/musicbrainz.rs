use retrono_core::{CreditEntry, MetadataProvider};
use retrono_db::SqliteStore;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct MusicBrainzProvider {
    db: SqliteStore,
    client: reqwest::Client,
    last_req: Mutex<Option<Instant>>,
}

impl MusicBrainzProvider {
    pub fn new(db: SqliteStore, client: reqwest::Client) -> Self {
        Self {
            db,
            client,
            last_req: Mutex::new(None),
        }
    }

    async fn throttle(&self) {
        let wait = {
            let guard = self.last_req.lock().unwrap();
            guard
                .and_then(|t| Duration::from_secs(1).checked_sub(t.elapsed()))
                .unwrap_or(Duration::ZERO)
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        *self.last_req.lock().unwrap() = Some(Instant::now());
    }

    pub async fn fetch_recording_credits(
        &self,
        artist: &str,
        title: &str,
        offline_mode: bool,
    ) -> Vec<CreditEntry> {
        let key = format!("mb:rec:{}:{}", artist.to_lowercase(), title.to_lowercase());
        if let Ok(Some(cached)) = self.db.get_metadata_cache(&key) {
            return parse_mb_credits(&cached);
        }
        if offline_mode || artist.trim().is_empty() || title.trim().is_empty() {
            return Vec::new();
        }
        self.throttle().await;
        let query = format!("recording:\"{title}\" AND artist:\"{artist}\"");
        let Ok(resp) = self
            .client
            .get("https://musicbrainz.org/ws/2/recording")
            .query(&[("query", query.as_str()), ("fmt", "json"), ("limit", "1")])
            .send()
            .await
        else {
            return Vec::new();
        };
        let Ok(resp) = resp.error_for_status() else {
            return Vec::new();
        };
        let Ok(body) =
            crate::read_response_text_limited(resp, crate::MAX_METADATA_BODY_BYTES).await
        else {
            return Vec::new();
        };
        let _ = self
            .db
            .set_metadata_cache(key, self.id().into(), body.clone());
        parse_mb_credits(&body)
    }
}

fn parse_mb_credits(json: &str) -> Vec<CreditEntry> {
    let Ok(val) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Some(recs) = val.get("recordings").and_then(Value::as_array) else {
        return out;
    };
    if let Some(first) = recs.first() {
        if let Some(credits) = first.get("artist-credit").and_then(Value::as_array) {
            for c in credits {
                if let Some(name) = c.get("name").and_then(Value::as_str) {
                    out.push(CreditEntry {
                        person_id: 0,
                        person_name: name.to_string(),
                        role_category: "Primary Artists".into(),
                        role_name: "Artist".into(),
                    });
                }
            }
        }
    }
    out
}

impl MetadataProvider for MusicBrainzProvider {
    fn id(&self) -> &'static str {
        "musicbrainz"
    }
}
