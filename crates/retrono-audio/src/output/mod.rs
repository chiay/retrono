#[cfg(target_os = "windows")]
pub mod asio;
#[cfg(target_os = "linux")]
pub mod alsa;
#[cfg(target_os = "macos")]
pub mod coreaudio;
#[cfg(target_os = "windows")]
pub mod wasapi;
#[cfg(target_os = "windows")]
pub mod windows;

use retrono_core::{
    AudioFormat, CoreResult, DeviceInfo, OutputBackend, OutputConfig, OutputMode, SignalQuality,
    SignalStage,
};
use std::sync::{Arc, Mutex};

pub fn default_backend() -> Box<dyn OutputBackend> {
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsMultiBackend::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(coreaudio::CoreAudioBackend::new())
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(alsa::AlsaBackend::new())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Box::new(LoopbackSink::new().0)
    }
}

/// In-memory capture backend for bit-exact SHA-256 verification tests.
#[derive(Clone)]
pub struct LoopbackSink {
    captured: Arc<Mutex<Vec<i32>>>,
    format: Option<AudioFormat>,
}

#[derive(Clone)]
pub struct LoopbackHandle(Arc<Mutex<Vec<i32>>>);

impl LoopbackHandle {
    pub fn samples(&self) -> Vec<i32> {
        self.0.lock().unwrap().clone()
    }
}

impl LoopbackSink {
    pub fn new() -> (Self, LoopbackHandle) {
        let buf = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                captured: buf.clone(),
                format: None,
            },
            LoopbackHandle(buf),
        )
    }
}

impl OutputBackend for LoopbackSink {
    fn name(&self) -> &'static str {
        "Loopback"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            id: "loopback".into(),
            name: "Loopback Capture".into(),
            is_default: true,
            backend: "Loopback".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        }])
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.format = Some(format);
        let is_excl = config.mode == OutputMode::Exclusive;
        Ok(SignalStage {
            name: "Loopback Sink".into(),
            detail: format!("{} · Bit-exact capture", format.display_badge()),
            quality: if is_excl {
                SignalQuality::Lossless
            } else {
                SignalQuality::HighQuality
            },
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        self.captured.lock().unwrap().extend_from_slice(samples);
        Ok(samples.len() / channels.max(1))
    }

    fn drain(&mut self) {}

    fn close(&mut self) {}
}
