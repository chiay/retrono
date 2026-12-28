use crate::audio::{AudioFormat, DeviceInfo, OutputConfig, SignalStage};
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

/// Interleaved decoded audio chunk.
/// Integer PCM stays `i32` (MSB-aligned in the container bit depth) to preserve bit-exact lossless output.
#[derive(Debug, Clone)]
pub enum DecodedChunk {
    PcmI32(Vec<i32>),
    PcmF64(Vec<f64>),
    DsdBytes(Vec<u8>),
}

pub trait AudioDecoder: Send {
    fn format(&self) -> AudioFormat;
    fn duration_secs(&self) -> f64;
    fn next_chunk(&mut self) -> CoreResult<Option<DecodedChunk>>;
    fn next_chunk_into(&mut self, buf: &mut DecodedChunk) -> CoreResult<bool> {
        match self.next_chunk()? {
            Some(c) => {
                *buf = c;
                Ok(true)
            }
            None => Ok(false),
        }
    }
    fn seek(&mut self, position_secs: f64) -> CoreResult<()>;
}

pub trait OutputBackend: Send {
    fn name(&self) -> &'static str;
    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>>;
    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage>;
    /// Write interleaved MSB-aligned `i32` samples (returns frames written). Must not allocate on hot path.
    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize>;
    fn supports_native_dsd(&self) -> bool {
        false
    }
    /// Optional hint from the pipeline before `open()` indicating whether PCM `i32` frames carry DoP markers.
    fn set_dop_mode(&mut self, _is_dop: bool) {}
    /// Negotiated valid integer bit depth after `open()`, when known.
    fn negotiated_valid_bits(&self) -> Option<u8> {
        None
    }
    /// Maximum PCM sample rate supported by the active backend/device.
    fn max_sample_rate(&self) -> u32 {
        384_000
    }
    fn write_dsd_bytes(&mut self, _bytes: &[u8], _channels: usize) -> CoreResult<usize> {
        Ok(0)
    }
    fn open_control_panel(&self, _device_id: Option<&str>) -> CoreResult<()> {
        Err(CoreError::Unsupported(
            "control panel not supported by this backend".into(),
        ))
    }
    fn pause(&mut self) {}
    fn resume(&mut self) {}
    fn set_muted(&mut self, _muted: bool) {}
    fn drain(&mut self);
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
