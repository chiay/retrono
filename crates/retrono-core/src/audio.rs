use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    Flac,
    Alac,
    Wav,
    Aiff,
    Dsd,
    Mp3,
    Aac,
    Vorbis,
    Opus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFormat {
    pub codec: Codec,
    pub sample_rate: u32,
    pub bit_depth: u8,
    pub channels: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SignalQuality {
    Lossless,
    Enhanced,
    HighQuality,
    LowQuality,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalStage {
    pub name: String,
    pub detail: String,
    pub quality: SignalQuality,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SignalPath {
    pub stages: Vec<SignalStage>,
    pub processing_speed: Option<f32>,
    pub clipping: bool,
}

impl SignalPath {
    pub fn overall_quality(&self) -> SignalQuality {
        self.stages
            .iter()
            .map(|stage| stage.quality)
            .max()
            .unwrap_or(SignalQuality::Lossless)
    }
}
