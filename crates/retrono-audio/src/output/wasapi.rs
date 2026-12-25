use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, OutputBackend, OutputConfig, OutputMode,
    SampleEncoding, SignalQuality, SignalStage,
};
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
        fallback_client
            .initialize_client(&mix, Direction::Render, shared_mode, None)
            .map_err(|e| CoreError::Backend(format!("shared init failed: {e}")))?;
        Ok((fallback_client, mix))
    }

    fn pack_sample_into(&mut self, sample: i32, out_offset: usize) {
        let dst = &mut self.staging[out_offset..out_offset + self.bytes_per_sample];
        if self.is_float && self.bytes_per_sample == 4 {
            let f = (sample as f64 / (i32::MAX as f64 + 1.0)) as f32;
            dst.copy_from_slice(&f.to_le_bytes());
            return;
        }
        match self.bytes_per_sample {
            2 => {
                let s = (sample >> 16) as i16;
                dst.copy_from_slice(&s.to_le_bytes());
            }
            3 => {
                let b = sample.to_le_bytes();
                dst.copy_from_slice(&b[1..4]);
            }
            4 => {
                let s = if self.valid_bits == 24 {
                    sample & !0xFF
                } else {
                    sample
                };
                dst.copy_from_slice(&s.to_le_bytes());
            }
            _ => dst.fill(0),
        }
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

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();
        Self::ensure_com()?;
        let (device, dev_name) = Self::find_device(config.device_id.as_deref())?;

        let (client, active_fmt, mode) = if config.mode == OutputMode::Exclusive {
            match Self::try_open_exclusive(&device, format) {
                Ok((c, f)) => (c, f, ShareMode::Exclusive),
                Err(_) => {
                    let (c, f) = Self::open_shared(&device, format)?;
                    (c, f, ShareMode::Shared)
                }
            }
        } else {
            let (c, f) = Self::open_shared(&device, format)?;
            (c, f, ShareMode::Shared)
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

        Ok(SignalStage {
            name: if is_excl {
                "WASAPI Exclusive".into()
            } else {
                "WASAPI Shared".into()
            },
            detail: format!("{dev_name} · {}-bit/{} Hz", self.valid_bits, self.sample_rate),
            quality: if is_excl {
                SignalQuality::Lossless
            } else {
                SignalQuality::HighQuality
            },
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        let Some(client) = self.client.as_ref() else {
            return Ok(0);
        };
        let Some(event) = self.event.as_ref() else {
            return Ok(0);
        };
        let in_ch = channels.max(1);
        let in_frames = samples.len() / in_ch;
        if in_frames == 0 || self.buf_frames == 0 {
            return Ok(0);
        }

        if self.is_exclusive {
            // In EventsExclusive mode, `get_available_space_in_frames()` always returns the full buffer size.
            // Wait for the hardware clock event first, then submit one exact period buffer.
            if event.wait_for_event(200).is_err() {
                return Ok(0);
            }
            let copy_frames = in_frames.min(self.buf_frames);
            let byte_len = self.buf_frames * self.channels * self.bytes_per_sample;
            if byte_len > self.staging.len() {
                return Ok(0);
            }
            for f in 0..copy_frames {
                for c in 0..self.channels {
                    let s = samples[f * in_ch + c.min(in_ch - 1)];
                    let offset = (f * self.channels + c) * self.bytes_per_sample;
                    self.pack_sample_into(s, offset);
                }
            }
            if copy_frames < self.buf_frames {
                let start = copy_frames * self.channels * self.bytes_per_sample;
                self.staging[start..byte_len].fill(0);
            }
            if let Some(render) = self.render.as_ref() {
                render
                    .write_to_device(&self.staging[..byte_len], None)
                    .map_err(|e| CoreError::Backend(format!("write_to_device: {e}")))?;
            }
            return Ok(copy_frames);
        }

        let mut avail = client
            .get_available_space_in_frames()
            .map_err(|e| CoreError::Backend(format!("avail frames: {e}")))? as usize;
        if avail == 0 {
            let _ = event.wait_for_event(200);
            avail = client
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

        for f in 0..frames {
            for c in 0..self.channels {
                let s = samples[f * in_ch + c.min(in_ch - 1)];
                let offset = (f * self.channels + c) * self.bytes_per_sample;
                self.pack_sample_into(s, offset);
            }
        }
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
        let wait_ms = (self.buf_frames as u64 * 1000 / self.sample_rate.max(1) as u64).min(200);
        if wait_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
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
    }
}

impl Drop for WasapiBackend {
    fn drop(&mut self) {
        self.close();
    }
}
