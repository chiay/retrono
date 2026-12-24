use retrono_db::SqliteStore;
use retrono_library::LibraryManager;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!("retrono_m2_{nanos}_{label}"));
    fs::create_dir_all(&p).unwrap();
    p
}

fn write_wav(path: &Path, sample_rate: u32, frames: usize) {
    let channels: u16 = 2;
    let bit_depth: u16 = 16;
    let block_align = channels * (bit_depth / 8);
    let byte_rate = sample_rate * block_align as u32;
    let data_size = frames as u32 * block_align as u32;

    let mut out = Vec::with_capacity(44 + data_size as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_size).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bit_depth.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());
    out.resize(44 + data_size as usize, 0);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, out).unwrap();
}

#[test]
fn scanner_indexes_multi_disc_and_searches() {
    let root = temp_dir("scan");
    let art = temp_dir("art");
    let db = SqliteStore::open(root.join("test.db")).unwrap();
    let music = root.join("music");
    write_wav(&music.join("Symphony/CD1/01 Movement.wav"), 44_100, 1024);
    write_wav(&music.join("Symphony/CD2/01 Finale.wav"), 44_100, 1024);

    db.add_root(music.clone()).unwrap();
    let mgr = LibraryManager::new(db.clone(), &art);
    let count = mgr.scan_all(&|_| {}).unwrap();
    assert_eq!(count, 2);

    let snap = db.snapshot().unwrap();
    assert_eq!(snap.tracks.len(), 2);
    assert_eq!(snap.albums.len(), 1);
    assert_eq!(snap.albums[0].version_count, 1);

    let res = db.search("Movement", 10).unwrap();
    assert_eq!(res.tracks.len(), 1);

    drop(mgr);
    drop(db);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&art);
}

#[test]
fn live_watcher_detects_added_and_deleted_files() {
    let root = temp_dir("watch");
    let art = temp_dir("watch_art");
    let music = root.join("music");
    fs::create_dir_all(&music).unwrap();
    let db = SqliteStore::open(root.join("watch.db")).unwrap();
    db.add_root(music.clone()).unwrap();

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = hits.clone();
    let mut mgr = LibraryManager::new(db.clone(), &art);
    mgr.restart_watcher(Arc::new(move || {
        hits_c.fetch_add(1, Ordering::Relaxed);
    }))
    .unwrap();

    let added = music.join("Album/01 NewTrack.wav");
    write_wav(&added, 48_000, 1024);

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && db.snapshot().unwrap().tracks.is_empty() {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(db.snapshot().unwrap().tracks.len(), 1);

    fs::remove_file(&added).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !db.snapshot().unwrap().tracks.is_empty() {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(db.snapshot().unwrap().tracks.len(), 0);
    assert!(hits.load(Ordering::Relaxed) >= 2);

    drop(mgr);
    drop(db);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&art);
}

#[test]
fn scan_root_emits_incremental_progress_with_totals() {
    let root = temp_dir("prog");
    let art = temp_dir("prog_art");
    let music = root.join("music");
    for i in 0..20 {
        write_wav(&music.join(format!("Album/{i:02} Track.wav")), 44_100, 256);
    }
    let db = SqliteStore::open(root.join("prog.db")).unwrap();
    let storage_root = db.add_root(music).unwrap();
    let cache = retrono_library::artwork::ArtworkCache::new(&art);

    let events = std::sync::Mutex::new(Vec::<(u64, u64)>::new());
    let written = retrono_library::scanner::scan_root(
        &storage_root,
        &db,
        &cache,
        &|done, total| {
            events.lock().unwrap().push((done, total));
        },
        &|| {},
    )
    .unwrap();
    assert_eq!(written, 20);

    let log = events.into_inner().unwrap();
    assert!(log.iter().any(|&(d, t)| d == 0 && t == 20));
    assert!(log.iter().any(|&(d, t)| d == 20 && t == 20));
    assert!(log.len() >= 3, "expected incremental progress, got {log:?}");

    drop(db);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&art);
}
