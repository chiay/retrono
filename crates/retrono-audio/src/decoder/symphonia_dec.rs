use retrono_core::{
    AudioDecoder, AudioFormat, Codec, CoreError, CoreResult, DecodedChunk, SampleEncoding,
};
use std::fs::File;
use std::path::Path;
use symphonia::core::codecs::audio::{
    AudioDecoder as SymphoniaAudioDecoder, AudioDecoderOptions, well_known,
};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::Time;

pub struct SymphoniaDecoder {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn SymphoniaAudioDecoder>,
    track_id: u32,
    time_base_hz: Option<f64>,
    has_explicit_channels: bool,
    skip_frames: u64,
    format: AudioFormat,
    duration_secs: f64,
}

fn is_float_pcm_codec(id: symphonia::core::codecs::audio::AudioCodecId) -> bool {
    matches!(
        id,
        well_known::CODEC_ID_PCM_F32LE
            | well_known::CODEC_ID_PCM_F32LE_PLANAR
            | well_known::CODEC_ID_PCM_F32BE
            | well_known::CODEC_ID_PCM_F32BE_PLANAR
            | well_known::CODEC_ID_PCM_F64LE
            | well_known::CODEC_ID_PCM_F64LE_PLANAR
            | well_known::CODEC_ID_PCM_F64BE
            | well_known::CODEC_ID_PCM_F64BE_PLANAR
    )
}

impl SymphoniaDecoder {
    pub fn open(path: &Path) -> CoreResult<Self> {
        let file = File::open(path)?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let reader = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| CoreError::Unsupported(format!("probe failed: {e}")))?;

        let track = reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| CoreError::Unsupported("no audio track found".into()))?;
        let track_id = track.id;
        let audio_params = match track.codec_params.as_ref() {
            Some(CodecParameters::Audio(p)) => p.clone(),
            _ => return Err(CoreError::Unsupported("missing audio codec parameters".into())),
        };

        let sample_rate = audio_params
            .sample_rate
            .ok_or_else(|| CoreError::Unsupported("unknown sample rate".into()))?;
        let has_explicit_channels = audio_params.channels.is_some();
        let channels = audio_params
            .channels
            .as_ref()
            .map(|c| c.count() as u16)
            .unwrap_or(2);
        let bit_depth = audio_params
            .bits_per_sample
            .or(audio_params.bits_per_coded_sample)
            .unwrap_or(16) as u8;

        let codec = map_codec(audio_params.codec, path);
        let encoding = if is_float_pcm_codec(audio_params.codec)
            || matches!(codec, Codec::Mp3 | Codec::Aac | Codec::Vorbis | Codec::Opus)
        {
            SampleEncoding::PcmFloat
        } else {
            SampleEncoding::PcmInt
        };
        let time_base_hz = track.time_base.and_then(|tb| {
            let num = tb.numer.get() as f64;
            let den = tb.denom.get() as f64;
            if num > 0.0 && den > 0.0 {
                Some(den / num)
            } else {
                None
            }
        });

        let duration_secs = match (track.num_frames, track.duration, track.time_base) {
            (Some(frames), _, _) if sample_rate > 0 => frames as f64 / sample_rate as f64,
            (_, Some(dur), Some(tb)) => tb.calc_duration(dur).map(|t| t.as_secs_f64()).unwrap_or(0.0),
            _ => 0.0,
        };

        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
            .map_err(|e| {
                #[cfg(not(feature = "aac"))]
                if audio_params.codec == well_known::CODEC_ID_AAC {
                    return CoreError::Unsupported(
                        "AAC decoding is disabled in royalty-free default builds; rebuild with --features aac".into(),
                    );
                }
                CoreError::Unsupported(format!("decoder init failed: {e}"))
            })?;

        Ok(Self {
            reader,
            decoder,
            track_id,
            time_base_hz,
            has_explicit_channels,
            skip_frames: 0,
            format: AudioFormat {
                codec,
                encoding,
                sample_rate,
                bit_depth,
                channels,
            },
            duration_secs,
        })
    }

    fn reinit_decoder(&mut self) -> CoreResult<()> {
        let track = self
            .reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| CoreError::Unsupported("no audio track after reset".into()))?;
        self.track_id = track.id;
        let audio_params = match track.codec_params.as_ref() {
            Some(CodecParameters::Audio(p)) => p.clone(),
            _ => return Err(CoreError::Unsupported("missing audio params after reset".into())),
        };
        if let Some(sr) = audio_params.sample_rate {
            self.format.sample_rate = sr;
        }
        if let Some(ref ch) = audio_params.channels {
            self.format.channels = ch.count() as u16;
            self.has_explicit_channels = true;
        }
        self.decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
            .map_err(|e| CoreError::Backend(format!("decoder reset failed: {e}")))?;
        Ok(())
    }
}

