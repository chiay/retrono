use retrono_core::MetadataProvider;
use retrono_db::SqliteStore;

pub struct CoverArtProvider {
    db: SqliteStore,
    client: reqwest::Client,
}

impl CoverArtProvider {
    pub fn new(db: SqliteStore, client: reqwest::Client) -> Self {
        Self { db, client }
    }

    pub async fn front_cover_url(&self, release_mbid: &str, offline_mode: bool) -> Option<String> {
        let key = format!("caa:release:{release_mbid}");
        if let Ok(Some(cached)) = self.db.get_metadata_cache(&key) {
            return if cached.is_empty() { None } else { Some(cached) };
        }
        if offline_mode || release_mbid.trim().is_empty() {
            return None;
        }
        let encoded_mbid = crate::percent_encode_path_segment(release_mbid.trim());
        let url = format!("https://coverartarchive.org/release/{encoded_mbid}/front-500");
        let resp = self.client.head(&url).send().await.ok()?;
        if resp.status().is_success() {
            let final_url = resp.url().to_string();
            let _ = self
                .db
                .set_metadata_cache(key, self.id().into(), final_url.clone());
            Some(final_url)
        } else {
            None
        }
    }
}

impl MetadataProvider for CoverArtProvider {
    fn id(&self) -> &'static str {
        "cover-art-archive"
    }
}
