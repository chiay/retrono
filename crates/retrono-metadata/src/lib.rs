pub mod acoustid;
pub mod coverart;
pub mod external;
pub mod lrclib;
pub mod musicbrainz;
pub mod radio_browser;
pub mod wikipedia;

use acoustid::AcoustIdProvider;
use coverart::CoverArtProvider;
use lrclib::LrclibProvider;
use musicbrainz::MusicBrainzProvider;
use radio_browser::RadioBrowserProvider;
use retrono_core::{MetadataSettings, NowPlayingEnrichment, RadioStation};
use retrono_db::SqliteStore;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use wikipedia::WikipediaProvider;

pub(crate) const MAX_METADATA_BODY_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_RADIO_BROWSER_BODY_BYTES: usize = 4 * 1024 * 1024;

/// RFC 3986 path-segment percent-encoding (unreserved: `A-Z`, `a-z`, `0-9`, `-`, `.`, `_`, `~`).
pub fn percent_encode_path_segment(segment: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(segment.len());
    for &b in segment.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// Reads an HTTP response body as UTF-8 text while enforcing a strict byte cap.
/// Checks `content_length()` upfront and streams chunks so oversized or chunked
/// responses cannot exhaust memory.
pub async fn read_response_text_limited(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            return Err(format!(
                "response content-length {len} exceeds limit of {max_bytes} bytes"
            ));
        }
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("response stream error: {e}"))?
    {
        if chunk.len() > max_bytes.saturating_sub(buf.len()) {
            return Err(format!("response body exceeds limit of {max_bytes} bytes"));
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|e| format!("response body is not valid UTF-8: {e}"))
}

#[derive(Clone)]
pub struct Enricher {
    db: SqliteStore,
    settings: Arc<RwLock<MetadataSettings>>,
    musicbrainz: Arc<MusicBrainzProvider>,
    _cover_art: Arc<CoverArtProvider>,
    wikipedia: Arc<WikipediaProvider>,
    lrclib: Arc<LrclibProvider>,
    radio: Arc<RadioBrowserProvider>,
    _acoustid: Arc<AcoustIdProvider>,
}

impl Default for Enricher {
    fn default() -> Self {
        Self::new()
    }
}

impl Enricher {
    pub fn new() -> Self {
        Self::with_db(
            SqliteStore::open_in_memory().expect("enricher fallback db"),
            MetadataSettings::default(),
        )
    }

