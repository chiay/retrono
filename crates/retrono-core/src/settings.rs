use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShortcutAction {
    PlayPause,
    NextTrack,
    PrevTrack,
    GlobalSearch,
    FilterView,
    ToggleQueue,
    ToggleNowPlaying,
    NavBack,
    NavForward,
    VolumeUp,
    VolumeDown,
    ToggleMute,
    ToggleSidebar,
    ToggleSignalPath,
    OpenSettings,
}

impl ShortcutAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "Play / Pause",
            Self::NextTrack => "Next Track",
            Self::PrevTrack => "Previous Track",
            Self::GlobalSearch => "Global Search",
            Self::FilterView => "Filter Current View",
            Self::ToggleQueue => "Toggle Queue",
            Self::ToggleNowPlaying => "Toggle Now Playing",
            Self::NavBack => "Navigate Back",
            Self::NavForward => "Navigate Forward",
            Self::VolumeUp => "Volume Up",
            Self::VolumeDown => "Volume Down",
            Self::ToggleMute => "Mute / Unmute",
            Self::ToggleSidebar => "Toggle Sidebar",
            Self::ToggleSignalPath => "Open Signal Path",
            Self::OpenSettings => "Open Settings",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBinding {
    pub key: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl KeyBinding {
    pub fn new(key: &str, ctrl: bool, alt: bool, shift: bool, meta: bool) -> Self {
        Self {
            key: key.to_string(),
            ctrl,
            alt,
            shift,
            meta,
        }
    }

    pub fn display_label(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.meta {
            parts.push("Cmd".to_string());
        }
        let k = match self.key.as_str() {
            "space" => "Space".to_string(),
            "left" => "Left".to_string(),
            "right" => "Right".to_string(),
            "up" => "Up".to_string(),
            "down" => "Down".to_string(),
            other => {
                if other.len() == 1 {
                    other.to_ascii_uppercase()
                } else {
                    other.to_string()
                }
            }
        };
        parts.push(k);
        parts.join("+")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutBinding {
    pub action: ShortcutAction,
    pub binding: KeyBinding,
}

pub fn default_shortcuts() -> Vec<ShortcutBinding> {
    let b = |action, key, ctrl, alt, shift| ShortcutBinding {
        action,
        binding: KeyBinding::new(key, ctrl, alt, shift, false),
    };
    vec![
        b(ShortcutAction::PlayPause, "space", false, false, false),
        b(ShortcutAction::NextTrack, "right", true, false, false),
        b(ShortcutAction::PrevTrack, "left", true, false, false),
        b(ShortcutAction::GlobalSearch, "f", true, false, false),
        b(ShortcutAction::FilterView, "/", false, false, false),
        b(ShortcutAction::ToggleQueue, "e", true, false, false),
        b(ShortcutAction::ToggleNowPlaying, "p", true, false, false),
        b(ShortcutAction::NavBack, "left", false, true, false),
        b(ShortcutAction::NavForward, "right", false, true, false),
        b(ShortcutAction::VolumeUp, "up", true, false, false),
        b(ShortcutAction::VolumeDown, "down", true, false, false),
        b(ShortcutAction::ToggleMute, "m", true, false, false),
        b(ShortcutAction::ToggleSidebar, "b", true, false, false),
        b(ShortcutAction::ToggleSignalPath, "s", true, false, true),
        b(ShortcutAction::OpenSettings, ",", true, false, false),
    ]
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryCleanupReport {
    pub missing_files: usize,
    pub orphaned_albums: usize,
    pub stale_artwork_files: usize,
    pub reclaimed_bytes: u64,
    pub executed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackTagEdit {
    pub track_id: i64,
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub composer: Option<String>,
    pub label: Option<String>,
    pub write_to_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumIdentificationCandidate {
    pub mbid: String,
    pub title: String,
    pub artist: String,
    pub year: Option<i32>,
    pub label: Option<String>,
    pub track_count: u32,
    pub score: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupInfo {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub created_epoch_secs: i64,
}
