use crate::artwork::ArtworkCache;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use rayon::prelude::*;
use retrono_core::{CoreResult, ScannedFile, StorageRoot};
use retrono_db::{SqliteStore, schema::version_folder_key};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

const BATCH_SIZE: usize = 500;

pub fn is_audio_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "flac" | "alac" | "m4a" | "wav" | "aiff" | "aif" | "mp3" | "ogg" | "opus" | "aac" | "dsf" | "dff"
    )
}

pub fn scan_root(
    root: &StorageRoot,
    db: &SqliteStore,
    artwork: &ArtworkCache,
    on_progress: &(impl Fn(u64) + Sync),
) -> CoreResult<u64> {
    let existing = db.existing_file_mtimes(root.id)?;
    let mut keep_paths = HashSet::new();
    let mut to_parse = Vec::new();

    for entry in WalkDir::new(&root.path).follow_links(true).into_iter().flatten() {
        let path = entry.path();
        if !entry.file_type().is_file() || !is_audio_file(path) {
            continue;
        }
        let path_str = path.to_string_lossy().to_string();
        keep_paths.insert(path_str.clone());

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
        to_parse.push((path.to_path_buf(), mtime, size));
    }

    let sidecar_cache: HashMap<PathBuf, Option<crate::artwork::CachedArtwork>> = to_parse
        .iter()
        .filter_map(|(p, _, _)| p.parent().map(Path::to_path_buf))
        .collect::<HashSet<_>>()
        .into_iter()
        .map(|dir| {
            let art = artwork.find_sidecar(&dir);
            (dir, art)
        })
        .collect();

    let total = to_parse.len() as u64;
    let parsed: Vec<ScannedFile> = to_parse
        .par_iter()
        .filter_map(|(path, mtime, size)| {
            let sidecar = path.parent().and_then(|d| sidecar_cache.get(d)).and_then(|o| o.as_ref());
            parse_audio_file(root.id, path, *mtime, *size, artwork, sidecar)
        })
        .collect();

    let mut written = 0u64;
    for chunk in parsed.chunks(BATCH_SIZE) {
        db.upsert_batch(chunk.to_vec())?;
        written += chunk.len() as u64;
        on_progress(written);
    }

    let _ = db.prune_missing(root.id, keep_paths)?;
    on_progress(total);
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
    let sidecar = path.parent().and_then(|d| artwork.find_sidecar(d));
    parse_audio_file(root_id, path, mtime, meta.len(), artwork, sidecar.as_ref())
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

fn codec_label(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
        .as_str()
    {
        "flac" => "FLAC",
        "alac" | "m4a" => "ALAC",
        "wav" => "WAV",
        "aiff" | "aif" => "AIFF",
        "mp3" => "MP3",
        "ogg" => "OGG",
        "opus" => "OPUS",
        "aac" => "AAC",
        "dsf" | "dff" => "DSD",
        _ => "AUDIO",
    }
}

fn parse_audio_file(
    root_id: i64,
    path: &Path,
    mtime_secs: i64,
    size_bytes: u64,
    artwork: &ArtworkCache,
    sidecar: Option<&crate::artwork::CachedArtwork>,
) -> Option<ScannedFile> {
    let dir_path = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
    let file_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track")
        .to_string();
    let (_, album_fallback) = version_folder_key(&dir_path);
    let inferred_disc = infer_disc_from_dir(&dir_path);
    let codec = codec_label(path).to_string();

    if let Ok(tagged) = Probe::open(path).and_then(|p| p.read()) {
        let props = tagged.properties();
        let duration_secs = props.duration().as_secs_f64();
        let sample_rate = props.sample_rate().unwrap_or(44_100);
        let bit_depth = props.bit_depth().unwrap_or(16);
        let channels = props.channels().unwrap_or(2) as u16;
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
        let disc_no = tag.and_then(|t| t.disk()).or(inferred_disc).unwrap_or(1);
        let track_no = tag.and_then(|t| t.track()).unwrap_or(0);

        let embedded_art = tag
            .and_then(|t| t.pictures().first())
            .and_then(|pic| artwork.from_bytes(pic.data()));
        let art = embedded_art.as_ref().or(sidecar);

        let badge = format_badge(&codec, bit_depth, sample_rate);
        return Some(ScannedFile {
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
            artwork_hash: art.map(|a| a.hash.clone()),
            artwork_sm: art.map(|a| a.path_sm.clone()),
            artwork_lg: art.map(|a| a.path_lg.clone()),
            dominant_rgb: art.map(|a| a.dominant_rgb),
        });
    }

    // Fallback for containers lofty cannot parse (e.g. DSF/DFF or minimal WAV headers)
    let badge = if codec == "DSD" {
        "DSD64".into()
    } else {
        format_badge(&codec, 16, 44_100)
    };
    Some(ScannedFile {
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
        duration_secs: 0.0,
        codec,
        sample_rate: 44_100,
        bit_depth: 16,
        channels: 2,
        format_badge: badge,
        artwork_hash: sidecar.map(|a| a.hash.clone()),
        artwork_sm: sidecar.map(|a| a.path_sm.clone()),
        artwork_lg: sidecar.map(|a| a.path_lg.clone()),
        dominant_rgb: sidecar.map(|a| a.dominant_rgb),
    })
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
