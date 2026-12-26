use retrono_core::{AudioFormat, DsdStrategy, SampleEncoding, SignalPath, SignalQuality, SignalStage};

pub fn build_signal_path(
    source: AudioFormat,
    dsd_strategy: DsdStrategy,
    dsp_stages: &[String],
    output_stage: SignalStage,
    processing_speed: Option<f32>,
    clipping: bool,
) -> SignalPath {
    build_signal_path_with_leveling(
        source,
        dsd_strategy,
        dsp_stages,
        None,
        output_stage,
        processing_speed,
        clipping,
    )
}

pub fn build_signal_path_with_leveling(
    source: AudioFormat,
    dsd_strategy: DsdStrategy,
    dsp_stages: &[String],
    leveling_db: Option<f32>,
    output_stage: SignalStage,
    processing_speed: Option<f32>,
    clipping: bool,
) -> SignalPath {
    build_signal_path_full(
        source,
        dsd_strategy,
        dsp_stages,
        leveling_db,
        1.0,
        0.0,
        output_stage,
        processing_speed,
        clipping,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_signal_path_full(
    source: AudioFormat,
    dsd_strategy: DsdStrategy,
    dsp_stages: &[String],
    leveling_db: Option<f32>,
    volume: f32,
    crossfade_secs: f32,
    output_stage: SignalStage,
    processing_speed: Option<f32>,
    clipping: bool,
) -> SignalPath {
    let source_quality = if source.is_lossy() {
        SignalQuality::LowQuality
    } else {
        SignalQuality::Lossless
    };

    let mut stages = vec![SignalStage {
        name: "Source".into(),
        detail: format!("{} · {}ch", source.display_badge(), source.channels),
        quality: source_quality,
    }];

    let is_dsd = matches!(source.encoding, SampleEncoding::Dsd { .. });
    let has_leveling = leveling_db.is_some_and(|g| g.abs() > 0.01);
    let has_dsp = !dsp_stages.is_empty() || has_leveling;
    let is_direct_dsd =
        is_dsd && !has_dsp && matches!(dsd_strategy, DsdStrategy::DoP | DsdStrategy::Native);

    if is_dsd {
        match (dsd_strategy, has_dsp) {
            (DsdStrategy::ConvertToPcm, _) | (_, true) => {
                stages.push(SignalStage {
                    name: "DSD to PCM".into(),
                    detail: "Multistage decimation -> 64-bit Float".into(),
                    quality: SignalQuality::Enhanced,
                });
            }
            (DsdStrategy::DoP, false) => {
                stages.push(SignalStage {
                    name: "DoP v1.1".into(),
                    detail: "DSD encapsulated in 24-bit PCM container".into(),
                    quality: SignalQuality::Lossless,
                });
            }
            (DsdStrategy::Native, false) => {
                stages.push(SignalStage {
                    name: "Native DSD".into(),
                    detail: "Direct 1-bit DSD bitstream".into(),
                    quality: SignalQuality::Lossless,
                });
            }
        }
    } else if has_dsp {
        stages.push(SignalStage {
            name: "Bit-Depth Conversion".into(),
            detail: format!("{}-bit -> 64-bit Float", source.bit_depth),
            quality: SignalQuality::Enhanced,
        });
    } else {
        stages.push(SignalStage {
            name: "Decode".into(),
            detail: if source.is_lossy() {
                "Lossy decode".into()
            } else if source.encoding == SampleEncoding::PcmFloat {
                "Float to Int PCM".into()
            } else {
                "Bit-exact PCM decode".into()
            },
            quality: source_quality,
        });
    }

    for name in dsp_stages {
        stages.push(SignalStage {
            name: name.clone(),
            detail: "64-bit Float DSP".into(),
            quality: SignalQuality::Enhanced,
        });
    }

    if let Some(gain_db) = leveling_db.filter(|g| g.abs() > 0.01) {
        stages.push(SignalStage {
            name: "Volume Leveling".into(),
            detail: format!("{gain_db:+.1} dB"),
            quality: SignalQuality::Enhanced,
        });
    }

    if !is_direct_dsd && crossfade_secs > 0.01 {
        stages.push(SignalStage {
            name: "Crossfade".into(),
            detail: format!("{crossfade_secs:.1} s equal-power"),
            quality: SignalQuality::Enhanced,
        });
    }

    if !is_direct_dsd && volume < 0.9999 {
        let db = 20.0 * volume.max(1e-6).log10();
        stages.push(SignalStage {
            name: "Digital Volume".into(),
            detail: format!("{:.0}% ({db:+.1} dB)", volume.clamp(0.0, 1.0) * 100.0),
            quality: SignalQuality::HighQuality,
        });
    }

    stages.push(output_stage);

    SignalPath {
        stages,
        processing_speed,
        clipping,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrono_core::Codec;

    fn fmt(codec: Codec, encoding: SampleEncoding, rate: u32, bits: u8) -> AudioFormat {
        AudioFormat {
            codec,
            encoding,
            sample_rate: rate,
            bit_depth: bits,
            channels: 2,
        }
    }

    fn out(quality: SignalQuality) -> SignalStage {
        SignalStage {
            name: "Output".into(),
            detail: "Test".into(),
            quality,
        }
    }

    #[test]
    fn four_signal_path_tiers() {
        let flac = fmt(Codec::Flac, SampleEncoding::PcmInt, 96_000, 24);
        assert_eq!(
            build_signal_path(flac, DsdStrategy::DoP, &[], out(SignalQuality::Lossless), None, false)
                .overall_quality(),
            SignalQuality::Lossless
        );
        assert_eq!(
            build_signal_path(
                flac,
                DsdStrategy::DoP,
                &["Parametric EQ".into()],
                out(SignalQuality::Lossless),
                Some(24.0),
                false,
            )
            .overall_quality(),
            SignalQuality::Enhanced
        );
        assert_eq!(
            build_signal_path(flac, DsdStrategy::DoP, &[], out(SignalQuality::HighQuality), None, false)
                .overall_quality(),
            SignalQuality::HighQuality
        );
        let mp3 = fmt(Codec::Mp3, SampleEncoding::PcmFloat, 44_100, 16);
        assert_eq!(
            build_signal_path(mp3, DsdStrategy::DoP, &[], out(SignalQuality::Lossless), None, false)
                .overall_quality(),
            SignalQuality::LowQuality
        );
    }

    #[test]
    fn dsd_with_dsp_inserts_pcm_conversion() {
        let dsd = fmt(Codec::Dsd, SampleEncoding::Dsd { rate_multiplier: 64 }, 2_822_400, 1);
        let path = build_signal_path(
            dsd,
            DsdStrategy::DoP,
            &["Headroom".into()],
            out(SignalQuality::Lossless),
            Some(12.0),
            false,
        );
        assert_eq!(path.overall_quality(), SignalQuality::Enhanced);
        assert!(path.stages.iter().any(|s| s.name == "DSD to PCM"));
    }
}
