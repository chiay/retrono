use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, OutputBackend, OutputConfig, OutputMode,
    SampleEncoding, SignalQuality, SignalStage,
};
use wasapi::{
    Device, DeviceCollection, DeviceEnumerator, Direction, Handle, SampleType, ShareMode,
    StreamMode, WaveFormat, calculate_period_100ns, initialize_mta,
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
        let name = device.get_friendlyname().unwrap_or_else(|_| "WASAPI Device".into());
        Ok((device, name))
    }

    fn try_open_exclusive(
        device: &Device,
        desired: &WaveFormat,
    ) -> CoreResult<(wasapi::AudioClient, WaveFormat)> {
        let mut client = device
            .get_iaudioclient()
            .map_err(|e| CoreError::Backend(format!("get_iaudioclient: {e}")))?;
        let negotiated = client
            .is_supported_exclusive_with_quirks(desired)
            .map_err(|e| CoreError::Backend(format!("exclusive format unsupported: {e}")))?;
        let (_def_period, min_period) = client
            .get_device_period()
            .map_err(|e| CoreError::Backend(format!("get_device_period: {e}")))?;
        let period = client
            .calculate_aligned_period_near(3 * min_period / 2, Some(128), &negotiated)
            .unwrap_or(min_period.max(100_000));

        let mode = StreamMode::EventsExclusive { period_hns: period };
        match client.initialize_client(&negotiated, Direction::Render, mode, None) {
            Ok(()) => Ok((client, negotiated)),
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
                retry
                    .initialize_client(
                        &negotiated,
                        Direction::Render,
                        StreamMode::EventsExclusive {
                            period_hns: aligned,
                        },
                        None,
                    )
                    .map_err(|e| CoreError::Backend(format!("exclusive retry failed: {e}")))?;
                Ok((retry, negotiated))
            }
            Err(err) => Err(CoreError::Backend(format!("exclusive init failed: {err}"))),
        }
    }

    fn open_shared(device: &Device) -> CoreResult<(wasapi::AudioClient, WaveFormat)> {
        let mut client = device
            .get_iaudioclient()
            .map_err(|e| CoreError::Backend(format!("shared get_iaudioclient: {e}")))?;
        let mix = client
            .get_mixformat()
            .map_err(|e| CoreError::Backend(format!("get_mixformat: {e}")))?;
        let (def_period, _) = client
            .get_device_period()
            .map_err(|e| CoreError::Backend(format!("get_device_period: {e}")))?;
        client
            .initialize_client(
                &mix,
                Direction::Render,
                StreamMode::EventsShared {
                    autoconvert: true,
                    buffer_duration_hns: def_period * 4,
                },
                None,
            )
            .map_err(|e| CoreError::Backend(format!("shared init failed: {e}")))?;
        Ok((client, mix))
    }

    fn pack_sample_into(&mut self, sample: i32, out_offset: usize, is_float: bool) {
        let dst = &mut self.staging[out_offset..out_offset + self.bytes_per_sample];
        if is_float && self.bytes_per_sample == 4 {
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
                dst.copy_from_slice(&sample.to_le_bytes());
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
            });
        }
        Ok(out)
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();
        Self::ensure_com()?;
        let (device, dev_name) = Self::find_device(config.device_id.as_deref())?;
        let (store_bits, valid_bits) = if matches!(format.encoding, SampleEncoding::Dsd { .. }) {
            (24, 24)
        } else {
            match format.bit_depth {
                1..=16 => (16, 16),
                17..=24 => (24, 24),
                _ => (32, 32),
            }
        };
        let desired = WaveFormat::new(
            store_bits,
            valid_bits,
            SampleType::Int,
            format.sample_rate as usize,
            format.channels as usize,
            None,
        );

        let (client, active_fmt, mode) = if config.mode == OutputMode::Exclusive {
            match Self::try_open_exclusive(&device, &desired) {
                Ok((c, f)) => (c, f, ShareMode::Exclusive),
                Err(_) => {
                    let (c, f) = Self::open_shared(&device)?;
                    (c, f, ShareMode::Shared)
                }
            }
        } else {
            let (c, f) = Self::open_shared(&device)?;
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
        self.channels = active_fmt.get_nchannels() as usize;
        self.staging.resize(buf_frames * self.channels * self.bytes_per_sample, 0);

        client
            .start_stream()
            .map_err(|e| CoreError::Backend(format!("start_stream: {e}")))?;

        let is_excl = mode == ShareMode::Exclusive;
        self.client = Some(client);
        self.render = Some(render);
        self.event = Some(event);

        Ok(SignalStage {
            name: if is_excl {
                "WASAPI Exclusive".into()
            } else {
                "WASAPI Shared".into()
            },
            detail: format!(
                "{dev_name} · {}-bit/{} Hz",
                active_fmt.get_validbitspersample(),
                active_fmt.get_samplespersec()
            ),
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
        let avail = client
            .get_available_space_in_frames()
            .map_err(|e| CoreError::Backend(format!("avail frames: {e}")))? as usize;
        if avail == 0 {
            let _ = event.wait_for_event(50);
            return Ok(0);
        }
        let in_frames = samples.len() / channels.max(1);
        let frames = avail.min(in_frames);
        if frames == 0 {
            return Ok(0);
        }
        let byte_len = frames * self.channels * self.bytes_per_sample;
        if byte_len > self.staging.len() {
            return Ok(0);
        }

        let is_float = self.is_float;
        for f in 0..frames {
            for c in 0..self.channels {
                let s = samples[f * channels + c.min(channels - 1)];
                let offset = (f * self.channels + c) * self.bytes_per_sample;
                self.pack_sample_into(s, offset, is_float);
            }
        }
        if let Some(render) = self.render.as_ref() {
            render
                .write_to_device(&self.staging[..byte_len], None)
                .map_err(|e| CoreError::Backend(format!("write_to_device: {e}")))?;
        }
        Ok(frames)
    }

    fn drain(&mut self) {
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
