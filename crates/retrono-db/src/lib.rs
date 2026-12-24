use retrono_core::{CoreResult, LibraryStore};

#[derive(Default)]
pub struct SqliteStore;

impl SqliteStore {
    pub fn new() -> Self {
        Self
    }
}

impl LibraryStore for SqliteStore {
    fn track_count(&self) -> CoreResult<u64> {
        Ok(0)
    }
}
