use crate::audio::AudioFormat;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("unsupported format: {0}")]
    Unsupported(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("backend error: {0}")]
    Backend(String),
}

pub type CoreResult<T> = Result<T, CoreError>;

pub trait AudioDecoder: Send {
    fn format(&self) -> AudioFormat;
    fn read_frames(&mut self, out: &mut [f64]) -> CoreResult<usize>;
}

pub trait OutputBackend: Send {
    fn name(&self) -> &str;
    fn open(&mut self, format: AudioFormat) -> CoreResult<()>;
    fn close(&mut self);
}

pub trait DspStage: Send {
    fn name(&self) -> &str;
    fn process(&mut self, samples: &mut [f64], channels: usize);
}

pub trait LibraryStore: Send + Sync {
    fn track_count(&self) -> CoreResult<u64>;
}

pub trait MetadataProvider: Send + Sync {
    fn id(&self) -> &'static str;
}

pub trait NetworkTransport: Send + Sync {
    fn protocol(&self) -> &'static str;
}
