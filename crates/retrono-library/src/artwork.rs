use image::{GenericImageView, codecs::jpeg::JpegEncoder, imageops::FilterType};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct CachedArtwork {
    pub hash: String,
    pub path_sm: PathBuf,
    pub path_lg: PathBuf,
    pub dominant_rgb: [u8; 3],
}

pub struct ArtworkCache {
    dir: PathBuf,
    cache: Mutex<HashMap<String, CachedArtwork>>,
    in_flight: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

const SIDECAR_NAMES: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "cover.webp",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "folder.webp",
    "front.jpg",
    "front.jpeg",
    "front.png",
    "front.webp",
];

const HEX_CHARS: &[u8; 16] = b"0123456789abcdef";

impl ArtworkCache {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        let dir = dir.as_ref().to_path_buf();
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            cache: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
        }
    }

    pub fn from_bytes(&self, bytes: &[u8]) -> Option<CachedArtwork> {
        let hash = sha256_hex_128(bytes);
        if let Some(cached) = self.cache.lock().unwrap().get(&hash).cloned() {
            return Some(cached);
        }

        // Coordinate identical concurrent hashes so we decode/encode once and avoid write races.
        let lock = self
            .in_flight
            .lock()
            .unwrap()
            .entry(hash.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone();
        let _guard = lock.lock().unwrap();

        if let Some(cached) = self.cache.lock().unwrap().get(&hash).cloned() {
            return Some(cached);
        }

        let path_sm = self.dir.join(format!("{hash}_256.jpg"));
        let path_lg = self.dir.join(format!("{hash}_512.jpg"));
        let path_rgb = self.dir.join(format!("{hash}.rgb"));

        if path_sm.exists() && path_lg.exists() {
            // Read persisted 3-byte dominant color directly to avoid decoding images on cold restarts.
            let rgb = match std::fs::read(&path_rgb) {
                Ok(b) if b.len() == 3 => [b[0], b[1], b[2]],
                _ => {
                    let c = dominant_from_file(&path_sm).unwrap_or([38, 42, 52]);
                    let _ = std::fs::write(&path_rgb, c);
                    c
                }
            };
            let art = CachedArtwork {
                hash: hash.clone(),
                path_sm,
                path_lg,
                dominant_rgb: rgb,
            };
            self.cache.lock().unwrap().insert(hash, art.clone());
            return Some(art);
        }

        let img = image::load_from_memory(bytes).ok()?;
        let lg = img.resize_to_fill(512, 512, FilterType::Triangle);
        let sm = lg.resize_to_fill(256, 256, FilterType::Triangle);
        let rgb = compute_dominant_rgb(&sm);

        save_jpeg_atomic(&sm, &self.dir.join(format!("{hash}_256.tmp.jpg")), &path_sm);
        save_jpeg_atomic(&lg, &self.dir.join(format!("{hash}_512.tmp.jpg")), &path_lg);
        let _ = std::fs::write(&path_rgb, rgb);

        let art = CachedArtwork {
            hash: hash.clone(),
            path_sm,
            path_lg,
            dominant_rgb: rgb,
        };
        self.cache.lock().unwrap().insert(hash.clone(), art.clone());
        drop(_guard);
        let mut inflight = self.in_flight.lock().unwrap();
        if inflight.get(&hash).is_some_and(|l| Arc::strong_count(l) == 1) {
            inflight.remove(&hash);
        }
        Some(art)
    }

    pub fn find_sidecar(&self, dir: &Path) -> Option<CachedArtwork> {
        for name in SIDECAR_NAMES {
            let candidate = dir.join(name);
            if candidate.is_file() {
                if let Ok(bytes) = std::fs::read(&candidate) {
                    if let Some(art) = self.from_bytes(&bytes) {
                        return Some(art);
                    }
                }
            }
        }
        None
    }
}

fn save_jpeg_atomic(img: &image::DynamicImage, tmp: &Path, dest: &Path) {
    let rgb = img.to_rgb8();
    let ok = File::create(tmp).ok().is_some_and(|f| {
        let mut w = BufWriter::new(f);
        let mut enc = JpegEncoder::new_with_quality(&mut w, 85);
        enc.encode_image(&rgb).is_ok()
    });
    if ok {
        if std::fs::rename(tmp, dest).is_err() {
            let _ = std::fs::remove_file(dest);
            if std::fs::rename(tmp, dest).is_err() {
                let _ = std::fs::remove_file(tmp);
            }
        }
    } else {
        let _ = std::fs::remove_file(tmp);
    }
}

fn sha256_hex_128(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    for (i, &b) in digest[..16].iter().enumerate() {
        out[i * 2] = HEX_CHARS[(b >> 4) as usize];
        out[i * 2 + 1] = HEX_CHARS[(b & 0x0F) as usize];
    }
    // SAFETY: `HEX_CHARS` contains only valid ASCII bytes.
    unsafe { String::from_utf8_unchecked(out.to_vec()) }
}

fn dominant_from_file(path: &Path) -> Option<[u8; 3]> {
    let img = image::open(path).ok()?;
    Some(compute_dominant_rgb(&img))
}

fn compute_dominant_rgb(img: &image::DynamicImage) -> [u8; 3] {
    let tiny = img.resize_exact(16, 16, FilterType::Nearest);
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for (_, _, p) in tiny.pixels() {
        r += p[0] as u64;
        g += p[1] as u64;
        b += p[2] as u64;
        n += 1;
    }
    if n == 0 {
        return [38, 42, 52];
    }
    [(r / n) as u8, (g / n) as u8, (b / n) as u8]
}
