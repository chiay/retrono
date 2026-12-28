pub mod analysis;
pub mod audio;
pub mod dsp;
pub mod events;
pub mod library;
pub mod metadata;
pub mod nav;
pub mod network;
pub mod settings;
pub mod traits;

pub use analysis::{
    ACOUSTIC_DIMS, HistoryEntry, ListenLaterItem, PlayAction, PlayActionPrefs, PlaylistSummary,
    Profile, QueueEntry, QueueSnapshot, RepeatMode, TrackAnalysis, UserStateSnapshot,
    VolumeLevelingConfig, VolumeLevelingMode, WAVEFORM_BINS,
};

pub use audio::{
    AudioFormat, Codec, DeviceInfo, DsdStrategy, OutputConfig, OutputMode, PlaybackState,
    SampleEncoding, SignalPath, SignalQuality, SignalStage, TrackMeta,
};
pub use dsp::{
    ConvolutionConfig, CrossfeedConfig, CrossfeedPreset, DspConfig, DspPreset, DspStageKind,
    HeadroomConfig, OpraEqConfig, OpraProfile, ParametricEqConfig, PeQBand, PeQChannel,
    PeQFilterType, ProceduralEqConfig, ProceduralNode, SpeakerSetupConfig, SrcConfig, SrcMode,
    SrcPhase, SrcSteepness,
};
pub use events::{CoreCommand, CoreEvent};
pub use library::{
    AlbumDetail, AlbumSummary, AlbumVersionInfo, ArtistDetail, ArtistSummary, FolderEntry,
    GenreSummary, LibrarySnapshot, LibraryStats, ScannedFile, SearchResults, StorageRoot, TrackRow,
};
pub use metadata::{
    AlbumWorkGroup, ArtistCreditAppearance, Bookmark, ComposerSummary, CreditEntry, DailyMix,
    FocusCriterion, FocusFacet, FocusFacetsSummary, FocusLogic, FocusQuery, FocusResult,
    GraphStateSnapshot, LyricLine, MetadataSettings, NowPlayingEnrichment, PerformanceSummary,
    RadioStation, SmartPlaylistSummary, TagSummary, TrackLyrics, WorkDetail, WorkSummary,
};
pub use nav::{Route, ThemeMode, UiPrefs};
pub use network::{
    EndpointCapabilities, EndpointKind, NetworkEndpoint, NetworkSettings, ServerStatus,
    ZoneSummary, ZonesSnapshot,
};
pub use settings::{
    AlbumIdentificationCandidate, BackupInfo, KeyBinding, LibraryCleanupReport, ShortcutAction,
    ShortcutBinding, TrackTagEdit, default_shortcuts,
};
pub use traits::{
    AudioDecoder, CoreError, CoreResult, DecodedChunk, DspStage, LibraryStore, MetadataProvider,
    NetworkTransport, OutputBackend,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(quality: SignalQuality) -> SignalStage {
        SignalStage {
            name: "Stage".into(),
            detail: String::new(),
            quality,
        }
    }

    #[test]
    fn signal_path_overall_quality_uses_lowest_tier() {
        assert_eq!(SignalPath::default().overall_quality(), SignalQuality::Lossless);

        let lossless = SignalPath {
            stages: vec![stage(SignalQuality::Lossless)],
            ..Default::default()
        };
        assert_eq!(lossless.overall_quality(), SignalQuality::Lossless);

        let enhanced = SignalPath {
            stages: vec![stage(SignalQuality::Lossless), stage(SignalQuality::Enhanced)],
            ..Default::default()
        };
        assert_eq!(enhanced.overall_quality(), SignalQuality::Enhanced);

        let high = SignalPath {
            stages: vec![stage(SignalQuality::Enhanced), stage(SignalQuality::HighQuality)],
            ..Default::default()
        };
        assert_eq!(high.overall_quality(), SignalQuality::HighQuality);

        let low = SignalPath {
            stages: vec![
                stage(SignalQuality::HighQuality),
                stage(SignalQuality::LowQuality),
                stage(SignalQuality::Lossless),
            ],
            ..Default::default()
        };
        assert_eq!(low.overall_quality(), SignalQuality::LowQuality);
    }

    #[test]
    fn format_display_badge_matches_audiophile_conventions() {
        let flac = AudioFormat {
            codec: Codec::Flac,
            encoding: SampleEncoding::PcmInt,
            sample_rate: 96_000,
            bit_depth: 24,
            channels: 2,
        };
        assert_eq!(flac.display_badge(), "FLAC 24/96");
        assert!(!flac.is_lossy());

        let dsd = AudioFormat {
            codec: Codec::Dsd,
            encoding: SampleEncoding::Dsd { rate_multiplier: 128 },
            sample_rate: 5_644_800,
            bit_depth: 1,
            channels: 2,
        };
        assert_eq!(dsd.display_badge(), "DSD128");
        assert!(!dsd.is_lossy());

        let mp3 = AudioFormat {
            codec: Codec::Mp3,
            encoding: SampleEncoding::PcmFloat,
            sample_rate: 44_100,
            bit_depth: 16,
            channels: 2,
        };
        assert_eq!(mp3.display_badge(), "MP3 44.1 kHz");
        assert!(mp3.is_lossy());
    }
}
