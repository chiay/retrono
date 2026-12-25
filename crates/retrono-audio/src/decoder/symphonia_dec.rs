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
    format: AudioFormat,
    duration_secs: f64,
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
        let encoding = if matches!(codec, Codec::Mp3 | Codec::Aac | Codec::Vorbis | Codec::Opus) {
            SampleEncoding::PcmFloat
        } else {
            SampleEncoding::PcmInt
        };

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
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(pkt)) => pkt,
                Ok(None) => return Ok(None),
                Err(SymError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(None);
                }
                Err(err) => return Err(CoreError::Backend(format!("demux error: {err}"))),
            };

            if packet.track_id != self.track_id {
                continue;
            }

            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => buf,
                Err(SymError::DecodeError(_)) => continue,
                Err(err) => return Err(CoreError::Backend(format!("decode error: {err}"))),
            };

            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }

            let mut out = Vec::with_capacity(frames * self.format.channels as usize);
            decoded.copy_to_vec_interleaved::<i32>(&mut out);
            return Ok(Some(DecodedChunk::PcmI32(out)));
        }
    }

    fn seek(&mut self, position_secs: f64) -> CoreResult<()> {
        let clamped = position_secs.clamp(0.0, self.duration_secs.max(0.0));
        let time = Time::try_from_secs_f64(clamped)
            .ok_or_else(|| CoreError::Backend("seek time out of range".into()))?;
        self.reader
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| CoreError::Backend(format!("seek failed: {e}")))?;
        self.decoder.reset();
        Ok(())
    }
}
