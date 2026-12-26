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
        Self::open_media_source(mss, hint, path)
    }

    pub fn open_reader(
        reader: Box<dyn std::io::Read + Send + Sync>,
        hint_ext: Option<&str>,
        mime_type: Option<&str>,
        path_hint: &Path,
    ) -> CoreResult<Self> {
        let source = symphonia::core::io::ReadOnlySource::new(reader);
        let mss = MediaSourceStream::new(Box::new(source), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = hint_ext.filter(|s| !s.is_empty()) {
            hint.with_extension(ext);
        }
        if let Some(mime) = mime_type.filter(|s| !s.is_empty()) {
            hint.mime_type(mime);
        }
        Self::open_media_source(mss, hint, path_hint)
    }

    fn open_media_source(
        mss: MediaSourceStream<'static>,
        hint: Hint,
        path: &Path,
    ) -> CoreResult<Self> {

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
        let mut buf = DecodedChunk::PcmI32(Vec::new());
        if self.next_chunk_into(&mut buf)? {
            Ok(Some(buf))
        } else {
            Ok(None)
        }
    }

    fn next_chunk_into(&mut self, buf: &mut DecodedChunk) -> CoreResult<bool> {
        let mut recoverable_errors = 0u32;
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(pkt)) => pkt,
                Ok(None) => return Ok(false),
                Err(SymError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(false);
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
                Ok(b) => {
                    recoverable_errors = 0;
                    b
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
                if !matches!(buf, DecodedChunk::PcmF64(_)) {
                    *buf = DecodedChunk::PcmF64(Vec::with_capacity(frames * ch));
                }
                let DecodedChunk::PcmF64(out) = buf else {
                    unreachable!();
                };
                out.clear();
                decoded.copy_to_vec_interleaved::<f64>(out);
                if drop > 0 {
                    self.skip_frames -= drop as u64;
                    out.drain(..(drop * ch).min(out.len()));
                }
                return Ok(true);
            }

            if !matches!(buf, DecodedChunk::PcmI32(_)) {
                *buf = DecodedChunk::PcmI32(Vec::with_capacity(frames * ch));
            }
            let DecodedChunk::PcmI32(out) = buf else {
                unreachable!();
            };
            out.clear();
            decoded.copy_to_vec_interleaved::<i32>(out);
            if drop > 0 {
                self.skip_frames -= drop as u64;
                out.drain(..(drop * ch).min(out.len()));
            }
            return Ok(true);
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
        let raw_skip = if let Some(tb_hz) = self.time_base_hz {
            if (tb_hz - self.format.sample_rate as f64).abs() < 1.0 {
                delta_ticks
            } else {
                (delta_ticks as f64 * self.format.sample_rate as f64 / tb_hz).round() as u64
            }
        } else {
            delta_ticks
        };
        self.skip_frames = raw_skip.min((self.format.sample_rate as u64 * 10).max(1));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::SymphoniaDecoder;
    use retrono_core::{AudioDecoder, DecodedChunk};
    use std::io::Cursor;
    use std::path::Path;

    fn make_pcm16_wav(frames: usize, sample_rate: u32) -> Vec<u8> {
        let channels: u16 = 2;
        let bits: u16 = 16;
        let byte_rate = sample_rate * channels as u32 * (bits as u32 / 8);
        let block_align = channels * (bits / 8);
        let data_len = (frames * block_align as usize) as u32;
        let mut buf = Vec::with_capacity(44 + data_len as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_len).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        buf.extend_from_slice(&block_align.to_le_bytes());
        buf.extend_from_slice(&bits.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let s = ((i as f32 * 0.1).sin() * 12000.0) as i16;
            buf.extend_from_slice(&s.to_le_bytes());
            buf.extend_from_slice(&(-s).to_le_bytes());
        }
        buf
    }

    #[test]
    fn open_reader_decodes_non_seekable_wav_stream() {
        let wav = make_pcm16_wav(1024, 44_100);
        let mut dec = SymphoniaDecoder::open_reader(
            Box::new(Cursor::new(wav)),
            Some("wav"),
            Some("audio/wav"),
            Path::new("radio://test"),
        )
        .expect("open_reader should probe WAV stream");
        assert_eq!(dec.format().sample_rate, 44_100);
        assert_eq!(dec.format().channels, 2);
        let mut decoded_samples = 0usize;
        while let Some(chunk) = dec.next_chunk().expect("decode chunk") {
            match chunk {
                DecodedChunk::PcmI32(v) => decoded_samples += v.len(),
                DecodedChunk::PcmF64(v) => decoded_samples += v.len(),
                DecodedChunk::DsdBytes { .. } => {}
            }
        }
        assert_eq!(decoded_samples, 2048);
    }
}
