use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, OutputBackend, OutputConfig, OutputMode,
    SampleEncoding, SignalQuality, SignalStage,
};
use std::time::{Duration, Instant};
use wasapi::{
    BufferFlags, Device, DeviceCollection, DeviceEnumerator, Direction, Handle, SampleType,
    ShareMode, StreamMode, WaveFormat, calculate_period_100ns, initialize_mta,
};

// AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED
const HR_BUFFER_SIZE_NOT_ALIGNED: i32 = 0x8889_0019_u32 as i32;
// RPC_E_CHANGED_MODE (thread already initialized as STA, safe to proceed)
const HR_RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32 as i32;

pub struct WasapiBackend {
    client: Option<wasapi::AudioClient>,
    render: Option<wasapi::AudioRenderClient>,
    event: Option<Handle>,
    bytes_per_sample: usize,
    is_float: bool,
    is_exclusive: bool,
    buf_frames: usize,
    sample_rate: u32,
    valid_bits: u16,
    channels: usize,
    pending_frames: usize,
    is_dop: bool,
    dop_pad_toggle: bool,
    staging: Vec<u8>,
}

// SAFETY: COM apartment is initialized MTA via `initialize_mta()`, and all calls run on the owning audio thread.
unsafe impl Send for WasapiBackend {}

impl Default for WasapiBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WasapiBackend {
    pub fn new() -> Self {
        Self {
            client: None,
            render: None,
            event: None,
            bytes_per_sample: 4,
            is_float: false,
            is_exclusive: false,
            buf_frames: 0,
            sample_rate: 48_000,
            valid_bits: 24,
            channels: 2,
            pending_frames: 0,
            is_dop: false,
            dop_pad_toggle: false,
            staging: Vec::new(),
        }
    }

    fn ensure_com() -> CoreResult<()> {
        match initialize_mta().ok() {
            Ok(()) => Ok(()),
            Err(err) if err.code().0 == HR_RPC_E_CHANGED_MODE => Ok(()),
            Err(err) => Err(CoreError::Backend(format!("COM init failed: {err}"))),
        }
    }

    fn find_device(device_id: Option<&str>) -> CoreResult<(Device, String)> {
        let enumerator = DeviceEnumerator::new()
            .map_err(|e| CoreError::Backend(format!("WASAPI enumerator: {e}")))?;
        let device = if let Some(id) = device_id {
            enumerator
                .get_device(id)
                .map_err(|e| CoreError::Backend(format!("WASAPI device not found: {e}")))?
        } else {
            enumerator
                .get_default_device(Direction::Render)
                .map_err(|e| CoreError::Backend(format!("WASAPI default device: {e}")))?
        };
        let name = device
            .get_friendlyname()
            .unwrap_or_else(|_| "WASAPI Device".into());
        Ok((device, name))
    }

    fn candidate_formats(format: AudioFormat) -> Vec<WaveFormat> {
        let sr = format.sample_rate as usize;
        let ch = format.channels as usize;
        if matches!(format.encoding, SampleEncoding::Dsd { .. }) {
            return vec![
                WaveFormat::new(24, 24, SampleType::Int, sr, ch, None),
                WaveFormat::new(32, 24, SampleType::Int, sr, ch, None),
            ];
        }
        // Try native bit depth first, then wider lossless zero-padded integer containers.
        let pairs: &[(usize, usize)] = match format.bit_depth {
            1..=16 => &[(16, 16), (24, 24), (32, 24), (32, 32)],
            17..=24 => &[(24, 24), (32, 24), (32, 32)],
            _ => &[(32, 32), (32, 24), (24, 24)],
        };
        pairs
            .iter()
            .map(|&(store, valid)| WaveFormat::new(store, valid, SampleType::Int, sr, ch, None))
            .collect()
    }

