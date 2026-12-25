use crate::analysis::{
    PlayActionPrefs, QueueSnapshot, UserStateSnapshot, VolumeLevelingConfig,
};
use crate::audio::{DeviceInfo, OutputConfig, PlaybackState};
use crate::dsp::{DspConfig, DspPreset, OpraProfile};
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
    QueuePlayNext(Vec<PathBuf>),
    QueueAddEnd(Vec<PathBuf>),
    QueueJumpTo(usize),
    QueueRemove(usize),
    QueueMove {
        from: usize,
        to: usize,
    },
    QueueClear,
    ToggleShuffle,
    CycleRepeat,
    SaveQueueAsPlaylist(String),
    PlayPlaylist(i64),
    SetCrossfadeSecs(f32),
    SetVolumeLeveling(VolumeLevelingConfig),
    SetSleepTimer(Option<u64>),
    AnalyzeLibrary,
    AnalyzeTrack(PathBuf),
    CreateProfile(String),
    SwitchProfile(i64),
    AddListenLater {
        entity_type: String,
        entity_id: i64,
    },
    RemoveListenLater(i64),
    ClearHistory,
    SetPlayActions(PlayActionPrefs),
    SetDspConfig(DspConfig),
    SaveDspPreset {
        name: String,
        config: DspConfig,
    },
    DeleteDspPreset(String),
    SyncOpraCatalog,
    SearchOpra(String),
    ApplyOpraProfile(String),
    OpenAsioControlPanel(Option<String>),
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
    QueueUpdated(QueueSnapshot),
    UserStateUpdated(UserStateSnapshot),
    AnalysisProgress {
        analyzing: bool,
        analyzed: u64,
        total: u64,
    },
    DspConfigUpdated {
        config: DspConfig,
        presets: Vec<DspPreset>,
    },
    OpraCatalogUpdated {
        syncing: bool,
        total: usize,
        results: Vec<OpraProfile>,
    },
    Error(String),
}
