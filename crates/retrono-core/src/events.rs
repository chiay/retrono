use crate::analysis::{
    PlayActionPrefs, QueueSnapshot, UserStateSnapshot, VolumeLevelingConfig,
};
use crate::audio::{DeviceInfo, OutputConfig, PlaybackState};
use crate::dsp::{DspConfig, DspPreset, OpraProfile};
use crate::library::{
    AlbumDetail, AlbumSummary, ArtistDetail, FolderEntry, LibrarySnapshot, LibraryStats,
    SearchResults, TrackRow,
};
use crate::metadata::{
    FocusQuery, FocusResult, GraphStateSnapshot, MetadataSettings, NowPlayingEnrichment,
    RadioStation, WorkDetail,
};
use crate::nav::{Route, UiPrefs};
use crate::network::{NetworkSettings, ServerStatus, ZonesSnapshot};
use crate::settings::{
    AlbumIdentificationCandidate, BackupInfo, LibraryCleanupReport, ShortcutBinding, TrackTagEdit,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CoreCommand {
    OpenFiles(Vec<PathBuf>),
    QueueNext(PathBuf),
    PlayTracks {
        paths: Arc<[PathBuf]>,
        start_index: usize,
    },
    PlayShuffled {
        paths: Arc<[PathBuf]>,
        start_index: Option<usize>,
    },
    Play,
    Pause,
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
    RenameProfile {
        id: i64,
        name: String,
    },
    DeleteProfile(i64),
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
    ApplyFocus(FocusQuery),
    SaveBookmark {
        name: String,
        route: Route,
        focus: FocusQuery,
    },
    DeleteBookmark(i64),
    CreateTag(String),
    DeleteTag(i64),
    ToggleEntityTag {
        entity_type: String,
        entity_id: i64,
        tag_id: i64,
    },
    LoadTagItems(i64),
    SaveSmartPlaylist {
        name: String,
        focus: FocusQuery,
    },
    DeleteSmartPlaylist(i64),
    PlaySmartPlaylist(i64),
    LoadWorkDetail(i64),
    AssignTrackWork {
        track_id: i64,
        work_title: String,
        composer_name: String,
        catalog_no: Option<String>,
        movement_no: Option<u32>,
        movement_title: Option<String>,
    },
    ToggleTrackFavorite(i64),
    SearchRadio(String),
    PlayRadioStation(RadioStation),
    AddCustomRadio {
        name: String,
        stream_url: String,
    },
    ToggleRadioFavorite(i64),
    ToggleLocalRadio,
    TogglePlayAcrossAlbums,
    StartLocalRadioFromTrack(i64),
    PlayDailyMix(String),
    SetMetadataSettings(MetadataSettings),
    EnrichCurrentTrack,
    IdentifyTrackAcoustId(PathBuf),
    SelectZone(String),
    GroupZones {
        master_id: String,
        member_ids: Vec<String>,
    },
    UngroupZone(String),
    TransferZone {
        from_zone_id: String,
        to_zone_id: String,
    },
    SetZoneVolume {
        zone_id: String,
        volume: f32,
    },
    SetZoneClockPriority {
        zone_id: String,
        priority: u8,
    },
    SetNetworkSettings(NetworkSettings),
    RefreshNetworkEndpoints,
    BackupDatabase(Option<PathBuf>),
    RestoreDatabase(PathBuf),
    PreviewLibraryCleanup,
    ExecuteLibraryCleanup,
    SaveTrackTags(TrackTagEdit),
    IdentifyAlbum(i64),
    ApplyAlbumIdentification {
        album_id: i64,
        title: String,
        artist: String,
        year: Option<i32>,
        label: Option<String>,
    },
    SetShortcuts(Vec<ShortcutBinding>),
    ResetShortcuts,
    SetUiPrefs(UiPrefs),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CoreEvent {
    PlaybackUpdated(PlaybackState),
    PlaybackPositionUpdated {
        position_secs: f64,
        processing_speed: Option<f32>,
        clipping: bool,
    },
    StatsUpdated(LibraryStats),
    TrackUpdated(TrackRow),
    AlbumSummaryUpdated(AlbumSummary),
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
    GraphStateUpdated(GraphStateSnapshot),
    FocusResultsLoaded(FocusResult),
    WorkDetailLoaded(WorkDetail),
    TagItemsLoaded {
        tag_id: i64,
        albums: Vec<AlbumSummary>,
        tracks: Vec<TrackRow>,
    },
    RadioDirectoryLoaded(Vec<RadioStation>),
    NowPlayingEnriched(NowPlayingEnrichment),
    ZonesUpdated(ZonesSnapshot),
    NetworkStatusUpdated {
        settings: NetworkSettings,
        status: ServerStatus,
    },
    BackupCompleted(BackupInfo),
    RestoreCompleted(PathBuf),
    CleanupReportLoaded(LibraryCleanupReport),
    AlbumIdentified {
        album_id: i64,
        candidates: Vec<AlbumIdentificationCandidate>,
    },
    ShortcutsUpdated(Vec<ShortcutBinding>),
    UiPrefsUpdated(UiPrefs),
    Error(String),
}