    fn try_open_exclusive(
        device: &Device,
        format: AudioFormat,
    ) -> CoreResult<(wasapi::AudioClient, WaveFormat)> {
        let mut last_err = CoreError::Backend("no supported exclusive format".into());
        for desired in Self::candidate_formats(format) {
            let mut client = match device.get_iaudioclient() {
                Ok(c) => c,
                Err(e) => {
                    last_err = CoreError::Backend(format!("get_iaudioclient: {e}"));
                    continue;
                }
            };
            let negotiated = match client.is_supported_exclusive_with_quirks(&desired) {
                Ok(f) => f,
                Err(e) => {
                    last_err = CoreError::Backend(format!("exclusive format unsupported: {e}"));
                    continue;
                }
            };
            let (def_period, min_period) = match client.get_device_period() {
                Ok(p) => p,
                Err(e) => {
                    last_err = CoreError::Backend(format!("get_device_period: {e}"));
                    continue;
                }
            };
            // Use a comfortable aligned period (~10-20 ms) to avoid dropouts under UI/DB load.
            let target_hns = def_period.max(min_period * 2);
            let period = client
                .calculate_aligned_period_near(target_hns, Some(128), &negotiated)
                .unwrap_or(target_hns.max(100_000));

            let mode = StreamMode::EventsExclusive { period_hns: period };
            match client.initialize_client(&negotiated, Direction::Render, mode, None) {
                Ok(()) => return Ok((client, negotiated)),
                Err(wasapi::WasapiError::Windows(werr))
                    if werr.code().0 == HR_BUFFER_SIZE_NOT_ALIGNED =>
                {
                    let frames = client
                        .get_buffer_size()
                        .map_err(|e| CoreError::Backend(format!("get_buffer_size: {e}")))?;
                    let aligned = calculate_period_100ns(
                        frames as i64,
                        negotiated.get_samplespersec() as i64,
                    );
                    let mut retry = device
                        .get_iaudioclient()
                        .map_err(|e| CoreError::Backend(format!("retry get_iaudioclient: {e}")))?;
                    match retry.initialize_client(
                        &negotiated,
                        Direction::Render,
                        StreamMode::EventsExclusive {
                            period_hns: aligned,
                        },
                        None,
                    ) {
                        Ok(()) => return Ok((retry, negotiated)),
                        Err(e) => {
                            last_err = CoreError::Backend(format!("exclusive retry failed: {e}"));
                        }
                    }
                }
                Err(err) => {
                    last_err = CoreError::Backend(format!("exclusive init failed: {err}"));
                }
            }
        }
        Err(last_err)
    }

    fn open_shared(
        device: &Device,
        format: AudioFormat,
    ) -> CoreResult<(wasapi::AudioClient, WaveFormat)> {
        let mut client = device
            .get_iaudioclient()
            .map_err(|e| CoreError::Backend(format!("shared get_iaudioclient: {e}")))?;
        let (def_period, _) = client
            .get_device_period()
            .map_err(|e| CoreError::Backend(format!("get_device_period: {e}")))?;

        // Request the source's exact sample rate so Windows SRC converts cleanly instead of pitch-shifting.
        let desired_shared = WaveFormat::new(
            32,
            32,
            SampleType::Float,
            format.sample_rate as usize,
            format.channels as usize,
            None,
        );
        let shared_mode = StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: (def_period * 4).max(400_000),
        };
        if client
            .initialize_client(&desired_shared, Direction::Render, shared_mode, None)
            .is_ok()
        {
            return Ok((client, desired_shared));
        }

        let mut fallback_client = device
            .get_iaudioclient()
            .map_err(|e| CoreError::Backend(format!("shared fallback client: {e}")))?;
        let mix = fallback_client
            .get_mixformat()
            .map_err(|e| CoreError::Backend(format!("get_mixformat: {e}")))?;

        // Retry with the OS mix bit depth/subformat/channel count but still requesting the track's sample rate.
        let mix_sub = mix.get_subformat().unwrap_or(SampleType::Float);
        let desired_mix_rate = WaveFormat::new(
            mix.get_bitspersample() as usize,
            mix.get_validbitspersample() as usize,
            mix_sub,
            format.sample_rate as usize,
            mix.get_nchannels() as usize,
            None,
        );
        if fallback_client
            .initialize_client(&desired_mix_rate, Direction::Render, shared_mode, None)
            .is_ok()
        {
            return Ok((fallback_client, desired_mix_rate));
        }

