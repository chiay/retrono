pub mod audio;
pub mod events;
pub mod nav;
pub mod traits;

pub use audio::{AudioFormat, Codec, SignalPath, SignalQuality, SignalStage};
pub use events::{CoreCommand, CoreEvent};
pub use nav::{Route, ThemeMode};
pub use traits::{
    AudioDecoder, CoreError, CoreResult, DspStage, LibraryStore, MetadataProvider,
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
        let empty = SignalPath::default();
        assert_eq!(empty.overall_quality(), SignalQuality::Lossless);

        let lossless = SignalPath {
            stages: vec![stage(SignalQuality::Lossless)],
            ..Default::default()
        };
        assert_eq!(lossless.overall_quality(), SignalQuality::Lossless);

        let enhanced = SignalPath {
            stages: vec![
                stage(SignalQuality::Lossless),
                stage(SignalQuality::Enhanced),
            ],
            ..Default::default()
        };
        assert_eq!(enhanced.overall_quality(), SignalQuality::Enhanced);

        let high = SignalPath {
            stages: vec![
                stage(SignalQuality::Enhanced),
                stage(SignalQuality::HighQuality),
            ],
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
}
