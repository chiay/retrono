use crate::artwork::{ArtworkCache, CachedArtwork};
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::mp4::{Mp4Codec, Mp4File};
use lofty::picture::PictureType;
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use rayon::prelude::*;
use retrono_core::{CoreResult, ScannedFile, StorageRoot, library::estimate_bitrate_kbps};
use retrono_db::{
    SqliteStore,
    schema::{normalize_key, version_folder_key},
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

const BATCH_SIZE: usize = 500;
const PROGRESS_INTERVAL: u64 = 16;

pub fn is_audio_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "flac"
            | "alac"
            | "m4a"
            | "mp4"
            | "wav"
            | "aiff"
            | "aif"
            | "aifc"
            | "caf"
            | "mp3"
            | "ogg"
            | "oga"
            | "opus"
            | "aac"
            | "dsf"
            | "dff"
    )
}

pub fn scan_root(
    root: &StorageRoot,
    db: &SqliteStore,
    artwork: &ArtworkCache,
    on_progress: &(impl Fn(u64, u64) + Sync),
    on_batch: &(impl Fn() + Sync),
) -> CoreResult<u64> {
    let existing = db.existing_file_mtimes(root.id)?;
    let mut keep_paths = HashSet::new();
    let mut dir_file_counts: HashMap<PathBuf, usize> = HashMap::new();
    let mut by_dir: HashMap<PathBuf, Vec<(PathBuf, i64, u64)>> = HashMap::new();
    let mut total = 0u64;

    for entry in WalkDir::new(&root.path).follow_links(true).into_iter().flatten() {
        let path = entry.path();
        if !entry.file_type().is_file() || !is_audio_file(path) {
            continue;
        }
        let path_str = path.to_string_lossy().to_string();
        keep_paths.insert(path_str.clone());
        let dir = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        *dir_file_counts.entry(dir.clone()).or_insert(0) += 1;

        let Ok(meta) = entry.metadata() else { continue };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let size = meta.len();

        if existing.get(&path_str) == Some(&(mtime, size)) {
            continue;
        }
        by_dir
            .entry(dir)
            .or_default()
            .push((path.to_path_buf(), mtime, size));
        total += 1;
    }

    if total == 0 {
        let _ = db.prune_missing(root.id, keep_paths)?;
        on_progress(0, 0);
        return Ok(0);
    }

    on_progress(0, total);

    let dir_groups: Vec<(PathBuf, Vec<(PathBuf, i64, u64)>)> = by_dir.into_iter().collect();
    let (tx, rx) = flume::bounded::<ScannedFile>(2048);
    let done = AtomicU64::new(0);
    let mut written = 0u64;
    let mut write_err: Option<retrono_core::CoreError> = None;

    std::thread::scope(|s| {
        let tx_prod = tx.clone();
        let done_ref = &done;
        let dir_counts_ref = &dir_file_counts;
        s.spawn(move || {
            dir_groups.par_iter().for_each(|(dir, files)| {
                let mut scanned_dir = Vec::with_capacity(files.len());
                for (path, mtime, size) in files {
                    let (scanned, _) = parse_audio_file_with_art(
                        root.id,
                        path,
                        *mtime,
                        *size,
                        artwork,
                        None,
                        true,
                    );
                    if let Some(item) = scanned {
                        scanned_dir.push(item);
                    }
                    let n = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                    if n % PROGRESS_INTERVAL == 0 || n == total {
                        on_progress(n, total);
                    }
                }

                // Only apply folder sidecar artwork when all files in the directory were scanned
                // and belong to a single album, preventing cross-album artwork bleed.
                let is_complete_dir =
                    dir_counts_ref.get(dir).copied() == Some(scanned_dir.len());
                if is_complete_dir && scanned_dir.iter().any(|f| f.artwork_sm.is_none()) {
                    let distinct_albums: HashSet<(String, String)> = scanned_dir
                        .iter()
                        .map(|f| (normalize_key(&f.album), normalize_key(&f.album_artist)))
                        .collect();
                    if distinct_albums.len() == 1 {
                        if let Some(sidecar) = artwork.find_sidecar(dir) {
                            for item in &mut scanned_dir {
                                if item.artwork_sm.is_none() {
                                    apply_artwork_fields(item, &sidecar);
                                }
                            }
                        }
                    }
                }

                for item in scanned_dir {
                    let _ = tx_prod.send(item);
                }
            });
            drop(tx_prod);
        });
        drop(tx);

        let mut batch = Vec::with_capacity(BATCH_SIZE);
        while let Ok(item) = rx.recv() {
            batch.push(item);
            if batch.len() >= BATCH_SIZE {
                let chunk = std::mem::replace(&mut batch, Vec::with_capacity(BATCH_SIZE));
                let len = chunk.len() as u64;
                if let Err(e) = db.upsert_batch(chunk) {
                    write_err = Some(e);
                    break;
                }
                written += len;
                on_batch();
            }
        }
        if write_err.is_none() && !batch.is_empty() {
            let len = batch.len() as u64;
            match db.upsert_batch(batch) {
                Ok(()) => {
                    written += len;
                    on_batch();
                }
                Err(e) => write_err = Some(e),
            }
        }
    });

    if let Some(err) = write_err {
        return Err(err);
    }

    let _ = db.prune_missing(root.id, keep_paths)?;
    on_progress(total, total);
    Ok(written)
}

