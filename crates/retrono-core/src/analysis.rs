use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const WAVEFORM_BINS: usize = 2048;
pub const ACOUSTIC_DIMS: usize = 23;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackAnalysis {
    pub track_id: i64,
    pub lufs_integrated: f64,
    pub album_lufs: Option<f64>,
    pub true_peak_db: f64,
    pub dynamic_range: f64,
    pub silence_start_ms: u64,
    pub silence_end_ms: u64,
    pub waveform: Vec<u8>,
    pub embedding: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VolumeLevelingMode {
    #[default]
    Off,
    Track,
    Album,
    Auto,
}

impl VolumeLevelingMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Track => "Track",
            Self::Album => "Album",
            Self::Auto => "Auto",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VolumeLevelingConfig {
    pub mode: VolumeLevelingMode,
    pub target_lufs: f32,
}

impl Default for VolumeLevelingConfig {
    fn default() -> Self {
        Self {
            mode: VolumeLevelingMode::Off,
            target_lufs: -14.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::All => "All",
            Self::One => "One",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlayAction {
    #[default]
    PlayNow,
    PlayNext,
    AddToQueue,
    Shuffle,
}

impl PlayAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::PlayNow => "Play Now",
            Self::PlayNext => "Play Next",
            Self::AddToQueue => "Add to Queue",
            Self::Shuffle => "Shuffle",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlayActionPrefs {
    pub album: PlayAction,
    pub track: PlayAction,
    pub artist: PlayAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueEntry {
    pub path: PathBuf,
    pub track_id: Option<i64>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork_path: Option<PathBuf>,
    pub duration_secs: f64,
    pub format_badge: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QueueSnapshot {
    pub history: Vec<QueueEntry>,
    pub current: Option<QueueEntry>,
    pub upcoming: Vec<QueueEntry>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    #[serde(default)]
    pub play_across_albums: bool,
    pub sleep_timer_remaining_secs: Option<u64>,
    pub crossfade_secs: f32,
    pub volume_leveling: VolumeLevelingConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: i64,
    pub profile_id: i64,
    pub track_id: Option<i64>,
    pub path: PathBuf,
    pub title: String,
    pub artist_name: String,
    pub album_title: String,
    pub artwork_path: Option<PathBuf>,
    pub duration_secs: f64,
    pub played_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenLaterItem {
    pub id: i64,
    pub profile_id: i64,
    pub entity_type: String,
    pub entity_id: i64,
    pub title: String,
    pub subtitle: String,
    pub artwork_path: Option<PathBuf>,
    pub added_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: i64,
    pub name: String,
    pub track_count: u64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UserStateSnapshot {
    pub profiles: Vec<Profile>,
    pub active_profile_id: i64,
    pub listen_later: Vec<ListenLaterItem>,
    pub history: Vec<HistoryEntry>,
    pub playlists: Vec<PlaylistSummary>,
    pub play_actions: PlayActionPrefs,
}