        if mix.get_samplespersec() != format.sample_rate {
            return Err(CoreError::Backend(format!(
                "WASAPI Shared mix rate {} Hz mismatches track {} Hz",
                mix.get_samplespersec(),
                format.sample_rate
            )));
        }

        let mut last_client = device
            .get_iaudioclient()
            .map_err(|e| CoreError::Backend(format!("shared mix client: {e}")))?;
        last_client
            .initialize_client(&mix, Direction::Render, shared_mode, None)
            .map_err(|e| CoreError::Backend(format!("shared init failed: {e}")))?;
        Ok((last_client, mix))
    }

    fn pack_dop_silence_frame(&mut self, dst_frame: usize) {
        let marker: u32 = if self.dop_pad_toggle { 0xFA } else { 0x05 };
        self.dop_pad_toggle = !self.dop_pad_toggle;
        let word = (((marker << 16) | 0x6969) << 8) as i32;
        let start = dst_frame * self.channels * self.bytes_per_sample;
        let end = start + self.channels * self.bytes_per_sample;
        pack_sample_repeated(
            word,
            &mut self.staging[start..end],
            self.is_float,
            self.bytes_per_sample,
            self.valid_bits,
        );
    }

    fn fill_period_tail_silence(&mut self, from_frame: usize, total_frames: usize) {
        if self.is_dop {
            for f in from_frame..total_frames {
                self.pack_dop_silence_frame(f);
            }
        } else {
            let start = from_frame * self.channels * self.bytes_per_sample;
            let end = total_frames * self.channels * self.bytes_per_sample;
            self.staging[start..end].fill(0);
        }
    }
}

fn pack_sample_repeated(
    sample: i32,
    dst: &mut [u8],
    is_float: bool,
    bytes_per_sample: usize,
    valid_bits: u16,
) {
    if is_float && bytes_per_sample == 4 {
        let bytes = ((sample as f64 / (i32::MAX as f64 + 1.0)) as f32).to_le_bytes();
        for chunk in dst.chunks_exact_mut(4) {
            chunk.copy_from_slice(&bytes);
        }
        return;
    }
    match bytes_per_sample {
        2 => {
            let bytes = ((sample >> 16) as i16).to_le_bytes();
            for chunk in dst.chunks_exact_mut(2) {
                chunk.copy_from_slice(&bytes);
            }
        }
        3 => {
            let b = sample.to_le_bytes();
            for chunk in dst.chunks_exact_mut(3) {
                chunk.copy_from_slice(&b[1..4]);
            }
        }
        4 => {
            let s = if valid_bits == 24 { sample & !0xFF } else { sample };
            let bytes = s.to_le_bytes();
            for chunk in dst.chunks_exact_mut(4) {
                chunk.copy_from_slice(&bytes);
            }
        }
        _ => dst.fill(0),
    }
}