pub fn scan_single_file(
    root_id: i64,
    path: &Path,
    artwork: &ArtworkCache,
) -> Option<ScannedFile> {
    if !is_audio_file(path) {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (mut file, embedded_art) =
        parse_audio_file_with_art(root_id, path, mtime, meta.len(), artwork, None, true);
    if embedded_art.is_none() {
        if let Some(item) = file.as_mut() {
            if let Some(sidecar) = path.parent().and_then(|d| artwork.find_sidecar(d)) {
                apply_artwork_fields(item, &sidecar);
            }
        }
    }
    file
}

fn apply_artwork_fields(item: &mut ScannedFile, art: &CachedArtwork) {
    item.artwork_hash = Some(art.hash.clone());
    item.artwork_sm = Some(art.path_sm.clone());
    item.artwork_lg = Some(art.path_lg.clone());
    item.dominant_rgb = Some(art.dominant_rgb);
}

fn extract_embedded_art(
    tagged: &lofty::file::TaggedFile,
    artwork: &ArtworkCache,
) -> Option<CachedArtwork> {
    let primary_type = tagged.primary_tag().map(|t| t.tag_type());
    let iter_tags = || {
        tagged.primary_tag().into_iter().chain(
            tagged
                .tags()
                .iter()
                .filter(move |t| Some(t.tag_type()) != primary_type),
        )
    };
    for tag in iter_tags() {
        for pic in tag.pictures() {
            if pic.pic_type() == PictureType::CoverFront {
                if let Some(art) = artwork.from_bytes(pic.data()) {
                    return Some(art);
                }
            }
        }
    }
    for tag in iter_tags() {
        for pic in tag.pictures() {
            if pic.pic_type() != PictureType::CoverFront {
                if let Some(art) = artwork.from_bytes(pic.data()) {
                    return Some(art);
                }
            }
        }
    }
    None
}

fn format_badge(codec: &str, bit_depth: u8, sample_rate: u32) -> String {
    if codec == "DSD" {
        let mult = (sample_rate / 44_100).max(1);
        return format!("DSD{mult}");
    }
    let khz = if sample_rate % 1000 == 0 {
        format!("{}", sample_rate / 1000)
    } else {
        format!("{:.1}", sample_rate as f32 / 1000.0)
    };
    if matches!(codec, "MP3" | "AAC" | "OGG" | "OPUS") {
        format!("{codec} {khz} kHz")
    } else {
        format!("{codec} {bit_depth}/{khz}")
    }
}

fn map_mp4_codec(codec: Option<Mp4Codec>, ext: &str, bit_depth: Option<u8>) -> &'static str {
    match codec {
        Some(Mp4Codec::ALAC) => "ALAC",
        Some(Mp4Codec::AAC) => "AAC",
        Some(Mp4Codec::FLAC) => "FLAC",
        Some(Mp4Codec::MP3) => "MP3",
        _ => {
            if ext.eq_ignore_ascii_case("alac") || bit_depth.is_some_and(|b| b >= 16) {
                "ALAC"
            } else {
                "AAC"
            }
        }
    }
}

