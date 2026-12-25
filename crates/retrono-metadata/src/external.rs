use retrono_core::MetadataProvider;

/// Optional user-keyed Discogs provider (inactive when token is empty or offline).
#[derive(Default)]
pub struct DiscogsProvider;

impl MetadataProvider for DiscogsProvider {
    fn id(&self) -> &'static str {
        "discogs"
    }
}

/// Optional user-keyed Last.fm provider (inactive when API key is empty or offline).
#[derive(Default)]
pub struct LastFmProvider;

impl MetadataProvider for LastFmProvider {
    fn id(&self) -> &'static str {
        "lastfm"
    }
}