/// Hoist format dispatch outside the WASAPI frame/channel pack loop.
fn pack_samples_i32(
    samples: &[i32],
    in_ch: usize,
    out_ch: usize,
    frames: usize,
    dst: &mut [u8],
    is_float: bool,
    bytes_per_sample: usize,
    valid_bits: u16,
) {
    if is_float && bytes_per_sample == 4 {
        let scale = 1.0 / (i32::MAX as f64 + 1.0);
        if in_ch == out_ch {
            for (&s, out) in samples[..frames * in_ch].iter().zip(dst.chunks_exact_mut(4)) {
                out.copy_from_slice(&((s as f64 * scale) as f32).to_le_bytes());
            }
        } else {
            let mut pos = 0usize;
            for f in 0..frames {
                let row = f * in_ch;
                for c in 0..out_ch {
                    let s = if c < in_ch { samples[row + c] } else { 0 };
                    dst[pos..pos + 4].copy_from_slice(&((s as f64 * scale) as f32).to_le_bytes());
                    pos += 4;
                }
            }
        }
        return;
    }

    match (bytes_per_sample, valid_bits) {
        (2, _) => {
            if in_ch == out_ch {
                for (&s, out) in samples[..frames * in_ch].iter().zip(dst.chunks_exact_mut(2)) {
                    out.copy_from_slice(&((s >> 16) as i16).to_le_bytes());
                }
            } else {
                let mut pos = 0usize;
                for f in 0..frames {
                    let row = f * in_ch;
                    for c in 0..out_ch {
                        let s = if c < in_ch { samples[row + c] } else { 0 };
                        dst[pos..pos + 2].copy_from_slice(&((s >> 16) as i16).to_le_bytes());
                        pos += 2;
                    }
                }
            }
        }
        (3, _) => {
            if in_ch == out_ch {
                for (&s, out) in samples[..frames * in_ch].iter().zip(dst.chunks_exact_mut(3)) {
                    let b = s.to_le_bytes();
                    out.copy_from_slice(&b[1..4]);
                }
            } else {
                let mut pos = 0usize;
                for f in 0..frames {
                    let row = f * in_ch;
                    for c in 0..out_ch {
                        let s = if c < in_ch { samples[row + c] } else { 0 };
                        let b = s.to_le_bytes();
                        dst[pos..pos + 3].copy_from_slice(&b[1..4]);
                        pos += 3;
                    }
                }
            }
        }
        (4, 24) => {
            if in_ch == out_ch {
                for (&s, out) in samples[..frames * in_ch].iter().zip(dst.chunks_exact_mut(4)) {
                    out.copy_from_slice(&(s & !0xFF).to_le_bytes());
                }
            } else {
                let mut pos = 0usize;
                for f in 0..frames {
                    let row = f * in_ch;
                    for c in 0..out_ch {
                        let s = if c < in_ch { samples[row + c] } else { 0 };
                        dst[pos..pos + 4].copy_from_slice(&(s & !0xFF).to_le_bytes());
                        pos += 4;
                    }
                }
            }
        }
        (4, _) => {
            if in_ch == out_ch {
                for (&s, out) in samples[..frames * in_ch].iter().zip(dst.chunks_exact_mut(4)) {
                    out.copy_from_slice(&s.to_le_bytes());
                }
            } else {
                let mut pos = 0usize;
                for f in 0..frames {
                    let row = f * in_ch;
                    for c in 0..out_ch {
                        let s = if c < in_ch { samples[row + c] } else { 0 };
                        dst[pos..pos + 4].copy_from_slice(&s.to_le_bytes());
                        pos += 4;
                    }
                }
            }
        }
        _ => dst[..frames * out_ch * bytes_per_sample].fill(0),
    }
}

