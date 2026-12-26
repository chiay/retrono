use crate::metadata::{AlbumWorkGroup, ArtistCreditAppearance, CreditEntry, TagSummary, WorkSummary};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageRoot {
    pub id: i64,
    pub path: PathBuf,
    pub added_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryStats {
    pub albums: u64,
    pub tracks: u64,
    pub artists: u64,
    pub genres: u64,
    pub total_duration_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumSummary {
    pub id: i64,
    pub title: String,
    pub artist_id: Option<i64>,
    pub artist_name: String,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub format_badge: String,
    pub artwork_path: Option<PathBuf>,
    pub dominant_rgb: Option<[u8; 3]>,
    pub version_count: u32,
    pub track_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumVersionInfo {
    pub id: i64,
    pub label: String,
    pub format_badge: String,
    pub is_primary: bool,
    pub track_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackRow {
    pub id: i64,
    pub album_id: i64,
    pub version_id: i64,
    pub artist_id: Option<i64>,
    pub path: PathBuf,
    pub title: String,
    pub artist_name: String,
    pub album_title: String,
    pub disc_no: u32,
    pub track_no: u32,
    pub duration_secs: f64,
    pub format_badge: String,
    pub genre: Option<String>,
    #[serde(default)]
    pub is_favorite: bool,
    #[serde(default)]
    pub play_count: u32,
    #[serde(default)]
    pub composer_name: Option<String>,
    #[serde(default)]
    pub work_title: Option<String>,
    #[serde(default)]
    pub movement_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlbumDetail {
    pub summary: AlbumSummary,
    pub versions: Vec<AlbumVersionInfo>,
    pub active_version_id: i64,
    pub artwork_large_path: Option<PathBuf>,
    pub tracks: Vec<TrackRow>,
    #[serde(default)]
    pub credits: Vec<CreditEntry>,
    #[serde(default)]
    pub works: Vec<AlbumWorkGroup>,
    #[serde(default)]
    pub tags: Vec<TagSummary>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub id: i64,
    pub name: String,
    pub album_count: u32,
    pub track_count: u32,
    pub artwork_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtistDetail {
    pub summary: ArtistSummary,
    pub albums: Vec<AlbumSummary>,
    pub tracks: Vec<TrackRow>,
    #[serde(default)]
    pub bio: Option<String>,
    #[serde(default)]
    pub credits: Vec<ArtistCreditAppearance>,
    #[serde(default)]
    pub compositions: Vec<WorkSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenreSummary {
    pub name: String,
    pub album_count: u32,
    pub track_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub format_badge: Option<String>,
    pub duration_secs: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchResults {
    pub query: String,
    pub artists: Vec<ArtistSummary>,
    pub albums: Vec<AlbumSummary>,
    pub tracks: Vec<TrackRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibrarySnapshot {
    pub stats: LibraryStats,
    pub roots: Vec<StorageRoot>,
    pub recent_albums: Vec<AlbumSummary>,
    pub albums: Arc<[AlbumSummary]>,
    pub tracks: Arc<[TrackRow]>,
    pub artists: Arc<[ArtistSummary]>,
    pub genres: Vec<GenreSummary>,
}

impl Default for LibrarySnapshot {
    fn default() -> Self {
        Self {
            stats: LibraryStats::default(),
            roots: Vec::new(),
            recent_albums: Vec::new(),
            albums: Arc::from([]),
            tracks: Arc::from([]),
            artists: Arc::from([]),
            genres: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScannedFile {
    pub root_id: i64,
    pub path: PathBuf,
    pub dir_path: PathBuf,
    pub mtime_secs: i64,
    pub size_bytes: u64,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub disc_no: u32,
    pub track_no: u32,
    pub duration_secs: f64,
    pub codec: String,
    pub sample_rate: u32,
    pub bit_depth: u8,
    pub channels: u16,
    pub format_badge: String,
    pub artwork_hash: Option<String>,
    pub artwork_sm: Option<PathBuf>,
    pub artwork_lg: Option<PathBuf>,
    pub dominant_rgb: Option<[u8; 3]>,
    pub label: Option<String>,
    pub composer: Option<String>,
    pub conductor: Option<String>,
    pub ensemble: Option<String>,
    pub work_title: Option<String>,
    pub movement_title: Option<String>,
    pub movement_no: Option<u32>,
    pub credits: Vec<(String, String, String)>,
}
