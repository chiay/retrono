use super::asio::AsioBackend;
use super::wasapi::WasapiBackend;
use retrono_core::{AudioFormat, CoreResult, DeviceInfo, OutputBackend, OutputConfig, SignalStage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveWinBackend {
    Wasapi,
    Asio,
}

/// Unified Windows output backend enumerating WASAPI and ASIO drivers side by side.
pub struct WindowsMultiBackend {
    wasapi: WasapiBackend,
    asio: AsioBackend,
    active: ActiveWinBackend,
}

impl Default for WindowsMultiBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsMultiBackend {
    pub fn new() -> Self {
        Self {
            wasapi: WasapiBackend::new(),
            asio: AsioBackend::new(),
            active: ActiveWinBackend::Wasapi,
        }
    }
}

impl OutputBackend for WindowsMultiBackend {
    fn name(&self) -> &'static str {
        match self.active {
            ActiveWinBackend::Wasapi => self.wasapi.name(),
            ActiveWinBackend::Asio => self.asio.name(),
        }
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        let mut out = self.wasapi.list_devices().unwrap_or_default();
        if let Ok(asio_devs) = self.asio.list_devices() {
            out.extend(asio_devs);
        }
        Ok(out)
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        let use_asio = config
            .device_id
            .as_deref()
            .is_some_and(AsioBackend::is_asio_id);
        if use_asio {
            self.wasapi.close();
            self.active = ActiveWinBackend::Asio;
            self.asio.open(format, config)
        } else {
            self.asio.close();
            self.active = ActiveWinBackend::Wasapi;
            self.wasapi.open(format, config)
        }
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        match self.active {
            ActiveWinBackend::Wasapi => self.wasapi.write_i32(samples, channels),
            ActiveWinBackend::Asio => self.asio.write_i32(samples, channels),
        }
    }

    fn supports_native_dsd(&self) -> bool {
        match self.active {
            ActiveWinBackend::Wasapi => false,
            ActiveWinBackend::Asio => self.asio.supports_native_dsd(),
        }
    }

    fn set_dop_mode(&mut self, is_dop: bool) {
        self.wasapi.set_dop_mode(is_dop);
        self.asio.set_dop_mode(is_dop);
    }

    fn negotiated_valid_bits(&self) -> Option<u8> {
        match self.active {
            ActiveWinBackend::Wasapi => self.wasapi.negotiated_valid_bits(),
            ActiveWinBackend::Asio => self.asio.negotiated_valid_bits(),
        }
    }

    fn max_sample_rate(&self) -> u32 {
        match self.active {
            ActiveWinBackend::Wasapi => self.wasapi.max_sample_rate(),
            ActiveWinBackend::Asio => self.asio.max_sample_rate(),
        }
    }

    fn write_dsd_bytes(&mut self, bytes: &[u8], channels: usize) -> CoreResult<usize> {
        match self.active {
            ActiveWinBackend::Wasapi => Ok(0),
            ActiveWinBackend::Asio => self.asio.write_dsd_bytes(bytes, channels),
        }
    }

    fn open_control_panel(&self, device_id: Option<&str>) -> CoreResult<()> {
        if device_id.is_some_and(AsioBackend::is_asio_id)
            || self.active == ActiveWinBackend::Asio
        {
            self.asio.open_control_panel(device_id)
        } else {
            self.wasapi.open_control_panel(device_id)
        }
    }

    fn pause(&mut self) {
        match self.active {
            ActiveWinBackend::Wasapi => self.wasapi.pause(),
            ActiveWinBackend::Asio => self.asio.pause(),
        }
    }

    fn resume(&mut self) {
        match self.active {
            ActiveWinBackend::Wasapi => self.wasapi.resume(),
            ActiveWinBackend::Asio => self.asio.resume(),
        }
    }

    fn drain(&mut self) {
        match self.active {
            ActiveWinBackend::Wasapi => self.wasapi.drain(),
            ActiveWinBackend::Asio => self.asio.drain(),
        }
    }

    fn close(&mut self) {
        self.wasapi.close();
        self.asio.close();
    }
}