fn detect_codec(path: &Path, tagged: &lofty::file::TaggedFile) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if tagged.file_type() == FileType::Mp4
        || matches!(ext.to_ascii_lowercase().as_str(), "m4a" | "mp4" | "alac")
    {
        let mp4_codec = std::fs::File::open(path).ok().and_then(|mut f| {
            let opts = ParseOptions::new().read_tags(false).read_cover_art(false);
            Mp4File::read_from(&mut f, opts)
                .ok()
                .and_then(|m| m.properties().codec())
        });
        return map_mp4_codec(mp4_codec, ext, tagged.properties().bit_depth());
    }
    codec_label(path)
}

fn peek_dsf_header(path: &Path) -> Option<(u32, u16, f64, u32)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut hdr = [0u8; 80];
    f.read_exact(&mut hdr).ok()?;
    if &hdr[0..4] != b"DSD " || &hdr[28..32] != b"fmt " {
        return None;
    }
    let channels = u32::from_le_bytes(hdr[52..56].try_into().ok()?) as u16;
    let sample_rate = u32::from_le_bytes(hdr[56..60].try_into().ok()?);
    let sample_count = u64::from_le_bytes(hdr[64..72].try_into().ok()?);
    if channels == 0 || sample_rate == 0 {
        return None;
    }
    let duration_secs = sample_count as f64 / sample_rate as f64;
    let bitrate_kbps = ((sample_rate as u64 * channels as u64 + 500) / 1000) as u32;
    Some((sample_rate, channels, duration_secs, bitrate_kbps))
}

fn codec_label(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
        .as_str()
    {
        "flac" => "FLAC",
        "alac" => "ALAC",
        // Default unprobed .m4a/.mp4 containers to lossy AAC so they are never mislabeled as Hi-Res.
        "m4a" | "mp4" | "aac" => "AAC",
        "wav" => "WAV",
        "aiff" | "aif" | "aifc" | "caf" => "AIFF",
        "mp3" => "MP3",
        "ogg" | "oga" => "OGG",
        "opus" => "OPUS",
        "dsf" | "dff" => "DSD",
        _ => "AUDIO",
    }
}