    pub fn with_db(db: SqliteStore, settings: MetadataSettings) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!(
                "retrono/",
                env!("CARGO_PKG_VERSION"),
                " (+https://github.com/chiay/retrono)"
            ))
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Self {
            musicbrainz: Arc::new(MusicBrainzProvider::new(db.clone(), client.clone())),
            _cover_art: Arc::new(CoverArtProvider::new(db.clone(), client.clone())),
            wikipedia: Arc::new(WikipediaProvider::new(db.clone(), client.clone())),
            lrclib: Arc::new(LrclibProvider::new(db.clone(), client.clone())),
            radio: Arc::new(RadioBrowserProvider::new(db.clone(), client.clone())),
            _acoustid: Arc::new(AcoustIdProvider::new(client)),
            db,
            settings: Arc::new(RwLock::new(settings)),
        }
    }

    pub fn set_settings(&self, next: MetadataSettings) {
        *self.settings.write().unwrap() = next;
    }

    pub fn settings(&self) -> MetadataSettings {
        self.settings.read().unwrap().clone()
    }

    pub async fn enrich_track(
        &self,
        track_id: Option<i64>,
        artist_id: Option<i64>,
        track_path: PathBuf,
        artist: &str,
        title: &str,
        duration_secs: f64,
    ) -> NowPlayingEnrichment {
        let s = self.settings();
        let offline = s.offline_mode;

        let lyrics = if s.lrclib {
            self.lrclib
                .fetch_lyrics(track_id, artist, title, duration_secs, offline)
                .await
        } else {
            None
        };

        let artist_bio = if s.wikipedia {
            let stored = artist_id.and_then(|aid| self.db.get_person_bio(aid).ok().flatten());
            match stored {
                Some(b) => Some(b),
                None => {
                    let fetched = self.wikipedia.fetch_bio(artist, offline).await;
                    if let (Some(aid), Some(bio)) = (artist_id, fetched.as_ref()) {
                        let _ = self.db.save_person_bio(aid, bio.clone());
                    }
                    fetched
                }
            }
        } else {
            None
        };

        let credits = if s.musicbrainz {
            self.musicbrainz
                .fetch_recording_credits(artist, title, offline)
                .await
        } else {
            Vec::new()
        };

        NowPlayingEnrichment {
            track_path,
            lyrics,
            artist_bio,
            credits,
        }
    }

    pub async fn search_radio(&self, query: &str) -> Vec<RadioStation> {
        let s = self.settings();
        let offline = s.offline_mode || !s.radio_browser;
        self.radio.search(query, offline).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrono_db::graph::parse_lrc_lines;

    #[test]
    fn parse_lrc_extracts_timestamps_and_text() {
        let lrc = "[00:12.50]First line\n[01:02.00]Second line\n[bad]ignore";
        let lines = parse_lrc_lines(lrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time_ms, 12_500);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[1].time_ms, 62_000);
    }

    #[tokio::test]
    async fn offline_mode_returns_cached_and_builtin_data_with_zero_errors() {
        let db = SqliteStore::open_in_memory().unwrap();
        for st in radio_browser::builtin_radio_stations() {
            db.upsert_radio_station(st).unwrap();
        }
        let enricher = Enricher::with_db(
            db,
            MetadataSettings {
                offline_mode: true,
                ..Default::default()
            },
        );
        let stations = enricher.search_radio("").await;
        assert!(!stations.is_empty());

        let enr = enricher
            .enrich_track(None, None, PathBuf::from("test.flac"), "Bach", "Prelude", 120.0)
            .await;
        assert!(enr.lyrics.is_none());
        assert!(enr.artist_bio.is_none());
        assert!(enr.credits.is_empty());
    }

    #[test]
    fn chromaprint_fingerprint_runs_on_synthetic_wav() {
        let path = std::env::temp_dir().join("retrono_cp_test.wav");
        let sr = 44_100u32;
        let ch = 2u16;
        let frames = sr * 4;
        let data_bytes = frames * ch as u32 * 2;
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&ch.to_le_bytes());
        buf.extend_from_slice(&sr.to_le_bytes());
        buf.extend_from_slice(&(sr * ch as u32 * 2).to_le_bytes());
        buf.extend_from_slice(&(ch * 2).to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..frames {
            let v = ((2.0 * std::f32::consts::PI * 440.0 * i as f32 / sr as f32).sin() * 12000.0) as i16;
            buf.extend_from_slice(&v.to_le_bytes());
            buf.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(&path, buf).unwrap();
        let res = acoustid::fingerprint_audio_file(&path);
        let _ = std::fs::remove_file(&path);
        let (dur, fp) = res.unwrap();
        assert!(dur >= 3);
        assert!(!fp.is_empty());
    }

    #[test]
    fn percent_encode_path_segment_encodes_reserved_and_unicode() {
        assert_eq!(percent_encode_path_segment("Az09-._~"), "Az09-._~");
        assert_eq!(
            percent_encode_path_segment("a/b?c#d%e f"),
            "a%2Fb%3Fc%23d%25e%20f"
        );
        assert_eq!(percent_encode_path_segment("../admin"), "..%2Fadmin");
        assert_eq!(percent_encode_path_segment("Caf\u{00E9}"), "Caf%C3%A9");
        assert_eq!(
            percent_encode_path_segment("\u{65E5}\u{672C}\u{8A9E}"),
            "%E6%97%A5%E6%9C%AC%E8%AA%9E"
        );
        assert_eq!(
            percent_encode_path_segment("+:&=[]"),
            "%2B%3A%26%3D%5B%5D"
        );
    }

    async fn serve_raw_http_once(raw_response: Vec<u8>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut req_buf = [0u8; 1024];
                let _ = sock.read(&mut req_buf).await;
                let _ = sock.write_all(&raw_response).await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://{addr}/test")
    }

    #[tokio::test]
    async fn read_response_text_limited_enforces_content_length_and_streaming_caps() {
        let client = reqwest::Client::new();

        // Exact Content-Length at cap succeeds.
        let url = serve_raw_http_once(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec(),
        )
        .await;
        let resp = client.get(&url).send().await.unwrap();
        assert_eq!(read_response_text_limited(resp, 5).await.unwrap(), "hello");

        // Content-Length over cap fails upfront.
        let url = serve_raw_http_once(
            b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\nConnection: close\r\n\r\n01234567890123456789"
                .to_vec(),
        )
        .await;
        let resp = client.get(&url).send().await.unwrap();
        let err = read_response_text_limited(resp, 10).await.unwrap_err();
        assert!(err.contains("exceeds limit"), "unexpected err: {err}");

        // Chunked response (no Content-Length) within cap succeeds.
        let url = serve_raw_http_once(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n5\r\nworld\r\n0\r\n\r\n"
                .to_vec(),
        )
        .await;
        let resp = client.get(&url).send().await.unwrap();
        assert_eq!(
            read_response_text_limited(resp, 10).await.unwrap(),
            "helloworld"
        );

        // Chunked response (no Content-Length) exceeding cap fails while streaming.
        let url = serve_raw_http_once(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n6\r\nabcdef\r\n6\r\nghijkl\r\n0\r\n\r\n"
                .to_vec(),
        )
        .await;
        let resp = client.get(&url).send().await.unwrap();
        let err = read_response_text_limited(resp, 10).await.unwrap_err();
        assert!(err.contains("exceeds limit"), "unexpected err: {err}");

        // Invalid UTF-8 within cap fails cleanly.
        let mut bad_utf8 =
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n".to_vec();
        bad_utf8.extend_from_slice(&[0xFF, 0xFE]);
        let url = serve_raw_http_once(bad_utf8).await;
        let resp = client.get(&url).send().await.unwrap();
        let err = read_response_text_limited(resp, 10).await.unwrap_err();
        assert!(err.contains("not valid UTF-8"), "unexpected err: {err}");
    }
}
