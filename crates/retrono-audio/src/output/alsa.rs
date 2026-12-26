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
    alsa_format: Format,
    valid_bits: u16,
    actual_rate: u32,
    can_pause: bool,
    is_dop: bool,
    i32_staging: Vec<i32>,
    i16_staging: Vec<i16>,
    byte_staging: Vec<u8>,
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
            alsa_format: Format::s32(),
            valid_bits: 32,
            actual_rate: 48_000,
            can_pause: false,
            is_dop: false,
            i32_staging: Vec::new(),
            i16_staging: Vec::new(),
            byte_staging: Vec::new(),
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

fn alsa_format_candidates(bit_depth: u8) -> [(Format, u16); 4] {
    match bit_depth {
        1..=16 => [
            (Format::s16(), 16),
            (Format::s24_3(), 24),
            (Format::s24(), 24),
            (Format::s32(), 32),
        ],
        17..=24 => [
            (Format::s24_3(), 24),
            (Format::s24(), 24),
            (Format::s32(), 32),
            (Format::s16(), 16),
        ],
        _ => [
            (Format::s32(), 32),
            (Format::s24_3(), 24),
            (Format::s24(), 24),
            (Format::s16(), 16),
        ],
    }
}

fn try_open_pcm(
    device_id: &str,
    format: AudioFormat,
    is_dop: bool,
) -> CoreResult<(PCM, Format, u16, u32, bool)> {
    let pcm = PCM::new(device_id, Direction::Playback, false)
        .map_err(|e| CoreError::Backend(format!("ALSA open {device_id}: {e}")))?;
    let (chosen_fmt, valid_bits, actual_rate, can_pause) = {
        let hwp = HwParams::any(&pcm)
            .map_err(|e| CoreError::Backend(format!("ALSA HwParams ({device_id}): {e}")))?;
        hwp.set_channels(format.channels as u32)
            .map_err(|e| CoreError::Backend(format!("ALSA channels ({device_id}): {e}")))?;
        hwp.set_rate_near(format.sample_rate, ValueOr::Nearest)
            .map_err(|e| CoreError::Backend(format!("ALSA rate ({device_id}): {e}")))?;
        let actual_rate = hwp
            .get_rate()
            .map_err(|e| CoreError::Backend(format!("ALSA get_rate ({device_id}): {e}")))?;
        if (device_id.starts_with("hw:") || is_dop) && actual_rate != format.sample_rate {
            return Err(CoreError::Backend(format!(
                "ALSA device {device_id} rate {actual_rate} Hz != requested {} Hz",
                format.sample_rate
            )));
        }
        let mut negotiated = None;
        for (cand, bits) in alsa_format_candidates(format.bit_depth) {
            if is_dop && bits < 24 {
                continue;
            }
            if hwp.set_format(cand).is_ok() {
                negotiated = Some((cand, bits));
                break;
            }
        }
        let (chosen_fmt, valid_bits) = negotiated
            .ok_or_else(|| CoreError::Backend(format!("ALSA no supported PCM format ({device_id})")))?;
        let _ = hwp.set_buffer_time_near(100_000, ValueOr::Nearest);
        let _ = hwp.set_period_time_near(20_000, ValueOr::Nearest);
        hwp.set_access(Access::RWInterleaved)
            .map_err(|e| CoreError::Backend(format!("ALSA access ({device_id}): {e}")))?;
        let can_pause = hwp.can_pause();
        pcm.hw_params(&hwp)
            .map_err(|e| CoreError::Backend(format!("ALSA apply hw_params ({device_id}): {e}")))?;
        (chosen_fmt, valid_bits, actual_rate, can_pause)
    };
    Ok((pcm, chosen_fmt, valid_bits, actual_rate, can_pause))
}

