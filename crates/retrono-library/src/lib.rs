pub mod analysis;
pub mod artwork;
pub mod classical;
pub mod scanner;
pub mod tag_editor;
pub mod watcher;

use artwork::ArtworkCache;
use retrono_core::CoreResult;
use retrono_db::SqliteStore;
use std::path::Path;
use std::sync::Arc;
use watcher::LibraryWatcher;

pub struct LibraryManager {
    db: SqliteStore,
    artwork: Arc<ArtworkCache>,
    watcher: Option<LibraryWatcher>,
}

impl LibraryManager {
    pub fn new(db: SqliteStore, artwork_dir: impl AsRef<Path>) -> Self {
        Self {
            db,
            artwork: Arc::new(ArtworkCache::new(artwork_dir)),
            watcher: None,
        }
    }

    pub fn db(&self) -> &SqliteStore {
        &self.db
    }

    pub fn artwork(&self) -> Arc<ArtworkCache> {
        self.artwork.clone()
    }

    pub fn restart_watcher(&mut self, on_change: Arc<dyn Fn() + Send + Sync>) -> CoreResult<()> {
        self.watcher = None;
        let roots = self.db.list_roots()?;
        if roots.is_empty() {
            return Ok(());
        }
        self.watcher = Some(LibraryWatcher::start(
            &roots,
            self.db.clone(),
            self.artwork.clone(),
            on_change,
        )?);
        Ok(())
    }

    pub fn scan_all(&self, on_progress: &(impl Fn(u64) + Sync)) -> CoreResult<u64> {
        let roots = self.db.list_roots()?;
        let mut total = 0u64;
        for root in &roots {
            total += scanner::scan_root(
                root,
                &self.db,
                &self.artwork,
                &|n, _| on_progress(total + n),
                &|| {},
            )?;
        }
        Ok(total)
    }
}

#[derive(Default)]
pub struct Scanner;

impl Scanner {
    pub fn new() -> Self {
        Self
    }
}
