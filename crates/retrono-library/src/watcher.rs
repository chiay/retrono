use crate::artwork::ArtworkCache;
use crate::scanner::{is_audio_file, scan_single_file};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use retrono_core::{CoreResult, StorageRoot};
use retrono_db::SqliteStore;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

pub struct LibraryWatcher {
    _watcher: RecommendedWatcher,
    _thread: JoinHandle<()>,
}

impl LibraryWatcher {
    pub fn start(
        roots: &[StorageRoot],
        db: SqliteStore,
        artwork: Arc<ArtworkCache>,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> CoreResult<Self> {
        let (tx, rx) = flume::unbounded::<notify::Result<Event>>();
        let mut watcher = notify::recommended_watcher(tx)
            .map_err(|e| retrono_core::CoreError::Backend(format!("watcher init: {e}")))?;

        let mut root_map: Vec<(i64, PathBuf)> =
            roots.iter().map(|r| (r.id, r.path.clone())).collect();
        // Match the most specific root when watched folders are nested.
        root_map.sort_by_key(|(_, p)| std::cmp::Reverse(p.as_os_str().len()));
        for (_, root_path) in &root_map {
            if root_path.exists() {
                let _ = watcher.watch(root_path, RecursiveMode::Recursive);
            }
        }

        let thread = std::thread::Builder::new()
            .name("retrono-fs-watcher".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut touched = HashSet::new();
                    collect_paths(first, &mut touched);
                    // Debounce burst file operations before committing DB updates.
                    while let Ok(ev) = rx.recv_timeout(Duration::from_millis(250)) {
                        collect_paths(ev, &mut touched);
                    }
                    if touched.is_empty() {
                        continue;
                    }

                    // Expand newly created directories so files written before inotify attaches are caught.
                    let mut candidates = HashSet::new();
                    for path in touched {
                        if path.is_dir() {
                            for entry in walkdir::WalkDir::new(&path)
                                .follow_links(false)
                                .into_iter()
                                .filter_map(Result::ok)
                            {
                                let p = entry.into_path();
                                if is_audio_file(&p) {
                                    candidates.insert(p);
                                }
                            }
                        } else if is_audio_file(&path) {
                            candidates.insert(path);
                        }
                    }

                    let mut changed = false;
                    let mut upserts = Vec::new();
                    let mut deletes = Vec::new();
                    for path in candidates {
                        if path.is_file() {
                            if let Some((root_id, _)) = root_map
                                .iter()
                                .find(|(_, root)| path.starts_with(root))
                            {
                                if let Some(scanned) = scan_single_file(*root_id, &path, &artwork) {
                                    upserts.push(scanned);
                                    changed = true;
                                }
                            }
                        } else {
                            deletes.push(path);
                            changed = true;
                        }
                    }
                    if !deletes.is_empty() {
                        let _ = db.delete_paths(deletes);
                    }
                    if !upserts.is_empty() {
                        let _ = db.upsert_batch(upserts);
                    }
                    if changed {
                        on_change();
                    }
                }
            })
            .map_err(|e| retrono_core::CoreError::Backend(format!("spawn watcher: {e}")))?;

        Ok(Self {
            _watcher: watcher,
            _thread: thread,
        })
    }
}

fn collect_paths(res: notify::Result<Event>, out: &mut HashSet<PathBuf>) {
    let Ok(event) = res else { return };
    if matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) {
        for p in event.paths {
            out.insert(p);
        }
    }
}
