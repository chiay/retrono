use super::{CoreAudioDeviceEntry, build_coreaudio_device_list, parse_coreaudio_device_id};
use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::macos_helpers::{
    audio_unit_from_device_id_uninitialized, find_matching_physical_format, get_audio_device_ids,
    get_audio_device_supports_scope, get_default_device_id, get_device_name, get_hogging_pid,
    set_device_physical_stream_format, set_device_sample_rate, toggle_hog_mode,
};
use coreaudio::audio_unit::render_callback::{self, ActionFlags, data};
use coreaudio::audio_unit::{AudioUnit, Element, IOType, SampleFormat, Scope, StreamFormat};
use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, OutputBackend, OutputConfig, OutputMode,
    SignalQuality, SignalStage,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub struct CoreAudioBackend {
    unit: Option<AudioUnit>,
    prod: Option<Producer<i32>>,
    ring_capacity: usize,
    sample_rate: u32,
    channels: usize,
    paused: Arc<AtomicBool>,
    is_dop: bool,
    hogged_device: Option<u32>,
}

impl Default for CoreAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CoreAudioBackend {
    pub fn new() -> Self {
        Self {
            unit: None,
            prod: None,
            ring_capacity: 0,
            sample_rate: 48_000,
            channels: 2,
            paused: Arc::new(AtomicBool::new(false)),
            is_dop: false,
            hogged_device: None,
        }
    }
}

fn fill_i32_from_ring(
    cons: &mut Consumer<i32>,
    dst: &mut [i32],
    channels: usize,
    is_dop: bool,
    dop_toggle: &mut bool,
) -> usize {
    let ch = channels.max(1);
    let avail = (cons.slots().min(dst.len()) / ch) * ch;
    let mut written = 0;
    if avail > 0 {
        if let Ok(chunk) = cons.read_chunk(avail) {
            let (s1, s2) = chunk.as_slices();
            let n1 = s1.len().min(dst.len());
            dst[..n1].copy_from_slice(&s1[..n1]);
            written += n1;
            let rem = dst.len() - written;
            let n2 = s2.len().min(rem);
            if n2 > 0 {
                dst[written..written + n2].copy_from_slice(&s2[..n2]);
                written += n2;
            }
            chunk.commit_all();
        }
        if is_dop && written >= ch {
            let top = ((dst[written - ch] as u32) >> 24) as u8;
            if top == 0x05 || top == 0xFA {
                *dop_toggle = top == 0x05;
            }
        }
    }
    if written < dst.len() {
        if is_dop {
            let start_f = written / ch;
            let end_f = dst.len() / ch;
            for f in start_f..end_f {
                let marker: u32 = if *dop_toggle { 0xFA } else { 0x05 };
                *dop_toggle = !*dop_toggle;
                let word = (((marker << 16) | 0x6969) << 8) as i32;
                let base = f * ch;
                dst[base..base + ch].fill(word);
            }
        } else {
            dst[written..].fill(0);
        }
    }
    written
}

fn fill_f32_from_ring(cons: &mut Consumer<i32>, dst: &mut [f32], channels: usize) -> usize {
    const INV_I32_MAX: f32 = 1.0 / (i32::MAX as f32 + 1.0);
    let ch = channels.max(1);
    let avail = (cons.slots().min(dst.len()) / ch) * ch;
    if avail == 0 {
        dst.fill(0.0);
        return 0;
    }
    let mut written = 0;
    if let Ok(chunk) = cons.read_chunk(avail) {
        let (s1, s2) = chunk.as_slices();
        let n1 = s1.len().min(dst.len());
        for (out, &s) in dst[..n1].iter_mut().zip(&s1[..n1]) {
            *out = s as f32 * INV_I32_MAX;
        }
        written += n1;
        let rem = dst.len() - written;
        let n2 = s2.len().min(rem);
        if n2 > 0 {
            for (out, &s) in dst[written..written + n2].iter_mut().zip(&s2[..n2]) {
                *out = s as f32 * INV_I32_MAX;
            }
            written += n2;
        }
        chunk.commit_all();
    }
    if written < dst.len() {
        dst[written..].fill(0.0);
    }
    written
}