impl retrono_core::OutputBackend for WasapiBackend {
    fn name(&self) -> &'static str {
        "WASAPI"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Self::ensure_com()?;
        let enumerator = DeviceEnumerator::new()
            .map_err(|e| CoreError::Backend(format!("WASAPI enumerator: {e}")))?;
        let default_id = enumerator
            .get_default_device(Direction::Render)
            .ok()
            .and_then(|d| d.get_id().ok());
        let collection: DeviceCollection = enumerator
            .get_device_collection(Direction::Render)
            .map_err(|e| CoreError::Backend(format!("WASAPI devices: {e}")))?;
        let mut out = Vec::new();
        for dev in (&collection).into_iter().flatten() {
            let Ok(id) = dev.get_id() else { continue };
            let name = dev.get_friendlyname().unwrap_or_else(|_| id.clone());
            let is_default = default_id.as_deref() == Some(id.as_str());
            out.push(DeviceInfo {
                id,
                name,
                is_default,
                backend: "WASAPI".into(),
                supports_exclusive: true,
                supports_control_panel: false,
            });
        }
        Ok(out)
    }

    fn set_dop_mode(&mut self, is_dop: bool) {
        self.is_dop = is_dop;
        self.dop_pad_toggle = false;
    }

    fn negotiated_valid_bits(&self) -> Option<u8> {
        Some(self.valid_bits.min(u8::MAX as u16) as u8)
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();
        Self::ensure_com()?;
        self.pending_frames = 0;
        self.dop_pad_toggle = false;
        let (device, dev_name) = Self::find_device(config.device_id.as_deref())?;

        let (client, active_fmt, mode, fallback_reason) = if self.is_dop {
            if config.mode != OutputMode::Exclusive {
                return Err(CoreError::Backend(
                    "WASAPI Exclusive mode required for DoP playback".into(),
                ));
            }
            let (c, f) = Self::try_open_exclusive(&device, format)?;
            (c, f, ShareMode::Exclusive, None)
        } else if config.mode == OutputMode::Exclusive {
            match Self::try_open_exclusive(&device, format) {
                Ok((c, f)) => (c, f, ShareMode::Exclusive, None),
                Err(excl_err) => {
                    let (c, f) = Self::open_shared(&device, format)?;
                    (c, f, ShareMode::Shared, Some(excl_err.to_string()))
                }
            }
        } else {
            let (c, f) = Self::open_shared(&device, format)?;
            (c, f, ShareMode::Shared, None)
        };

        let event = client
            .set_get_eventhandle()
            .map_err(|e| CoreError::Backend(format!("set_get_eventhandle: {e}")))?;
        let render = client
            .get_audiorenderclient()
            .map_err(|e| CoreError::Backend(format!("get_audiorenderclient: {e}")))?;
        let buf_frames = client
            .get_buffer_size()
            .map_err(|e| CoreError::Backend(format!("get_buffer_size: {e}")))?
            as usize;

        let container_bits = active_fmt.get_bitspersample();
        self.bytes_per_sample = (container_bits / 8).max(2) as usize;
        self.is_float = matches!(active_fmt.get_subformat(), Ok(SampleType::Float));
        self.is_exclusive = mode == ShareMode::Exclusive;
        self.buf_frames = buf_frames;
        self.sample_rate = active_fmt.get_samplespersec();
        self.valid_bits = active_fmt.get_validbitspersample();
        self.channels = active_fmt.get_nchannels() as usize;

        let total_bytes = buf_frames * self.channels * self.bytes_per_sample;
        self.staging.clear();
        self.staging.resize(total_bytes, 0);

        // Pre-fill the endpoint buffer with silence before starting so event-driven pacing starts cleanly.
        let silent_flags = BufferFlags {
            data_discontinuity: false,
            silent: true,
            timestamp_error: false,
        };
        let _ = render.write_to_device(&self.staging[..total_bytes], Some(silent_flags));

        client
            .start_stream()
            .map_err(|e| CoreError::Backend(format!("start_stream: {e}")))?;

        let is_excl = self.is_exclusive;
        self.client = Some(client);
        self.render = Some(render);
        self.event = Some(event);

        let is_lossless = is_excl
            && self.sample_rate == format.sample_rate
            && self.valid_bits >= format.bit_depth as u16;
        Ok(SignalStage {
            name: if is_excl {
                "WASAPI Exclusive".into()
            } else {
                "WASAPI Shared".into()
            },
            detail: format_wasapi_stage_detail(
                &dev_name,
                self.valid_bits,
                self.sample_rate,
                fallback_reason.as_deref(),
            ),
            quality: if is_lossless {
                SignalQuality::Lossless
            } else {
                SignalQuality::HighQuality
            },
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        if self.client.is_none() || self.event.is_none() {
            return Ok(0);
        }
        let in_ch = channels.max(1);
        let in_frames = samples.len() / in_ch;
        if in_frames == 0 || self.buf_frames == 0 {
            return Ok(0);
        }

        if self.is_exclusive {
            let byte_len = self.buf_frames * self.channels * self.bytes_per_sample;
            if byte_len > self.staging.len() {
                return Ok(0);
            }
            // If a full period is already staged from a previous event timeout, flush it first.
            if self.pending_frames == self.buf_frames {
                let waited = self
                    .event
                    .as_ref()
                    .is_some_and(|e| e.wait_for_event(200).is_ok());
                if !waited {
                    return Ok(0);
                }
                if let Some(render) = self.render.as_ref() {
                    render
                        .write_to_device(&self.staging[..byte_len], None)
                        .map_err(|e| CoreError::Backend(format!("write_to_device: {e}")))?;
                }
                self.pending_frames = 0;
            }
            let take = in_frames.min(self.buf_frames - self.pending_frames);
            let base_frame = self.pending_frames;
            if self.is_dop {
                for f in 0..take {
                    let top = ((samples[f * in_ch] as u32) >> 24) as u8;
                    if top == 0x05 || top == 0xFA {
                        self.dop_pad_toggle = top == 0x05;
                    }
                }
            }
            let dst_start = base_frame * self.channels * self.bytes_per_sample;
            let dst_end = (base_frame + take) * self.channels * self.bytes_per_sample;
            pack_samples_i32(
                samples,
                in_ch,
                self.channels,
                take,
                &mut self.staging[dst_start..dst_end],
                self.is_float,
                self.bytes_per_sample,
                self.valid_bits,
            );
            self.pending_frames += take;
            if self.pending_frames == self.buf_frames {
                let waited = self
                    .event
                    .as_ref()
                    .is_some_and(|e| e.wait_for_event(200).is_ok());
                if waited {
                    if let Some(render) = self.render.as_ref() {
                        render
                            .write_to_device(&self.staging[..byte_len], None)
                            .map_err(|e| CoreError::Backend(format!("write_to_device: {e}")))?;
                    }
                    self.pending_frames = 0;
                }
            }
            return Ok(take);
        }

        let mut avail = self
            .client
            .as_ref()
            .unwrap()
            .get_available_space_in_frames()
            .map_err(|e| CoreError::Backend(format!("avail frames: {e}")))? as usize;
        if avail == 0 {
            if let Some(event) = self.event.as_ref() {
                let _ = event.wait_for_event(200);
            }
            avail = self
                .client
                .as_ref()
                .unwrap()
                .get_available_space_in_frames()
                .map_err(|e| CoreError::Backend(format!("avail frames: {e}")))? as usize;
            if avail == 0 {
                return Ok(0);
            }
        }
        let frames = avail.min(in_frames).min(self.buf_frames);
        let byte_len = frames * self.channels * self.bytes_per_sample;
        if byte_len > self.staging.len() {
            return Ok(0);
        }

        pack_samples_i32(
            samples,
            in_ch,
            self.channels,
            frames,
            &mut self.staging[..byte_len],
            self.is_float,
            self.bytes_per_sample,
            self.valid_bits,
        );
        if let Some(render) = self.render.as_ref() {
            render
                .write_to_device(&self.staging[..byte_len], None)
                .map_err(|e| CoreError::Backend(format!("write_to_device: {e}")))?;
        }
        Ok(frames)
    }

    fn pause(&mut self) {
        if let Some(client) = self.client.as_ref() {
            let _ = client.stop_stream();
        }
    }

    fn resume(&mut self) {
        if let Some(client) = self.client.as_ref() {
            let _ = client.start_stream();
        }
    }

    fn drain(&mut self) {
        if self.is_exclusive {
            let byte_len = self.buf_frames * self.channels * self.bytes_per_sample;
            if self.buf_frames > 0 && byte_len <= self.staging.len() {
                if self.pending_frames > 0 {
                    self.fill_period_tail_silence(self.pending_frames, self.buf_frames);
                    if let (Some(event), Some(render)) = (self.event.as_ref(), self.render.as_ref()) {
                        if event.wait_for_event(200).is_ok() {
                            let _ = render.write_to_device(&self.staging[..byte_len], None);
                        }
                    }
                    self.pending_frames = 0;
                }
                // Flush double-buffered exclusive DMA with two silent periods so the final audio period plays out.
                for _ in 0..2 {
                    self.fill_period_tail_silence(0, self.buf_frames);
                    if let (Some(event), Some(render)) = (self.event.as_ref(), self.render.as_ref()) {
                        if event.wait_for_event(200).is_ok() {
                            let _ = render.write_to_device(&self.staging[..byte_len], None);
                        }
                    }
                }
            }
        } else if let Some(client) = self.client.as_ref() {
            let max_wait = Duration::from_millis(
                ((self.buf_frames as u64 * 2000) / self.sample_rate.max(1) as u64).max(200) + 200,
            );
            let deadline = Instant::now() + max_wait;
            while client.get_current_padding().unwrap_or(0) > 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if let Some(client) = self.client.as_ref() {
            let _ = client.stop_stream();
        }
    }

    fn close(&mut self) {
        if let Some(client) = self.client.take() {
            let _ = client.stop_stream();
            let _ = client.reset_stream();
        }
        self.render = None;
        self.event = None;
        self.pending_frames = 0;
    }
}

impl Drop for WasapiBackend {
    fn drop(&mut self) {
        self.close();
    }
}

fn format_wasapi_stage_detail(
    dev_name: &str,
    valid_bits: u16,
    sample_rate: u32,
    fallback_reason: Option<&str>,
) -> String {
    match fallback_reason {
        Some(reason) => format!(
            "{dev_name} · {valid_bits}-bit/{sample_rate} Hz (Exclusive fallback: {reason})"
        ),
        None => format!("{dev_name} · {valid_bits}-bit/{sample_rate} Hz"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_wasapi_stage_detail_includes_fallback_reason() {
        assert_eq!(
            format_wasapi_stage_detail("Speakers", 24, 48_000, None),
            "Speakers · 24-bit/48000 Hz"
        );
        assert_eq!(
            format_wasapi_stage_detail("Speakers", 24, 48_000, Some("exclusive format unsupported")),
            "Speakers · 24-bit/48000 Hz (Exclusive fallback: exclusive format unsupported)"
        );
    }

    #[test]
    fn exclusive_accumulator_and_dop_tail_padding_preserve_markers() {
        let mut backend = WasapiBackend::new();
        backend.is_exclusive = true;
        backend.is_dop = true;
        backend.channels = 2;
        backend.bytes_per_sample = 4;
        backend.valid_bits = 24;
        backend.buf_frames = 4;
        backend.staging = vec![0u8; 4 * 2 * 4];

        // Stage 2 frames, then pad remaining 2 frames with DoP silence (0x056969 / 0xFA6969).
        let s0 = ((0x051122u32) << 8) as i32;
        let s1 = ((0xFA3344u32) << 8) as i32;
        pack_samples_i32(
            &[s0, s0, s1, s1],
            2,
            2,
            2,
            &mut backend.staging[0..16],
            false,
            4,
            24,
        );
        backend.fill_period_tail_silence(2, 4);

        let f2 = i32::from_le_bytes(backend.staging[16..20].try_into().unwrap()) as u32;
        let f3 = i32::from_le_bytes(backend.staging[24..28].try_into().unwrap()) as u32;
        assert_eq!(f2, 0x0569_6900);
        assert_eq!(f3, 0xFA69_6900);
    }

    #[test]
    fn exclusive_pcm_tail_padding_zeroes_only_remaining_frames() {
        let mut backend = WasapiBackend::new();
        backend.is_exclusive = true;
        backend.is_dop = false;
        backend.channels = 2;
        backend.bytes_per_sample = 4;
        backend.valid_bits = 32;
        backend.buf_frames = 4;
        backend.staging = vec![0xAAu8; 4 * 2 * 4];

        backend.fill_period_tail_silence(2, 4);
        assert!(backend.staging[..16].iter().all(|&b| b == 0xAA));
        assert!(backend.staging[16..32].iter().all(|&b| b == 0));
    }
}
