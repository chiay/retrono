use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SampleEncoding {
    #[default]
    PcmInt,
    PcmFloat,
    Dsd { rate_multiplier: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFormat {
    pub codec: Codec,
    pub encoding: SampleEncoding,
    pub sample_rate: u32,
    pub bit_depth: u8,
    pub channels: u16,
}

impl AudioFormat {
    pub fn is_lossy(&self) -> bool {
        matches!(self.codec, Codec::Mp3 | Codec::Aac | Codec::Vorbis | Codec::Opus)
    }

    pub fn display_badge(&self) -> String {
        let codec = match self.codec {
            Codec::Flac => "FLAC",
            Codec::Alac => "ALAC",
            Codec::Wav => "WAV",
            Codec::Aiff => "AIFF",
            Codec::Dsd => "DSD",
            Codec::Mp3 => "MP3",
            Codec::Aac => "AAC",
            Codec::Vorbis => "OGG",
            Codec::Opus => "OPUS",
        };
        if let SampleEncoding::Dsd { rate_multiplier } = self.encoding {
            return format!("DSD{rate_multiplier}");
        }
        let khz = if self.sample_rate % 1000 == 0 {
            format!("{}", self.sample_rate / 1000)
        } else {
            format!("{:.1}", self.sample_rate as f32 / 1000.0)
        };
        if self.is_lossy() {
            format!("{codec} {khz} kHz")
        } else {
            format!("{codec} {}/{khz}", self.bit_depth)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DsdStrategy {
    Native,
    #[default]
    DoP,
    ConvertToPcm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OutputMode {
    #[default]
    Exclusive,
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub backend: String,
    pub supports_exclusive: bool,
    #[serde(default)]
    pub supports_control_panel: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputConfig {
    pub device_id: Option<String>,
    pub mode: OutputMode,
    pub dsd_strategy: DsdStrategy,
    pub resync_delay_ms: u32,
    #[serde(default)]
    pub asio_buffer_size: Option<u32>,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            device_id: None,
            mode: OutputMode::Exclusive,
            dsd_strategy: DsdStrategy::DoP,
            resync_delay_ms: 0,
            asio_buffer_size: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SignalQuality {
    Lossless,
    Enhanced,
    HighQuality,
    LowQuality,
}

impl SignalQuality {
    pub fn label(self) -> &'static str {
        match self {
            Self::Lossless => "Lossless",
            Self::Enhanced => "Enhanced",
            Self::HighQuality => "High Quality",
            Self::LowQuality => "Low Quality",
        }
    }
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackMeta {
    pub path: PathBuf,
    pub title: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub artwork_path: Option<PathBuf>,
    #[serde(default)]
    pub track_id: Option<i64>,
    #[serde(default)]
    pub lufs: Option<f64>,
    #[serde(default)]
    pub true_peak_db: Option<f64>,
    #[serde(default)]
    pub dynamic_range: Option<f64>,
    #[serde(default)]
    pub waveform: Arc<[u8]>,
    pub format: AudioFormat,
    pub duration_secs: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackState {
    pub playing: bool,
    pub current_track: Option<TrackMeta>,
    pub queue_len: usize,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub volume: f32,
    pub muted: bool,
    #[serde(default)]
    pub volume_leveling_db: Option<f32>,
    #[serde(default)]
    pub crossfade_secs: f32,
    pub output_config: OutputConfig,
    pub active_device: Option<String>,
    pub signal_path: SignalPath,
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            playing: false,
            current_track: None,
            queue_len: 0,
            position_secs: 0.0,
            duration_secs: 0.0,
            volume: 1.0,
            muted: false,
            volume_leveling_db: None,
            crossfade_secs: 0.0,
            output_config: OutputConfig::default(),
            active_device: None,
            signal_path: SignalPath::default(),
        }
    }
}