fn try_configure_i32(
    unit: &mut AudioUnit,
    format: AudioFormat,
    cons: Consumer<i32>,
    paused: Arc<AtomicBool>,
    is_dop: bool,
) -> Result<(), Consumer<i32>> {
    let stream_fmt = StreamFormat {
        sample_rate: format.sample_rate as f64,
        sample_format: SampleFormat::I32,
        flags: LinearPcmFlags::IS_SIGNED_INTEGER | LinearPcmFlags::IS_PACKED,
        channels: format.channels as u32,
    };
    if unit
        .set_stream_format(stream_fmt, Scope::Input, Element::Output)
        .is_err()
    {
        return Err(cons);
    }
    let ch = format.channels.max(1) as usize;
    let mut cons_opt = Some(cons);
    let mut dop_toggle = false;
    let res = {
        let mut cons_cb = cons_opt.take().unwrap();
        unit.set_render_callback(move |args: render_callback::Args<data::Interleaved<i32>>| {
            let mut flags = args.flags;
            if paused.load(Ordering::Acquire) {
                if is_dop {
                    let end_f = args.data.buffer.len() / ch;
                    for f in 0..end_f {
                        let marker: u32 = if dop_toggle { 0xFA } else { 0x05 };
                        dop_toggle = !dop_toggle;
                        let word = (((marker << 16) | 0x6969) << 8) as i32;
                        let base = f * ch;
                        args.data.buffer[base..base + ch].fill(word);
                    }
                } else {
                    args.data.buffer.fill(0);
                    flags.insert(ActionFlags::OUTPUT_IS_SILENCE);
                }
                return Ok(());
            }
            let read = fill_i32_from_ring(&mut cons_cb, args.data.buffer, ch, is_dop, &mut dop_toggle);
            if read == 0 && !is_dop {
                flags.insert(ActionFlags::OUTPUT_IS_SILENCE);
            }
            Ok(())
        })
    };
    if res.is_err() {
        // On failure we cannot recover cons from the moved closure; caller recreates ring if needed.
        let (_, fresh_cons) = RingBuffer::<i32>::new(1);
        return Err(fresh_cons);
    }
    Ok(())
}