fn parse_audio_file_with_art(
    root_id: i64,
    path: &Path,
    mtime_secs: i64,
    size_bytes: u64,
    artwork: &ArtworkCache,
    dir_art: Option<&CachedArtwork>,
    read_cover_art: bool,
) -> (Option<ScannedFile>, Option<CachedArtwork>) {
    let dir_path = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
    let file_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track")
        .to_string();
    let (_, album_fallback) = version_folder_key(&dir_path);
    let inferred_disc = infer_disc_from_dir(&dir_path);

    let opts = ParseOptions::new().read_cover_art(read_cover_art);
    if let Ok(tagged) = Probe::open(path).and_then(|p| p.options(opts).read()) {
        let codec = detect_codec(path, &tagged).to_string();
        let props = tagged.properties();
        let duration_secs = props.duration().as_secs_f64();
        let sample_rate = props.sample_rate().unwrap_or(44_100);
        let bit_depth = props.bit_depth().unwrap_or(16);
        let channels = props.channels().unwrap_or(2) as u16;
        let bitrate_kbps = props
            .audio_bitrate()
            .filter(|&b| b > 0)
            .or_else(|| props.overall_bitrate().filter(|&b| b > 0))
            .or_else(|| estimate_bitrate_kbps(size_bytes, duration_secs));
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag());

        let title = tag
            .and_then(|t| t.title().map(|s| s.to_string()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| file_stem.clone());
        let artist = tag
            .and_then(|t| t.artist().map(|s| s.to_string()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Unknown Artist".into());
        let album_artist = tag
            .and_then(|t| t.get_string(ItemKey::AlbumArtist).map(str::to_string))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| artist.clone());
        let album = tag
            .and_then(|t| t.album().map(|s| s.to_string()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| album_fallback.clone());
        let year = tag.and_then(|t| t.date()).map(|d| d.year as i32);
        let genre = tag
            .and_then(|t| t.genre().map(|s| s.to_string()))
            .filter(|s| !s.trim().is_empty());
        let label = tag
            .and_then(|t| t.get_string(ItemKey::Label).map(str::to_string))
            .filter(|s| !s.trim().is_empty());
        let composer = tag
            .and_then(|t| t.get_string(ItemKey::Composer).map(str::to_string))
            .filter(|s| !s.trim().is_empty());
        let conductor = tag
            .and_then(|t| t.get_string(ItemKey::Conductor).map(str::to_string))
            .filter(|s| !s.trim().is_empty());
        let tag_work = tag
            .and_then(|t| t.get_string(ItemKey::Work).map(str::to_string))
            .filter(|s| !s.trim().is_empty());
        let tag_mov = tag
            .and_then(|t| t.get_string(ItemKey::Movement).map(str::to_string))
            .filter(|s| !s.trim().is_empty());
        let tag_mov_no = tag
            .and_then(|t| t.get_string(ItemKey::MovementNumber))
            .and_then(|s| s.trim().parse::<u32>().ok());
        let parsed_work = crate::classical::parse_work_and_movement(
            &title,
            tag_work.as_deref(),
            tag_mov.as_deref(),
            tag_mov_no,
            composer.as_deref(),
        );

        let mut credits: Vec<(String, String, String)> = Vec::new();
        if let Some(t) = tag {
            for (key, category, role) in [
                (ItemKey::Composer, "Composition", "Composer"),
                (ItemKey::Conductor, "Performers", "Conductor"),
                (ItemKey::Lyricist, "Composition", "Lyricist"),
                (ItemKey::Producer, "Production", "Producer"),
                (ItemKey::Engineer, "Engineering", "Engineer"),
                (ItemKey::MixEngineer, "Engineering", "Mix Engineer"),
                (ItemKey::Remixer, "Production", "Remixer"),
            ] {
                if let Some(raw) = t.get_string(key) {
                    for person in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                        credits.push((person.to_string(), category.into(), role.into()));
                    }
                }
            }
        }
        let disc_no = tag.and_then(|t| t.disk()).or(inferred_disc).unwrap_or(1);
        let track_no = tag.and_then(|t| t.track()).unwrap_or(0);

        let embedded_art = if read_cover_art {
            extract_embedded_art(&tagged, artwork)
        } else {
            None
        };
        let art = embedded_art.as_ref().or(dir_art);

        let badge = format_badge(&codec, bit_depth, sample_rate);
        let file = ScannedFile {
            root_id,
            path: path.to_path_buf(),
            dir_path,
            mtime_secs,
            size_bytes,
            title,
            artist,
            album_artist,
            album,
            year,
            genre,
            disc_no,
            track_no,
            duration_secs,
            codec,
            sample_rate,
            bit_depth,
            channels,
            format_badge: badge,
            bitrate_kbps,
            artwork_hash: art.map(|a| a.hash.clone()),
            artwork_sm: art.map(|a| a.path_sm.clone()),
            artwork_lg: art.map(|a| a.path_lg.clone()),
            dominant_rgb: art.map(|a| a.dominant_rgb),
            label,
            composer,
            conductor,
            ensemble: None,
            work_title: parsed_work.as_ref().map(|w| w.work_title.clone()),
            movement_title: parsed_work.as_ref().and_then(|w| w.movement_title.clone()),
            movement_no: parsed_work.as_ref().and_then(|w| w.movement_no),
            credits,
        };
        return (Some(file), embedded_art);
    }

    // Fallback for containers lofty cannot parse (e.g. DSF/DFF or minimal WAV headers)
    let codec = codec_label(path).to_string();
    let (sample_rate, bit_depth, channels, duration_secs, bitrate_kbps) = if codec == "DSD" {
        if let Some((sr, ch, dur, kbps)) = peek_dsf_header(path) {
            (sr, 1u8, ch, dur, Some(kbps))
        } else {
            (2_822_400u32, 1u8, 2u16, 0.0, None)
        }
    } else {
        (44_100u32, 16u8, 2u16, 0.0, estimate_bitrate_kbps(size_bytes, 0.0))
    };
    let badge = format_badge(&codec, bit_depth, sample_rate);
    let file = ScannedFile {
        root_id,
        path: path.to_path_buf(),
        dir_path,
        mtime_secs,
        size_bytes,
        title: file_stem,
        artist: "Unknown Artist".into(),
        album_artist: "Unknown Artist".into(),
        album: album_fallback,
        year: None,
        genre: None,
        disc_no: inferred_disc.unwrap_or(1),
        track_no: 0,
        duration_secs,
        codec,
        sample_rate,
        bit_depth,
        channels,
        format_badge: badge,
        bitrate_kbps,
        artwork_hash: dir_art.map(|a| a.hash.clone()),
        artwork_sm: dir_art.map(|a| a.path_sm.clone()),
        artwork_lg: dir_art.map(|a| a.path_lg.clone()),
        dominant_rgb: dir_art.map(|a| a.dominant_rgb),
        label: None,
        composer: None,
        conductor: None,
        ensemble: None,
        work_title: None,
        movement_title: None,
        movement_no: None,
        credits: Vec::new(),
    };
    (Some(file), None)
}

fn infer_disc_from_dir(dir: &Path) -> Option<u32> {
    let name = dir.file_name()?.to_str()?.trim().to_lowercase();
    let is_disc = name.starts_with("cd")
        || name.starts_with("disc")
        || name.starts_with("disk")
        || name.starts_with("vol");
    if !is_disc || name.len() > 10 {
        return None;
    }
    let digits: String = name.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().filter(|&d| d > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_label_defaults_m4a_to_lossy_aac() {
        assert_eq!(codec_label(Path::new("track.m4a")), "AAC");
        assert_eq!(codec_label(Path::new("track.mp4")), "AAC");
        assert_eq!(codec_label(Path::new("track.alac")), "ALAC");
        assert_eq!(codec_label(Path::new("track.flac")), "FLAC");
        assert_eq!(codec_label(Path::new("track.wav")), "WAV");
        assert_eq!(codec_label(Path::new("track.dsf")), "DSD");
        assert_eq!(codec_label(Path::new("track.mp3")), "MP3");
        assert_eq!(codec_label(Path::new("track.opus")), "OPUS");
    }

    #[test]
    fn map_mp4_codec_distinguishes_alac_and_aac() {
        assert_eq!(map_mp4_codec(Some(Mp4Codec::ALAC), "m4a", Some(16)), "ALAC");
        assert_eq!(map_mp4_codec(Some(Mp4Codec::AAC), "m4a", Some(16)), "AAC");
        assert_eq!(map_mp4_codec(Some(Mp4Codec::FLAC), "m4a", None), "FLAC");
        assert_eq!(map_mp4_codec(Some(Mp4Codec::MP3), "mp4", None), "MP3");
        assert_eq!(map_mp4_codec(None, "m4a", None), "AAC");
        assert_eq!(map_mp4_codec(None, "m4a", Some(24)), "ALAC");
        assert_eq!(map_mp4_codec(None, "alac", None), "ALAC");
    }

    #[test]
    fn peek_dsf_header_reads_rate_channels_duration_and_bitrate() {
        let mut hdr = [0u8; 80];
        hdr[0..4].copy_from_slice(b"DSD ");
        hdr[28..32].copy_from_slice(b"fmt ");
        hdr[52..56].copy_from_slice(&2u32.to_le_bytes());
        hdr[56..60].copy_from_slice(&2_822_400u32.to_le_bytes());
        hdr[64..72].copy_from_slice(&(2_822_400u64 * 10).to_le_bytes());
        let path = std::env::temp_dir().join(format!(
            "retrono_dsf_peek_test_{}.dsf",
            std::process::id()
        ));
        std::fs::write(&path, hdr).unwrap();
        let res = peek_dsf_header(&path);
        let _ = std::fs::remove_file(&path);
        let (sr, ch, dur, kbps) = res.unwrap();
        assert_eq!(sr, 2_822_400);
        assert_eq!(ch, 2);
        assert!((dur - 10.0).abs() < 1e-6);
        assert_eq!(kbps, 5645);
    }
}