fn recover_alsa_write_err(pcm: &PCM, err: alsa::Error) -> bool {
    match err.errno().abs() {
        4 => true, // EINTR
        32 => pcm.prepare().is_ok(), // EPIPE (xrun)
        86 => {
            // ESTRPIPE (suspend/resume)
            for _ in 0..20 {
                match pcm.resume() {
                    Ok(()) => return true,
                    Err(e) if e.errno().abs() == 11 => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
            pcm.prepare().is_ok()
        }
        _ => false,
    }
}

impl OutputBackend for AlsaBackend {
    fn name(&self) -> &'static str {
        "ALSA"
    }

    fn set_dop_mode(&mut self, is_dop: bool) {
        self.is_dop = is_dop;
    }

    fn negotiated_valid_bits(&self) -> Option<u8> {
        Some(self.valid_bits.min(u8::MAX as u16) as u8)
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(build_alsa_device_list(&enumerate_hw_playback_devices()))
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();
        let enumerated = self.list_devices().unwrap_or_default();
        let candidates = alsa_open_candidates(config.device_id.as_deref(), config.mode, &enumerated);
        let mut last_err: Option<CoreError> = None;
        let mut opened: Option<((PCM, Format, u16, u32, bool), String)> = None;

        for id in candidates {
            match try_open_pcm(&id, format, self.is_dop) {
                Ok(res) => {
                    opened = Some((res, id));
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }

        let ((pcm, alsa_format, valid_bits, actual_rate, can_pause), used_id) = opened
            .ok_or_else(|| last_err.unwrap_or_else(|| CoreError::Backend("ALSA open failed".into())))?;
        self.pcm = Some(pcm);
        self.alsa_format = alsa_format;
        self.valid_bits = valid_bits;
        self.actual_rate = actual_rate;
        self.can_pause = can_pause;

        let is_lossless = used_id.starts_with("hw:")
            && actual_rate == format.sample_rate
            && valid_bits >= format.bit_depth as u16;
        let (stage_name, quality) = if used_id.starts_with("hw:") {
            (
                "ALSA Direct (hw:)",
                if is_lossless {
                    SignalQuality::Lossless
                } else {
                    SignalQuality::HighQuality
                },
            )
        } else if used_id.starts_with("plughw:") {
            ("ALSA Plug (plughw:)", SignalQuality::HighQuality)
        } else {
            ("ALSA Shared / PipeWire", SignalQuality::HighQuality)
        };
        Ok(SignalStage {
            name: stage_name.into(),
            detail: format!("{used_id} · {valid_bits}-bit/{actual_rate} Hz"),
            quality,
        })
    }

    fn write_i32(&mut self, samples: &[i32], _channels: usize) -> CoreResult<usize> {
        let Some(pcm) = self.pcm.as_ref() else {
            return Ok(0);
        };
        match self.alsa_format {
            Format::S32LE => {
                let io = pcm
                    .io_i32()
                    .map_err(|e| CoreError::Backend(format!("ALSA io_i32: {e}")))?;
                for attempt in 0..3 {
                    match io.writei(samples) {
                        Ok(n) => return Ok(n),
                        Err(e) if attempt < 2 && recover_alsa_write_err(pcm, e) => continue,
                        Err(e) => return Err(CoreError::Backend(format!("ALSA writei: {e}"))),
                    }
                }
            }
            Format::S24LE => {
                self.i32_staging.clear();
                self.i32_staging.extend(samples.iter().map(|&s| s >> 8));
                let io = pcm
                    .io_i32_s24()
                    .map_err(|e| CoreError::Backend(format!("ALSA io_i32_s24: {e}")))?;
                for attempt in 0..3 {
                    match io.writei(&self.i32_staging) {
                        Ok(n) => return Ok(n),
                        Err(e) if attempt < 2 && recover_alsa_write_err(pcm, e) => continue,
                        Err(e) => return Err(CoreError::Backend(format!("ALSA writei s24: {e}"))),
                    }
                }
            }
            Format::S243LE => {
                self.byte_staging.clear();
                self.byte_staging.reserve(samples.len() * 3);
                for &s in samples {
                    self.byte_staging.extend_from_slice(&s.to_le_bytes()[1..4]);
                }
                let io = pcm.io_bytes();
                for attempt in 0..3 {
                    match io.writei(&self.byte_staging) {
                        Ok(n) => return Ok(n),
                        Err(e) if attempt < 2 && recover_alsa_write_err(pcm, e) => continue,
                        Err(e) => return Err(CoreError::Backend(format!("ALSA writei s24_3: {e}"))),
                    }
                }
            }
            Format::S16LE => {
                self.i16_staging.clear();
                self.i16_staging
                    .extend(samples.iter().map(|&s| (s >> 16) as i16));
                let io = pcm
                    .io_i16()
                    .map_err(|e| CoreError::Backend(format!("ALSA io_i16: {e}")))?;
                for attempt in 0..3 {
                    match io.writei(&self.i16_staging) {
                        Ok(n) => return Ok(n),
                        Err(e) if attempt < 2 && recover_alsa_write_err(pcm, e) => continue,
                        Err(e) => return Err(CoreError::Backend(format!("ALSA writei s16: {e}"))),
                    }
                }
            }
            other => {
                return Err(CoreError::Backend(format!(
                    "ALSA unsupported negotiated format: {other}"
                )));
            }
        }
        Ok(0)
    }

    fn pause(&mut self) {
        if self.can_pause {
            if let Some(pcm) = self.pcm.as_ref() {
                let _ = pcm.pause(true);
            }
        }
    }

    fn resume(&mut self) {
        if self.can_pause {
            if let Some(pcm) = self.pcm.as_ref() {
                let _ = pcm.pause(false);
            }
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
