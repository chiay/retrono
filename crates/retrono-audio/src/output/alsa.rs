use super::{AlsaHwEntry, alsa_open_candidates, build_alsa_device_list};
use alsa::card::Iter as CardIter;
use alsa::ctl::{Ctl, PcmDeviceIter};
use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::{Direction, ValueOr};
use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, OutputBackend, OutputConfig, SignalQuality,
    SignalStage,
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

fn enumerate_hw_playback_devices() -> Vec<AlsaHwEntry> {
    let mut entries = Vec::new();
    for card_res in CardIter::new() {
        let Ok(card) = card_res else {
            continue;
        };
        let card_index = card.get_index();
        let card_name = card.get_name().unwrap_or_default();
        let Ok(ctl) = Ctl::from_card(&card, false) else {
            continue;
        };
        for dev_res in PcmDeviceIter::new(&ctl) {
            let Ok(device_index) = dev_res else {
                break;
            };
            let Ok(info) = ctl.pcm_info(device_index, 0, Direction::Playback) else {
                continue;
            };
            let pcm_name = info.get_name().unwrap_or_default().to_string();
            entries.push(AlsaHwEntry {
                card_index,
                device_index,
                card_name: card_name.clone(),
                pcm_name,
            });
        }
    }
    entries
}

fn try_open_pcm(device_id: &str, format: AudioFormat) -> CoreResult<PCM> {
    let pcm = PCM::new(device_id, Direction::Playback, false)
        .map_err(|e| CoreError::Backend(format!("ALSA open {device_id}: {e}")))?;
    {
        let hwp = HwParams::any(&pcm)
            .map_err(|e| CoreError::Backend(format!("ALSA HwParams ({device_id}): {e}")))?;
        hwp.set_channels(format.channels as u32)
            .map_err(|e| CoreError::Backend(format!("ALSA channels ({device_id}): {e}")))?;
        hwp.set_rate(format.sample_rate, ValueOr::Nearest)
            .map_err(|e| CoreError::Backend(format!("ALSA rate ({device_id}): {e}")))?;
        hwp.set_format(Format::s32())
            .map_err(|e| CoreError::Backend(format!("ALSA format ({device_id}): {e}")))?;
        hwp.set_access(Access::RWInterleaved)
            .map_err(|e| CoreError::Backend(format!("ALSA access ({device_id}): {e}")))?;
        pcm.hw_params(&hwp)
            .map_err(|e| CoreError::Backend(format!("ALSA apply hw_params ({device_id}): {e}")))?;
    }
    Ok(pcm)
}

impl OutputBackend for AlsaBackend {
    fn name(&self) -> &'static str {
        "ALSA"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(build_alsa_device_list(&enumerate_hw_playback_devices()))
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();
        let enumerated = self.list_devices().unwrap_or_default();
        let candidates = alsa_open_candidates(config.device_id.as_deref(), config.mode, &enumerated);
        let mut last_err: Option<CoreError> = None;
        let mut opened: Option<(PCM, String)> = None;

        for id in candidates {
            match try_open_pcm(&id, format) {
                Ok(pcm) => {
                    opened = Some((pcm, id));
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }

        let (pcm, used_id) = opened
            .ok_or_else(|| last_err.unwrap_or_else(|| CoreError::Backend("ALSA open failed".into())))?;
        self.pcm = Some(pcm);

        let (stage_name, quality) = if used_id.starts_with("hw:") {
            ("ALSA Direct (hw:)", SignalQuality::Lossless)
        } else if used_id.starts_with("plughw:") {
            ("ALSA Plug (plughw:)", SignalQuality::HighQuality)
        } else {
            ("ALSA Shared / PipeWire", SignalQuality::HighQuality)
        };
        Ok(SignalStage {
            name: stage_name.into(),
            detail: format!("{used_id} · 32-bit/{} Hz", format.sample_rate),
            quality,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alsa_list_devices_always_includes_default() {
        let devices = AlsaBackend::new().list_devices().unwrap();
        assert!(devices.iter().any(|d| d.id == "default" && d.is_default));
    }
}
