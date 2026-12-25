use crate::library::{AlbumSummary, TrackRow};
use crate::nav::Route;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditEntry {
    pub person_id: i64,
    pub person_name: String,
    pub role_category: String,
    pub role_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistCreditAppearance {
    pub album_id: i64,
    pub album_title: String,
    pub track_id: Option<i64>,
    pub track_title: Option<String>,
    pub role_category: String,
    pub role_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerSummary {
    pub person_id: i64,
    pub name: String,
    pub work_count: u32,
    pub performance_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkSummary {
    pub id: i64,
    pub title: String,
    pub composer_id: Option<i64>,
    pub composer_name: String,
    pub catalog_no: Option<String>,
    pub musical_key: Option<String>,
    pub performance_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerformanceSummary {
    pub id: i64,
    pub work_id: i64,
    pub album_id: i64,
    pub album_title: String,
    pub artwork_path: Option<PathBuf>,
    pub conductor: Option<String>,
    pub ensemble: Option<String>,
    pub recording_year: Option<i32>,
    pub format_badge: String,
    pub tracks: Vec<TrackRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkDetail {
    pub summary: WorkSummary,
    pub performances: Vec<PerformanceSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlbumWorkGroup {
    pub work_id: i64,
    pub work_title: String,
    pub composer_name: String,
    pub catalog_no: Option<String>,
    pub tracks: Vec<TrackRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FocusFacet {
    Format(String),
    SampleRate(u32),
    BitDepth(u8),
    Genre(String),
    YearRange(i32, i32),
    MinDynamicRange(u8),
    Label(String),
    Composer(i64, String),
    Tag(i64, String),
    Root(i64, String),
    Played(bool),
    Favorite(bool),
}

impl FocusFacet {
    pub fn label(&self) -> String {
        match self {
            Self::Format(f) => f.clone(),
            Self::SampleRate(sr) => {
                if sr % 1000 == 0 {
                    format!("{} kHz", sr / 1000)
                } else {
                    format!("{:.1} kHz", *sr as f32 / 1000.0)
                }
            }
            Self::BitDepth(b) => format!("{b}-bit"),
            Self::Genre(g) => g.clone(),
            Self::YearRange(a, b) => format!("{a}–{b}"),
            Self::MinDynamicRange(dr) => format!("DR{dr}+"),
            Self::Label(l) => l.clone(),
            Self::Composer(_, name) => name.clone(),
            Self::Tag(_, name) => format!("#{name}"),
            Self::Root(_, name) => name.clone(),
            Self::Played(true) => "Played".into(),
            Self::Played(false) => "Unplayed".into(),
            Self::Favorite(true) => "Favorites".into(),
            Self::Favorite(false) => "Non-Favorites".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusCriterion {
    pub facet: FocusFacet,
    pub negate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FocusLogic {
    #[default]
    And,
    Or,
}

impl FocusLogic {
    pub fn label(self) -> &'static str {
        match self {
            Self::And => "AND",
            Self::Or => "OR",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusQuery {
    pub criteria: Vec<FocusCriterion>,
    pub logic: FocusLogic,
}

impl FocusQuery {
    pub fn is_empty(&self) -> bool {
        self.criteria.is_empty()
    }

    /// 3-state chip cycle: Off -> Include -> Exclude -> Off.
    pub fn cycle_facet(&mut self, facet: FocusFacet) {
        if let Some(pos) = self.criteria.iter().position(|c| c.facet == facet) {
            if !self.criteria[pos].negate {
                self.criteria[pos].negate = true;
            } else {
                self.criteria.remove(pos);
            }
        } else {
            self.criteria.push(FocusCriterion {
                facet,
                negate: false,
            });
        }
    }

    pub fn facet_state(&self, facet: &FocusFacet) -> Option<bool> {
        self.criteria
            .iter()
            .find(|c| &c.facet == facet)
            .map(|c| c.negate)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagSummary {
    pub id: i64,
    pub name: String,
    pub item_count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusFacetsSummary {
    pub formats: Vec<String>,
    pub sample_rates: Vec<u32>,
    pub bit_depths: Vec<u8>,
    pub genres: Vec<String>,
    pub labels: Vec<String>,
    pub tags: Vec<TagSummary>,
    pub composers: Vec<(i64, String)>,
    pub decades: Vec<(i32, u32)>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FocusResult {
    pub query: FocusQuery,
    pub albums: Vec<AlbumSummary>,
    pub tracks: Vec<TrackRow>,
    pub total_albums: u64,
    pub total_tracks: u64,
    pub decades: Vec<(i32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: i64,
    pub name: String,
    pub route: Route,
    pub focus: FocusQuery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartPlaylistSummary {
    pub id: i64,
    pub name: String,
    pub focus: FocusQuery,
    pub track_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadioStation {
    pub id: i64,
    pub name: String,
    pub stream_url: String,
    pub country: String,
    pub codec: String,
    pub bitrate: u32,
    pub tags: String,
    pub is_favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyMix {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub artwork_path: Option<PathBuf>,
    pub tracks: Vec<TrackRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackLyrics {
    pub synced: Vec<LyricLine>,
    pub plain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NowPlayingEnrichment {
    pub track_path: PathBuf,
    pub lyrics: Option<TrackLyrics>,
    pub artist_bio: Option<String>,
    pub credits: Vec<CreditEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataSettings {
    pub offline_mode: bool,
    pub musicbrainz: bool,
    pub cover_art_archive: bool,
    pub wikipedia: bool,
    pub lrclib: bool,
    pub radio_browser: bool,
    pub acoustid: bool,
    pub acoustid_api_key: String,
    pub discogs_token: String,
    pub lastfm_api_key: String,
}

impl Default for MetadataSettings {
    fn default() -> Self {
        Self {
            offline_mode: false,
            musicbrainz: true,
            cover_art_archive: true,
            wikipedia: true,
            lrclib: true,
            radio_browser: true,
            acoustid: true,
            acoustid_api_key: String::new(),
            discogs_token: String::new(),
            lastfm_api_key: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GraphStateSnapshot {
    pub composers: Vec<ComposerSummary>,
    pub works: Vec<WorkSummary>,
    pub tags: Vec<TagSummary>,
    pub bookmarks: Vec<Bookmark>,
    pub smart_playlists: Vec<SmartPlaylistSummary>,
    pub radio_stations: Vec<RadioStation>,
    pub daily_mixes: Vec<DailyMix>,
    pub facets: FocusFacetsSummary,
    pub local_radio_enabled: bool,
    pub metadata_settings: MetadataSettings,
}
