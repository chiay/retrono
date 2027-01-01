use retrono_core::{MetadataProvider, RadioStation};
use retrono_db::SqliteStore;
use serde_json::Value;

pub struct RadioBrowserProvider {
    db: SqliteStore,
    client: reqwest::Client,
}

impl RadioBrowserProvider {
    pub fn new(db: SqliteStore, client: reqwest::Client) -> Self {
        Self { db, client }
    }

    pub async fn search(&self, query: &str, offline_mode: bool) -> Vec<RadioStation> {
        let local = self.db.list_radio_stations().unwrap_or_default();
        let q = query.trim().to_ascii_lowercase();
        let filter_local = || -> Vec<RadioStation> {
            if q.is_empty() {
                local.clone()
            } else {
                local
                    .iter()
                    .filter(|s| {
                        format!("{} {} {}", s.name, s.tags, s.country)
                            .to_ascii_lowercase()
                            .contains(&q)
                    })
                    .cloned()
                    .collect()
            }
        };

        if offline_mode || q.is_empty() {
            return filter_local();
        }
        let key = format!("radio:search:{q}");
        if let Ok(Some(cached)) = self.db.get_metadata_cache(&key) {
            let parsed = parse_stations(&cached);
            if !parsed.is_empty() {
                return parsed;
            }
        }
        let Ok(resp) = self
            .client
            .get("https://de1.api.radio-browser.info/json/stations/search")
            .query(&[
                ("name", q.as_str()),
                ("limit", "25"),
                ("order", "votes"),
                ("reverse", "true"),
                ("hidebroken", "true"),
            ])
            .send()
            .await
        else {
            return filter_local();
        };
        let Ok(resp) = resp.error_for_status() else {
            return filter_local();
        };
        let Ok(body) =
            crate::read_response_text_limited(resp, crate::MAX_RADIO_BROWSER_BODY_BYTES).await
        else {
            return filter_local();
        };
        let _ = self
            .db
            .set_metadata_cache(key, self.id().into(), body.clone());
        let parsed = parse_stations(&body);
        if parsed.is_empty() {
            filter_local()
        } else {
            parsed
        }
    }
}

fn parse_stations(json: &str) -> Vec<RadioStation> {
    let Ok(arr) = serde_json::from_str::<Vec<Value>>(json) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let name = v.get("name").and_then(Value::as_str)?.trim().to_string();
            let stream_url = v
                .get("url_resolved")
                .or_else(|| v.get("url"))
                .and_then(Value::as_str)?
                .trim()
                .to_string();
            if name.is_empty() || stream_url.is_empty() {
                return None;
            }
            Some(RadioStation {
                id: 0,
                name,
                stream_url,
                country: v
                    .get("country")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                codec: v
                    .get("codec")
                    .and_then(Value::as_str)
                    .unwrap_or("MP3")
                    .to_string(),
                bitrate: v.get("bitrate").and_then(Value::as_u64).unwrap_or(0) as u32,
                tags: v
                    .get("tags")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                is_favorite: false,
            })
        })
        .collect()
}

pub fn builtin_radio_stations() -> Vec<RadioStation> {
    vec![
        RadioStation {
            id: 0,
            name: "Radio Paradise — Main Mix (FLAC)".into(),
            stream_url: "https://stream.radioparadise.com/flac".into(),
            country: "US".into(),
            codec: "FLAC".into(),
            bitrate: 1411,
            tags: "eclectic, rock, folk, lossless".into(),
            is_favorite: true,
        },
        RadioStation {
            id: 0,
            name: "Radio Paradise — Mellow Mix (FLAC)".into(),
            stream_url: "https://stream.radioparadise.com/mellow-flac".into(),
            country: "US".into(),
            codec: "FLAC".into(),
            bitrate: 1411,
            tags: "mellow, ambient, acoustic, lossless".into(),
            is_favorite: false,
        },
        RadioStation {
            id: 0,
            name: "SomaFM — Groove Salad".into(),
            stream_url: "https://ice1.somafm.com/groovesalad-256-mp3".into(),
            country: "US".into(),
            codec: "MP3".into(),
            bitrate: 256,
            tags: "downtempo, ambient, electronic".into(),
            is_favorite: false,
        },
        RadioStation {
            id: 0,
            name: "SomaFM — Drone Zone".into(),
            stream_url: "https://ice1.somafm.com/dronezone-256-mp3".into(),
            country: "US".into(),
            codec: "MP3".into(),
            bitrate: 256,
            tags: "ambient, atmospheric".into(),
            is_favorite: false,
        },
        RadioStation {
            id: 0,
            name: "FIP — Radio France".into(),
            stream_url: "https://icecast.radiofrance.fr/fip-hifi.aac".into(),
            country: "France".into(),
            codec: "AAC".into(),
            bitrate: 192,
            tags: "eclectic, jazz, soul, classical".into(),
            is_favorite: false,
        },
    ]
}

impl MetadataProvider for RadioBrowserProvider {
    fn id(&self) -> &'static str {
        "radio-browser"
    }
}
