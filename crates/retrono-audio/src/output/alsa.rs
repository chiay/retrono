use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::{Direction, ValueOr};
use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, OutputBackend, OutputConfig, OutputMode,
    SignalQuality, SignalStage,
};

pub struct AlsaBackend {
    pcm: Option<PCM>,
    staging: Vec<i32>,
}

impl Default for AlsaBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AlsaBackend {
    pub fn new() -> Self {
        Self {
            pcm: None,
            staging: Vec::new(),
        }
    }
}

impl OutputBackend for AlsaBackend {
    fn name(&self) -> &'static str {
        "ALSA"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(vec![
            DeviceInfo {
                id: "hw:0,0".into(),
                name: "ALSA Hardware (hw:0,0)".into(),
                is_default: false,
                backend: "ALSA".into(),
                supports_exclusive: true,
                supports_control_panel: false,
            },
            DeviceInfo {
                id: "default".into(),
                name: "ALSA Default".into(),
                is_default: true,
                backend: "ALSA".into(),
                supports_exclusive: false,
                supports_control_panel: false,
            },
        ])
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();
        let requested = config.device_id.as_deref().unwrap_or(if config.mode == OutputMode::Exclusive {
            "hw:0,0"
        } else {
            "default"
        });
        let (pcm, used_id) = match PCM::new(requested, Direction::Playback, false) {
            Ok(p) => (p, requested),
            Err(_) if requested != "default" => (
                PCM::new("default", Direction::Playback, false)
                    .map_err(|e| CoreError::Backend(format!("ALSA open default: {e}")))?,
                "default",
            ),
            Err(e) => return Err(CoreError::Backend(format!("ALSA open {requested}: {e}"))),
        };

        {
            let hwp = HwParams::any(&pcm)
                .map_err(|e| CoreError::Backend(format!("ALSA HwParams: {e}")))?;
            hwp.set_channels(format.channels as u32)
                .map_err(|e| CoreError::Backend(format!("ALSA channels: {e}")))?;
            hwp.set_rate(format.sample_rate, ValueOr::Nearest)
                .map_err(|e| CoreError::Backend(format!("ALSA rate: {e}")))?;
            hwp.set_format(Format::s32())
                .map_err(|e| CoreError::Backend(format!("ALSA format: {e}")))?;
            hwp.set_access(Access::RWInterleaved)
                .map_err(|e| CoreError::Backend(format!("ALSA access: {e}")))?;
            pcm.hw_params(&hwp)
                .map_err(|e| CoreError::Backend(format!("ALSA apply hw_params: {e}")))?;
        }
        self.pcm = Some(pcm);

        let is_excl = used_id.starts_with("hw:");
        Ok(SignalStage {
            name: if is_excl {
                "ALSA Direct (hw:)".into()
            } else {
                "ALSA Shared / PipeWire".into()
            },
            detail: format!("{used_id} · 32-bit/{} Hz", format.sample_rate),
            quality: if is_excl {
                SignalQuality::Lossless
            } else {
                SignalQuality::HighQuality
            },
        })
    }

    fn write_i32(&mut self, samples: &[i32], _channels: usize) -> CoreResult<usize> {
        let Some(pcm) = self.pcm.as_ref() else {
            return Ok(0);
        };
        let io = pcm
            .io_i32()
            .map_err(|e| CoreError::Backend(format!("ALSA io_i32: {e}")))?;
        if self.staging.len() < samples.len() {
            self.staging.resize(samples.len(), 0);
        }
        self.staging[..samples.len()].copy_from_slice(samples);
        match io.writei(&self.staging[..samples.len()]) {
            Ok(written) => Ok(written),
            Err(err) if err.errno() == 32 => {
                // Recover from ALSA buffer underrun (EPIPE).
                let _ = pcm.prepare();
                io.writei(&self.staging[..samples.len()])
                    .map_err(|e| CoreError::Backend(format!("ALSA writei retry: {e}")))
            }
            Err(e) => Err(CoreError::Backend(format!("ALSA writei: {e}"))),
        }
    }

    fn pause(&mut self) {
        if let Some(pcm) = self.pcm.as_ref() {
            let _ = pcm.pause(true);
        }
    }

    fn resume(&mut self) {
        if let Some(pcm) = self.pcm.as_ref() {
            let _ = pcm.pause(false);
        }
    }

    fn drain(&mut self) {
        if let Some(pcm) = self.pcm.as_ref() {
            let _ = pcm.drain();
        }
    }

    fn close(&mut self) {
        self.pcm = None;
    }
}