impl OutputBackend for CoreAudioBackend {
    fn name(&self) -> &'static str {
        "CoreAudio"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        let default_id = get_default_device_id(false);
        let mut entries = Vec::new();
        if let Ok(ids) = get_audio_device_ids() {
            for id in ids {
                if !get_audio_device_supports_scope(id, Scope::Output).unwrap_or(false) {
                    continue;
                }
                let name = get_device_name(id).unwrap_or_else(|_| format!("CoreAudio Device {id}"));
                entries.push(CoreAudioDeviceEntry {
                    device_id: id,
                    name,
                    is_default: default_id == Some(id),
                });
            }
        }
        Ok(build_coreaudio_device_list(&entries))
    }

    fn set_dop_mode(&mut self, is_dop: bool) {
        self.is_dop = is_dop;
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();

        let available_ids = get_audio_device_ids().unwrap_or_default();
        let requested_id = parse_coreaudio_device_id(config.device_id.as_deref());
        let dev_id = requested_id
            .filter(|id| available_ids.contains(id))
            .or_else(|| get_default_device_id(false));
        let mut dev_name = dev_id
            .and_then(|id| get_device_name(id).ok())
            .unwrap_or_else(|| "System Default Output".into());

        let mut hogged = false;
        let mut rate_matched = false;
        let mut phys_matched = false;
        if config.mode == OutputMode::Exclusive {
            if let Some(id) = dev_id {
                if get_hogging_pid(id).ok() == Some(-1) {
                    if let Ok(owner) = toggle_hog_mode(id) {
                        if owner == std::process::id() as i32 {
                            self.hogged_device = Some(id);
                            hogged = true;
                        }
                    }
                }
                rate_matched = set_device_sample_rate(id, format.sample_rate as f64).is_ok();
                if rate_matched {
                    // Allow async macOS USB DAC clock switch to settle before initializing AudioUnit.
                    std::thread::sleep(Duration::from_millis(50));
                }
                let target_phys = StreamFormat {
                    sample_rate: format.sample_rate as f64,
                    sample_format: if format.bit_depth <= 16 {
                        SampleFormat::I16
                    } else {
                        SampleFormat::I32
                    },
                    flags: LinearPcmFlags::IS_SIGNED_INTEGER | LinearPcmFlags::IS_PACKED,
                    channels: format.channels as u32,
                };
                if let Some(asbd) = find_matching_physical_format(id, target_phys) {
                    phys_matched = set_device_physical_stream_format(id, asbd).is_ok();
                }
            }
        }

        let mut unit = match dev_id {
            Some(id) => match audio_unit_from_device_id_uninitialized(id, false) {
                Ok(u) => u,
                Err(e) => {
                    if config.mode == OutputMode::Exclusive || self.is_dop {
                        if let Some(hid) = self.hogged_device.take() {
                            if get_hogging_pid(hid).ok() == Some(std::process::id() as i32) {
                                let _ = toggle_hog_mode(hid);
                            }
                        }
                        return Err(CoreError::Backend(format!(
                            "CoreAudio Exclusive open failed ({dev_name}): {e}"
                        )));
                    }
                    // Fell back to System Default Output: clear flags from the requested device.
                    if let Some(hid) = self.hogged_device.take() {
                        if get_hogging_pid(hid).ok() == Some(std::process::id() as i32) {
                            let _ = toggle_hog_mode(hid);
                        }
                    }
                    hogged = false;
                    rate_matched = false;
                    phys_matched = false;
                    dev_name = "System Default Output".into();
                    AudioUnit::new_uninitialized(IOType::DefaultOutput)
                        .map_err(|e2| CoreError::Backend(format!("CoreAudio AudioUnit: {e2}")))?
                }
            },
            None => AudioUnit::new_uninitialized(IOType::DefaultOutput)
                .map_err(|e| CoreError::Backend(format!("CoreAudio AudioUnit: {e}")))?,
        };

        let ch = format.channels.max(1) as usize;
        let ring_capacity = ((format.sample_rate as usize / 4) * ch).clamp(8_192, 262_144);
        let (prod_i32, cons_i32) = RingBuffer::<i32>::new(ring_capacity);
        self.paused.store(false, Ordering::Release);

        let (active_prod, is_integer_stream) =
            match try_configure_i32(&mut unit, format, cons_i32, self.paused.clone(), self.is_dop) {
                Ok(()) => (prod_i32, true),
                Err(_) if self.is_dop => {
                    return Err(CoreError::Backend(
                        "CoreAudio DoP requires integer PCM AudioUnit format (float fallback forbidden)".into(),
                    ));
                }
                Err(_) => {
                    let (prod_f32, mut cons_f32) = RingBuffer::<i32>::new(ring_capacity);
                    let f32_fmt = StreamFormat {
                        sample_rate: format.sample_rate as f64,
                        sample_format: SampleFormat::F32,
                        flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
                        channels: format.channels as u32,
                    };
                    unit.set_stream_format(f32_fmt, Scope::Input, Element::Output)
                        .map_err(|e| CoreError::Backend(format!("CoreAudio stream format: {e}")))?;
                    let paused_cb = self.paused.clone();
                    unit.set_render_callback(
                        move |args: render_callback::Args<data::Interleaved<f32>>| {
                            let mut flags = args.flags;
                            if paused_cb.load(Ordering::Acquire) {
                                args.data.buffer.fill(0.0);
                                flags.insert(ActionFlags::OUTPUT_IS_SILENCE);
                                return Ok(());
                            }
                            let read = fill_f32_from_ring(&mut cons_f32, args.data.buffer, ch);
                            if read == 0 {
                                flags.insert(ActionFlags::OUTPUT_IS_SILENCE);
                            }
                            Ok(())
                        },
                    )
                    .map_err(|e| CoreError::Backend(format!("CoreAudio callback: {e}")))?;
                    (prod_f32, false)
                }
            };

        unit.initialize()
            .map_err(|e| CoreError::Backend(format!("CoreAudio initialize: {e}")))?;
        unit.start()
            .map_err(|e| CoreError::Backend(format!("CoreAudio start: {e}")))?;

        self.unit = Some(unit);
        self.prod = Some(active_prod);
        self.ring_capacity = ring_capacity;
        self.sample_rate = format.sample_rate.max(1);
        self.channels = ch;

        let is_lossless = hogged && rate_matched && is_integer_stream && phys_matched;
        let fmt_label = if is_integer_stream { "Int32" } else { "Float32" };
        Ok(SignalStage {
            name: if hogged {
                "CoreAudio Hog Mode".into()
            } else {
                "CoreAudio Shared".into()
            },
            detail: format!("{dev_name} · {fmt_label}/{}/{} Hz", format.bit_depth, format.sample_rate),
            quality: if is_lossless {
                SignalQuality::Lossless
            } else {
                SignalQuality::HighQuality
            },
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        if self.paused.load(Ordering::Acquire) {
            return Ok(0);
        }
        let Some(prod) = self.prod.as_mut() else {
            return Ok(0);
        };
        let ch = channels.max(1);
        let free = prod.slots();
        let to_write = samples.len().min(free);
        let aligned = to_write - (to_write % ch);
        if aligned == 0 {
            return Ok(0);
        }
        if let Ok(mut chunk) = prod.write_chunk(aligned) {
            let (s1, s2) = chunk.as_mut_slices();
            let n1 = s1.len().min(aligned);
            s1[..n1].copy_from_slice(&samples[..n1]);
            let rem = aligned - n1;
            if rem > 0 {
                s2[..rem].copy_from_slice(&samples[n1..aligned]);
            }
            chunk.commit_all();
            return Ok(aligned / ch);
        }
        Ok(0)
    }

    fn pause(&mut self) {
        self.paused.store(true, Ordering::Release);
        if let Some(unit) = self.unit.as_mut() {
            let _ = unit.stop();
        }
    }

    fn resume(&mut self) {
        self.paused.store(false, Ordering::Release);
        if let Some(unit) = self.unit.as_mut() {
            let _ = unit.start();
        }
    }

    fn drain(&mut self) {
        if self.paused.load(Ordering::Acquire) {
            if let Some(unit) = self.unit.as_mut() {
                let _ = unit.stop();
            }
            return;
        }
        if let Some(prod) = self.prod.as_ref() {
            let sr = self.sample_rate.max(1) as u64;
            let ch = self.channels.max(1) as u64;
            let ring_ms = ((self.ring_capacity as u64 * 1000) / (sr * ch)).saturating_add(500);
            let deadline = Instant::now() + Duration::from_millis(ring_ms);
            while prod.slots() < self.ring_capacity && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        // Allow the final CoreAudio HAL IOProc buffer to finish playing out before stopping.
        std::thread::sleep(Duration::from_millis(60));
        if let Some(unit) = self.unit.as_mut() {
            let _ = unit.stop();
        }
    }

    fn close(&mut self) {
        if let Some(mut unit) = self.unit.take() {
            let _ = unit.stop();
        }
        self.prod = None;
        self.ring_capacity = 0;
        self.paused.store(false, Ordering::Release);
        if let Some(dev_id) = self.hogged_device.take() {
            if get_hogging_pid(dev_id).ok() == Some(std::process::id() as i32) {
                let _ = toggle_hog_mode(dev_id);
            }
        }
    }
}

impl Drop for CoreAudioBackend {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coreaudio_list_devices_returns_at_least_one_entry() {
        let devices = CoreAudioBackend::new().list_devices().unwrap();
        assert!(!devices.is_empty());
    }
}
