use retrono_core::MetadataProvider;
use retrono_db::SqliteStore;
use serde_json::Value;

pub struct WikipediaProvider {
    db: SqliteStore,
    client: reqwest::Client,
}

impl WikipediaProvider {
    pub fn new(db: SqliteStore, client: reqwest::Client) -> Self {
        Self { db, client }
    }

    pub async fn fetch_bio(&self, name: &str, offline_mode: bool) -> Option<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let key = format!("wiki:{}", trimmed.to_lowercase());
        if let Ok(Some(cached)) = self.db.get_metadata_cache(&key) {
            return if cached.is_empty() { None } else { Some(cached) };
        }
        if offline_mode {
            return None;
        }
        let slug = crate::percent_encode_path_segment(&trimmed.replace(' ', "_"));
        let url = format!("https://en.wikipedia.org/api/rest_v1/page/summary/{slug}");
        let resp = self.client.get(&url).send().await.ok()?.error_for_status().ok()?;
        let body = crate::read_response_text_limited(resp, crate::MAX_METADATA_BODY_BYTES)
            .await
            .ok()?;
        let val: Value = serde_json::from_str(&body).ok()?;
        let extract = val.get("extract").and_then(Value::as_str)?.trim().to_string();
        if extract.is_empty() {
            return None;
        }
        let _ = self
            .db
            .set_metadata_cache(key, self.id().into(), extract.clone());
        Some(extract)
    }
}

impl MetadataProvider for WikipediaProvider {
    fn id(&self) -> &'static str {
        "wikipedia"
    }
}