fn map_codec(id: symphonia::core::codecs::audio::AudioCodecId, path: &Path) -> Codec {
    match id {
        well_known::CODEC_ID_FLAC => Codec::Flac,
        well_known::CODEC_ID_ALAC => Codec::Alac,
        well_known::CODEC_ID_MP3 => Codec::Mp3,
        well_known::CODEC_ID_AAC => Codec::Aac,
        well_known::CODEC_ID_VORBIS => Codec::Vorbis,
        _ => {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            match ext.as_str() {
                "aiff" | "aif" => Codec::Aiff,
                "opus" => Codec::Opus,
                _ => Codec::Wav,
            }
        }
    }
}

impl AudioDecoder for SymphoniaDecoder {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn duration_secs(&self) -> f64 {
        self.duration_secs
    }

    fn next_chunk(&mut self) -> CoreResult<Option<DecodedChunk>> {
        let mut recoverable_errors = 0u32;
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(pkt)) => pkt,
                Ok(None) => return Ok(None),
                Err(SymError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(None);
                }
                Err(SymError::ResetRequired) => {
                    self.reinit_decoder()?;
                    continue;
                }
                Err(err) => return Err(CoreError::Backend(format!("demux error: {err}"))),
            };

            if packet.track_id != self.track_id {
                continue;
            }

            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => {
                    recoverable_errors = 0;
                    buf
                }
                Err(SymError::ResetRequired) => {
                    self.reinit_decoder()?;
                    continue;
                }
                Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => {
                    recoverable_errors += 1;
                    if recoverable_errors >= 32 {
                        return Err(CoreError::Backend("too many consecutive decode errors".into()));
                    }
                    continue;
                }
                Err(err) => return Err(CoreError::Backend(format!("decode error: {err}"))),
            };

            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }

            let actual_ch = decoded.spec().channels().count();
            if actual_ch > 0 && (!self.has_explicit_channels || self.format.channels as usize != actual_ch) {
                self.format.channels = actual_ch as u16;
                self.has_explicit_channels = true;
            }
            let ch = self.format.channels.max(1) as usize;

            let drop = (self.skip_frames as usize).min(frames);
            if drop == frames {
                self.skip_frames -= drop as u64;
                continue;
            }

            if self.format.encoding == SampleEncoding::PcmFloat {
                let mut out = Vec::with_capacity(frames * ch);
                decoded.copy_to_vec_interleaved::<f64>(&mut out);
                if drop > 0 {
                    self.skip_frames -= drop as u64;
                    out.drain(..(drop * ch).min(out.len()));
                }
                return Ok(Some(DecodedChunk::PcmF64(out)));
            }

            let mut out = Vec::with_capacity(frames * ch);
            decoded.copy_to_vec_interleaved::<i32>(&mut out);
            if drop > 0 {
                self.skip_frames -= drop as u64;
                out.drain(..(drop * ch).min(out.len()));
            }
            return Ok(Some(DecodedChunk::PcmI32(out)));
        }
    }

    fn seek(&mut self, position_secs: f64) -> CoreResult<()> {
        let clamped = if self.duration_secs > 0.0 {
            position_secs.clamp(0.0, self.duration_secs)
        } else {
            position_secs.max(0.0)
        };
        let time = Time::try_from_secs_f64(clamped)
            .ok_or_else(|| CoreError::Backend("seek time out of range".into()))?;
        let seeked = self
            .reader
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| CoreError::Backend(format!("seek failed: {e}")))?;
        self.decoder.reset();
        let req_ts = seeked.required_ts.get().max(0) as u64;
        let act_ts = seeked.actual_ts.get().max(0) as u64;
        let delta_ticks = req_ts.saturating_sub(act_ts);
        self.skip_frames = if let Some(tb_hz) = self.time_base_hz {
            if (tb_hz - self.format.sample_rate as f64).abs() < 1.0 {
                delta_ticks
            } else {
                (delta_ticks as f64 * self.format.sample_rate as f64 / tb_hz).round() as u64
            }
        } else {
            delta_ticks
        };
        Ok(())
    }
}
