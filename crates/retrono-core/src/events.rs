use crate::audio::{DeviceInfo, OutputConfig, PlaybackState};
use crate::library::{
    AlbumDetail, ArtistDetail, FolderEntry, LibrarySnapshot, SearchResults,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CoreCommand {
    OpenFiles(Vec<PathBuf>),
    QueueNext(PathBuf),
    PlayTracks {
        paths: Vec<PathBuf>,
        start_index: usize,
    },
    TogglePlayPause,
    Stop,
    Seek(f64),
    NextTrack,
    PrevTrack,
    SetVolume(f32),
    ToggleMute,
    SelectDevice(OutputConfig),
    RefreshDevices,
    AddWatchedFolder(PathBuf),
    AddWatchedFolders(Vec<PathBuf>),
    RemoveWatchedFolder(i64),
    RescanLibrary,
    LoadLibrary,
    LoadAlbumDetail {
        album_id: i64,
        version_id: Option<i64>,
    },
    SetPrimaryVersion {
        album_id: i64,
        version_id: i64,
    },
    LoadArtistDetail(i64),
    LoadFolder(Option<PathBuf>),
    SearchLibrary(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CoreEvent {
    PlaybackUpdated(PlaybackState),
    DevicesUpdated(Vec<DeviceInfo>),
    LibraryUpdated(LibrarySnapshot),
    AlbumDetailLoaded(AlbumDetail),
    ArtistDetailLoaded(ArtistDetail),
    FolderLoaded {
        current: Option<PathBuf>,
        entries: Vec<FolderEntry>,
    },
    SearchResultsLoaded(SearchResults),
    ScanProgress {
        scanning: bool,
        scanned_files: u64,
        total_files: u64,
    },
    Error(String),
}
