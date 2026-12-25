use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DspStageKind {
    Headroom,
    SampleRateConversion,
    ParametricEq,
    OpraEq,
    Convolution,
    SpeakerSetup,
    Crossfeed,
    ProceduralEq,
}

impl DspStageKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Headroom => "Headroom Management",
            Self::SampleRateConversion => "Sample Rate Conversion",
            Self::ParametricEq => "Parametric EQ",
            Self::OpraEq => "OPRA Headphone EQ",
            Self::Convolution => "Convolution",
            Self::SpeakerSetup => "Speaker Setup",
            Self::Crossfeed => "Crossfeed",
            Self::ProceduralEq => "Procedural EQ",
        }
    }

    pub fn default_order() -> Vec<Self> {
        vec![
            Self::Headroom,
            Self::SampleRateConversion,
            Self::ParametricEq,
            Self::OpraEq,
            Self::Convolution,
            Self::SpeakerSetup,
            Self::Crossfeed,
            Self::ProceduralEq,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeadroomConfig {
    pub enabled: bool,
    pub gain_db: f64,
    pub clipping_indicator: bool,
}

impl Default for HeadroomConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            gain_db: -3.0,
            clipping_indicator: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SrcMode {
    #[default]
    Disabled,
    MaxPcmRate,
    MaxPcmRatePowerOf2,
    Custom(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SrcPhase {
    #[default]
    Linear,
    Minimum,
}

impl SrcPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear Phase",
            Self::Minimum => "Minimum Phase",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SrcSteepness {
    Smooth,
    #[default]
    Precise,
    Steep,
}

impl SrcSteepness {
    pub fn label(self) -> &'static str {
        match self {
            Self::Smooth => "Smooth",
            Self::Precise => "Precise",
            Self::Steep => "Steep",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SrcConfig {
    pub enabled: bool,
    pub mode: SrcMode,
    pub filter_phase: SrcPhase,
    pub filter_steepness: SrcSteepness,
    pub dsd_to_pcm_rate: u32,
    pub sdm_output_dsd: Option<u16>,
}

impl Default for SrcConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: SrcMode::Disabled,
            filter_phase: SrcPhase::Linear,
            filter_steepness: SrcSteepness::Precise,
            dsd_to_pcm_rate: 176_400,
            sdm_output_dsd: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PeQFilterType {
    #[default]
    Bell,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    BandPass,
    Notch,
    AllPass,
}

impl PeQFilterType {
    pub const ALL: &'static [Self] = &[
        Self::Bell,
        Self::LowShelf,
        Self::HighShelf,
        Self::LowPass,
        Self::HighPass,
        Self::BandPass,
        Self::Notch,
        Self::AllPass,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bell => "Bell",
            Self::LowShelf => "Low Shelf",
            Self::HighShelf => "High Shelf",
            Self::LowPass => "Low Pass",
            Self::HighPass => "High Pass",
            Self::BandPass => "Band Pass",
            Self::Notch => "Notch",
            Self::AllPass => "All-Pass",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PeQChannel {
    #[default]
    Both,
    Left,
    Right,
}

impl PeQChannel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Both => "Both",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeQBand {
    pub enabled: bool,
    pub filter_type: PeQFilterType,
    pub freq_hz: f64,
    pub gain_db: f64,
    pub q: f64,
    pub channel: PeQChannel,
}

impl Default for PeQBand {
    fn default() -> Self {
        Self {
            enabled: true,
            filter_type: PeQFilterType::Bell,
            freq_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            channel: PeQChannel::Both,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParametricEqConfig {
    pub enabled: bool,
    pub ab_slot_b: bool,
    pub bands_a: Vec<PeQBand>,
    pub bands_b: Vec<PeQBand>,
}

impl Default for ParametricEqConfig {
    fn default() -> Self {
        let starter = || {
            vec![
                PeQBand {
                    enabled: true,
                    filter_type: PeQFilterType::LowShelf,
                    freq_hz: 100.0,
                    gain_db: 0.0,
                    q: 0.71,
                    channel: PeQChannel::Both,
                },
                PeQBand {
                    enabled: true,
                    filter_type: PeQFilterType::Bell,
                    freq_hz: 1000.0,
                    gain_db: 0.0,
                    q: 1.0,
                    channel: PeQChannel::Both,
                },
                PeQBand {
                    enabled: true,
                    filter_type: PeQFilterType::HighShelf,
                    freq_hz: 8000.0,
                    gain_db: 0.0,
                    q: 0.71,
                    channel: PeQChannel::Both,
                },
            ]
        };
        Self {
            enabled: false,
            ab_slot_b: false,
            bands_a: starter(),
            bands_b: starter(),
        }
    }
}

impl ParametricEqConfig {
    pub fn active_bands(&self) -> &[PeQBand] {
        if self.ab_slot_b {
            &self.bands_b
        } else {
            &self.bands_a
        }
    }

    pub fn active_bands_mut(&mut self) -> &mut Vec<PeQBand> {
        if self.ab_slot_b {
            &mut self.bands_b
        } else {
            &mut self.bands_a
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpraProfile {
    pub id: String,
    pub vendor: String,
    pub product: String,
    pub author: String,
    pub details: String,
    pub gain_db: f64,
    pub bands: Vec<PeQBand>,
}

impl OpraProfile {
    pub fn display_name(&self) -> String {
        if self.vendor.is_empty() {
            self.product.clone()
        } else {
            format!("{} {}", self.vendor, self.product)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OpraEqConfig {
    pub enabled: bool,
    pub selected_profile_id: Option<String>,
    pub profile_name: Option<String>,
    pub gain_db: f64,
    pub bands: Vec<PeQBand>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvolutionConfig {
    pub enabled: bool,
    pub ir_path: Option<PathBuf>,
    pub gain_db: f64,
    pub true_stereo: bool,
}

impl Default for ConvolutionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ir_path: None,
            gain_db: 0.0,
            true_stereo: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeakerSetupConfig {
    pub enabled: bool,
    pub left_delay_ms: f64,
    pub right_delay_ms: f64,
    pub left_gain_db: f64,
    pub right_gain_db: f64,
    pub invert_left: bool,
    pub invert_right: bool,
    pub swap_lr: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CrossfeedPreset {
    #[default]
    Bs2b,
    ChuMoy,
    JanMeier,
    Custom,
}

impl CrossfeedPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bs2b => "BS2B",
            Self::ChuMoy => "Chu Moy",
            Self::JanMeier => "Jan Meier",
            Self::Custom => "Custom",
        }
    }

    pub fn params(self) -> (f64, f64) {
        match self {
            Self::Bs2b => (700.0, 4.5),
            Self::ChuMoy => (700.0, 6.0),
            Self::JanMeier => (650.0, 9.5),
            Self::Custom => (700.0, 4.5),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossfeedConfig {
    pub enabled: bool,
    pub preset: CrossfeedPreset,
    pub cutoff_hz: f64,
    pub feed_db: f64,
}

impl Default for CrossfeedConfig {
    fn default() -> Self {
        let (cutoff_hz, feed_db) = CrossfeedPreset::Bs2b.params();
        Self {
            enabled: false,
            preset: CrossfeedPreset::Bs2b,
            cutoff_hz,
            feed_db,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ProceduralNode {
    Gain {
        db: f64,
        channel: PeQChannel,
    },
    Mute {
        channel: PeQChannel,
    },
    Delay {
        ms: f64,
        channel: PeQChannel,
    },
    InvertPhase {
        channel: PeQChannel,
    },
    ParametricEq(PeQBand),
    Crossover {
        freq_hz: f64,
        is_highpass: bool,
        order: u8,
        channel: PeQChannel,
    },
    Mix {
        left_to_left: f64,
        right_to_left: f64,
        left_to_right: f64,
        right_to_right: f64,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProceduralEqConfig {
    pub enabled: bool,
    pub nodes: Vec<ProceduralNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DspConfig {
    pub enabled: bool,
    pub stage_order: Vec<DspStageKind>,
    pub headroom: HeadroomConfig,
    pub src: SrcConfig,
    pub parametric_eq: ParametricEqConfig,
    pub opra_eq: OpraEqConfig,
    pub convolution: ConvolutionConfig,
    pub speaker_setup: SpeakerSetupConfig,
    pub crossfeed: CrossfeedConfig,
    pub procedural_eq: ProceduralEqConfig,
    pub dither_enabled: bool,
}

impl Default for DspConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            stage_order: DspStageKind::default_order(),
            headroom: HeadroomConfig::default(),
            src: SrcConfig::default(),
            parametric_eq: ParametricEqConfig::default(),
            opra_eq: OpraEqConfig::default(),
            convolution: ConvolutionConfig::default(),
            speaker_setup: SpeakerSetupConfig::default(),
            crossfeed: CrossfeedConfig::default(),
            procedural_eq: ProceduralEqConfig::default(),
            dither_enabled: true,
        }
    }
}

impl DspConfig {
    pub fn is_stage_active(&self, kind: DspStageKind) -> bool {
        if !self.enabled {
            return false;
        }
        match kind {
            DspStageKind::Headroom => self.headroom.enabled,
            DspStageKind::SampleRateConversion => {
                self.src.enabled && self.src.mode != SrcMode::Disabled
            }
            DspStageKind::ParametricEq => {
                self.parametric_eq.enabled
                    && self.parametric_eq.active_bands().iter().any(|b| b.enabled)
            }
            DspStageKind::OpraEq => {
                self.opra_eq.enabled && !self.opra_eq.bands.is_empty()
            }
            DspStageKind::Convolution => {
                self.convolution.enabled && self.convolution.ir_path.is_some()
            }
            DspStageKind::SpeakerSetup => self.speaker_setup.enabled,
            DspStageKind::Crossfeed => self.crossfeed.enabled,
            DspStageKind::ProceduralEq => {
                self.procedural_eq.enabled && !self.procedural_eq.nodes.is_empty()
            }
        }
    }

    pub fn is_effectively_active(&self) -> bool {
        if !self.enabled {
            return false;
        }
        self.stage_order.iter().any(|&k| self.is_stage_active(k))
    }

    pub fn active_stage_names(&self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        self.stage_order
            .iter()
            .copied()
            .filter(|&k| self.is_stage_active(k))
            .map(|k| match k {
                DspStageKind::Headroom => {
                    format!("Headroom ({:+.1} dB)", self.headroom.gain_db)
                }
                DspStageKind::OpraEq => match self.opra_eq.profile_name.as_deref() {
                    Some(name) => format!("OPRA EQ ({name})"),
                    None => "OPRA Headphone EQ".into(),
                },
                other => other.label().into(),
            })
            .collect()
    }

    pub fn target_sample_rate(&self, input_rate: u32, max_device_rate: u32) -> u32 {
        if !self.enabled || !self.src.enabled {
            return input_rate;
        }
        let max_rate = max_device_rate.max(44_100);
        match self.src.mode {
            SrcMode::Disabled => input_rate,
            SrcMode::MaxPcmRate => max_rate,
            SrcMode::MaxPcmRatePowerOf2 => {
                let mut r = input_rate;
                while r.saturating_mul(2) <= max_rate {
                    r *= 2;
                }
                r
            }
            SrcMode::Custom(rate) => rate.clamp(44_100, 768_000),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DspPreset {
    pub id: String,
    pub name: String,
    pub config: DspConfig,
}
