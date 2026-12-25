use crate::artwork::{ArtworkCache, CachedArtwork};
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use rayon::prelude::*;
use retrono_core::{CoreResult, ScannedFile, StorageRoot};
use retrono_db::{SqliteStore, schema::version_folder_key};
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
    let mut by_dir: HashMap<PathBuf, Vec<(PathBuf, i64, u64)>> = HashMap::new();
    let mut total = 0u64;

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
        let dir = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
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
        s.spawn(move || {
            dir_groups.par_iter().for_each(|(dir, files)| {
                let mut dir_art = artwork.find_sidecar(dir);
                for (path, mtime, size) in files {
                    let read_cover = dir_art.is_none();
                    let (scanned, found_art) = parse_audio_file_with_art(
                        root.id,
                        path,
                        *mtime,
                        *size,
                        artwork,
                        dir_art.as_ref(),
                        read_cover,
                    );
                    if dir_art.is_none() {
                        dir_art = found_art;
                    }
                    if let Some(item) = scanned {
                        let _ = tx_prod.send(item);
                    }
                    let n = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                    if n % PROGRESS_INTERVAL == 0 || n == total {
                        on_progress(n, total);
                    }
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
    let sidecar = path.parent().and_then(|d| artwork.find_sidecar(d));
    let read_cover = sidecar.is_none();
    parse_audio_file_with_art(
        root_id,
        path,
        mtime,
        meta.len(),
        artwork,
        sidecar.as_ref(),
        read_cover,
    )
    .0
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
        "alac" | "m4a" | "mp4" => "ALAC",
        "wav" => "WAV",
        "aiff" | "aif" | "aifc" | "caf" => "AIFF",
        "mp3" => "MP3",
        "ogg" | "oga" => "OGG",
        "opus" => "OPUS",
        "aac" => "AAC",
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
    let codec = codec_label(path).to_string();

    let opts = ParseOptions::new().read_cover_art(read_cover_art);
    if let Ok(tagged) = Probe::open(path).and_then(|p| p.options(opts).read()) {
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
            tag.and_then(|t| t.pictures().first())
                .and_then(|pic| artwork.from_bytes(pic.data()))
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
    let badge = if codec == "DSD" {
        "DSD64".into()
    } else {
        format_badge(&codec, 16, 44_100)
    };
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
        duration_secs: 0.0,
        codec,
        sample_rate: 44_100,
        bit_depth: 16,
        channels: 2,
        format_badge: badge,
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
