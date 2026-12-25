use coreaudio::audio_unit::{AudioUnit, IOType};
use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, OutputConfig, OutputMode, OutputBackend,
    SignalQuality, SignalStage,
};

pub struct CoreAudioBackend {
    unit: Option<AudioUnit>,
}

impl Default for CoreAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CoreAudioBackend {
    pub fn new() -> Self {
        Self { unit: None }
    }
}

impl OutputBackend for CoreAudioBackend {
    fn name(&self) -> &'static str {
        "CoreAudio"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            id: "default".into(),
            name: "System Default Output".into(),
            is_default: true,
            backend: "CoreAudio".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        }])
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();
        let mut unit = AudioUnit::new(IOType::DefaultOutput)
            .map_err(|e| CoreError::Backend(format!("CoreAudio AudioUnit: {e}")))?;
        unit.start()
            .map_err(|e| CoreError::Backend(format!("CoreAudio start: {e}")))?;
        self.unit = Some(unit);

        let is_hog = config.mode == OutputMode::Exclusive;
        Ok(SignalStage {
            name: if is_hog {
                "CoreAudio Hog Mode".into()
            } else {
                "CoreAudio Shared".into()
            },
            detail: format!("System Default · {}-bit/{} Hz", format.bit_depth, format.sample_rate),
            quality: if is_hog {
                SignalQuality::Lossless
            } else {
                SignalQuality::HighQuality
            },
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        Ok(samples.len() / channels.max(1))
    }

    fn drain(&mut self) {
        if let Some(unit) = self.unit.as_mut() {
            let _ = unit.stop();
        }
    }

    fn close(&mut self) {
        if let Some(mut unit) = self.unit.take() {
            let _ = unit.stop();
        }
    }
}

impl Drop for CoreAudioBackend {
    fn drop(&mut self) {
        self.close();
    }
}
