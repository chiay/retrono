use image::{GenericImageView, imageops::FilterType};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct CachedArtwork {
    pub hash: String,
    pub path_sm: PathBuf,
    pub path_lg: PathBuf,
    pub dominant_rgb: [u8; 3],
}

pub struct ArtworkCache {
    dir: PathBuf,
    colors: Mutex<HashMap<String, [u8; 3]>>,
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

impl ArtworkCache {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        let dir = dir.as_ref().to_path_buf();
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            colors: Mutex::new(HashMap::new()),
        }
    }

    pub fn from_bytes(&self, bytes: &[u8]) -> Option<CachedArtwork> {
        let hash = sha256_hex(bytes);
        let path_sm = self.dir.join(format!("{hash}_256.webp"));
        let path_lg = self.dir.join(format!("{hash}_512.webp"));

        if path_sm.exists() && path_lg.exists() {
            let rgb = self
                .colors
                .lock()
                .unwrap()
                .get(&hash)
                .copied()
                .unwrap_or_else(|| dominant_from_file(&path_sm).unwrap_or([38, 42, 52]));
            return Some(CachedArtwork {
                hash,
                path_sm,
                path_lg,
                dominant_rgb: rgb,
            });
        }

        let img = image::load_from_memory(bytes).ok()?;
        let rgb = compute_dominant_rgb(&img);

        let sm = img.resize_to_fill(256, 256, FilterType::Triangle);
        let lg = img.resize_to_fill(512, 512, FilterType::Triangle);
        let _ = sm.save(&path_sm);
        let _ = lg.save(&path_lg);

        self.colors.lock().unwrap().insert(hash.clone(), rgb);
        Some(CachedArtwork {
            hash,
            path_sm,
            path_lg,
            dominant_rgb: rgb,
        })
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

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let digest = h.finalize();
    let mut s = String::with_capacity(16);
    for b in &digest[..8] {
        s.push_str(&format!("{b:02x}"));
    }
    s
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
