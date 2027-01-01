use retrono_core::{CoreError, CoreResult, MetadataProvider};
use rusty_chromaprint::{Configuration, FingerprintCompressor, Fingerprinter};
use std::fs::File;
use std::path::Path;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

pub struct AcoustIdProvider {
    client: reqwest::Client,
}

impl AcoustIdProvider {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    pub async fn lookup(
        &self,
        api_key: &str,
        duration_secs: u32,
        fingerprint: &str,
        offline_mode: bool,
    ) -> Option<String> {
        if offline_mode || api_key.trim().is_empty() || fingerprint.is_empty() {
            return None;
        }
        let resp = self
            .client
            .get("https://api.acoustid.org/v2/lookup")
            .query(&[
                ("client", api_key),
                ("meta", "recordings+releasegroups"),
                ("duration", &duration_secs.to_string()),
                ("fingerprint", fingerprint),
            ])
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        crate::read_response_text_limited(resp, crate::MAX_METADATA_BODY_BYTES)
            .await
            .ok()
    }
}

/// Computes a pure-Rust Chromaprint acoustic fingerprint for up to 120 seconds of audio.
pub fn fingerprint_audio_file(path: &Path) -> CoreResult<(u32, String)> {
    let file = File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut reader = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| CoreError::Unsupported(format!("chromaprint probe: {e}")))?;
    let track = reader
        .default_track(TrackType::Audio)
        .ok_or_else(|| CoreError::Unsupported("no audio track for fingerprint".into()))?;
    let track_id = track.id;
    let audio_params = match track.codec_params.as_ref() {
        Some(CodecParameters::Audio(p)) => p.clone(),
        _ => return Err(CoreError::Unsupported("missing audio codec parameters".into())),
    };
    let sample_rate = audio_params.sample_rate.unwrap_or(44_100);
    let channels = audio_params
        .channels
        .as_ref()
        .map(|c| c.count() as u32)
        .unwrap_or(2)
        .max(1);

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
        .map_err(|e| CoreError::Unsupported(format!("chromaprint decoder: {e}")))?;

    let cfg = Configuration::preset_test2();
    let mut fp = Fingerprinter::new(&cfg);
    fp.start(sample_rate, channels)
        .map_err(|e| CoreError::Backend(format!("chromaprint start: {e:?}")))?;

    let max_samples = sample_rate as usize * channels as usize * 120;
    let mut consumed = 0usize;
    let mut pcm_i16 = Vec::<i16>::new();

    while consumed < max_samples {
        let packet = match reader.next_packet() {
            Ok(Some(p)) => p,
            _ => break,
        };
        if packet.track_id != track_id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else {
            continue;
        };
        pcm_i16.clear();
        decoded.copy_to_vec_interleaved::<i16>(&mut pcm_i16);
        fp.consume(&pcm_i16);
        consumed += pcm_i16.len();
    }

    fp.finish();
    let raw = fp.fingerprint();
    let compressed = FingerprintCompressor::from(&cfg).compress(raw);
    let duration = (consumed / (sample_rate as usize * channels as usize)) as u32;
    Ok((duration, hex_encode(&compressed)))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xF) as usize] as char);
    }
    out
}

impl MetadataProvider for AcoustIdProvider {
    fn id(&self) -> &'static str {
        "acoustid"
    }
}
