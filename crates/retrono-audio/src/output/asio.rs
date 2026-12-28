use azo::driver::{Driver, Metadata, Proxy};
use azo::future::{CanDoIoFormat, SetIoFormat};
use azo::sys::{Bool, Callbacks, IoFormat, IoFormatType, MessageSelector, SampleType, Time};
use azo::{Host, windows_core::GUID};
use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, DsdStrategy, OutputBackend, OutputConfig,
    SampleEncoding, SignalQuality, SignalStage,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::cell::UnsafeCell;
use std::ffi::{c_long, c_void};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const ASIO_ID_PREFIX: &str = "asio:";
const PCM_RING_SAMPLES: usize = 262_144;
const DSD_RING_BYTES: usize = 262_144;
const SCRATCH_SAMPLES: usize = 16_384;

static ACTIVE_CB: AtomicPtr<AsioCallbackCtx> = AtomicPtr::new(std::ptr::null_mut());
static CB_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
// If a stalled driver fails to drain within close()'s grace window, retain the Arc here rather than causing UAF.
static RETIRED_CBS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

struct InFlightGuard;
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        CB_IN_FLIGHT.fetch_sub(1, Ordering::Release);
    }
}

struct AsioRtState {
    pcm_cons: Consumer<i32>,
    dsd_cons: Consumer<u8>,
    scratch_i32: Vec<i32>,
    scratch_u8: Vec<u8>,
    dop_silence_toggle: bool,
}

struct AsioCallbackCtx {
    rt: UnsafeCell<AsioRtState>,
    buf_ptrs: Vec<[*mut c_void; 2]>,
    sample_type: SampleType,
    buffer_size: usize,
    channels: usize,
    is_native_dsd: bool,
    is_dop: bool,
    paused: AtomicBool,
    muted: AtomicBool,
    reset_requested: AtomicBool,
    resync_requested: AtomicBool,
    dropped_buffers: AtomicU64,
}

// SAFETY: `rt` is accessed solely inside ASIO's serialized `on_buffer_switch` callback; all other fields are immutable or atomic.
unsafe impl Send for AsioCallbackCtx {}
unsafe impl Sync for AsioCallbackCtx {}

/// Pure-Rust COM-based Windows ASIO output backend via `azo` (no Steinberg SDK required).
pub struct AsioBackend {
    host: Option<Arc<Host>>,
    driver: Option<Proxy>,
    active_clsid: Option<GUID>,
    active_name: String,
    active_format: Option<AudioFormat>,
    active_config: Option<OutputConfig>,
    pcm_prod: Option<Producer<i32>>,
    dsd_prod: Option<Producer<u8>>,
    cb_ctx: Option<Arc<AsioCallbackCtx>>,
    sample_rate: u32,
    sample_type: SampleType,
    buffer_size: usize,
    channels: usize,
    is_native_dsd: bool,
    is_dop: bool,
    write_scratch: Vec<i32>,
}

impl Default for AsioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AsioBackend {
    pub fn new() -> Self {
        Self {
            host: None,
            driver: None,
            active_clsid: None,
            active_name: String::new(),
            active_format: None,
            active_config: None,
            pcm_prod: None,
            dsd_prod: None,
            cb_ctx: None,
            sample_rate: 48_000,
            sample_type: SampleType::PCM_I32_LSB,
            buffer_size: 512,
            channels: 2,
            is_native_dsd: false,
            is_dop: false,
            write_scratch: Vec::new(),
        }
    }

    pub fn is_asio_id(id: &str) -> bool {
        id.starts_with(ASIO_ID_PREFIX)
    }

    fn ensure_host(&mut self) -> Arc<Host> {
        self.host.get_or_insert_with(Host::new).clone()
    }

    fn parse_clsid(device_id: &str) -> Option<GUID> {
        let raw = device_id.strip_prefix(ASIO_ID_PREFIX)?;
        raw.trim_matches(['{', '}']).try_into().ok()
    }

    fn format_clsid(guid: &GUID) -> String {
        format!("{ASIO_ID_PREFIX}{{{guid:?}}}")
    }

    fn find_metadata(device_id: &str) -> CoreResult<Metadata> {
        let target = Self::parse_clsid(device_id);
        let list = Metadata::enumerate().unwrap_or_default();
        if let Some(clsid) = target {
            if let Some(meta) = list.into_iter().find(|m| m.clsid == clsid) {
                return Ok(meta);
            }
            return Ok(Metadata {
                clsid,
                description: "ASIO Device".into(),
            });
        }
        Err(CoreError::Backend(format!(
            "invalid ASIO device id: {device_id}"
        )))
    }

    fn check_and_recover_reset(&mut self) -> CoreResult<()> {
        let need_reset = self
            .cb_ctx
            .as_ref()
            .is_some_and(|ctx| ctx.reset_requested.swap(false, Ordering::AcqRel));
        if need_reset {
            return Err(CoreError::Backend(
                "ASIO driver reset or sample-rate change requested".into(),
            ));
        }
        Ok(())
    }
}

impl OutputBackend for AsioBackend {
    fn name(&self) -> &'static str {
        "ASIO"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        let drivers = match Metadata::enumerate() {
            Ok(list) => list,
            Err(_) => return Ok(Vec::new()),
        };
        Ok(drivers
            .into_iter()
            .map(|m| DeviceInfo {
                id: Self::format_clsid(&m.clsid),
                name: m.description.to_string_lossy(),
                is_default: false,
                backend: "ASIO".into(),
                supports_exclusive: true,
                supports_control_panel: true,
            })
            .collect())
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.close();
        let dev_id = config
            .device_id
            .as_deref()
            .ok_or_else(|| CoreError::Backend("ASIO requires an explicit device id".into()))?;
        let meta = Self::find_metadata(dev_id)?;
        let dev_name = meta.description.to_string_lossy();
        let host = self.ensure_host();

        let driver = host
            .create_driver(&meta.clsid)
            .map_err(|e| CoreError::Backend(format!("ASIO create_driver ({dev_name}): {e}")))?;
        if !driver.init(None) {
            let msg = driver.last_error().to_string_lossy().into_owned();
            return Err(CoreError::Backend(format!("ASIO init failed ({dev_name}): {msg}")));
        }

        // Negotiate Native ASIO DSD when requested and supported by the driver.
        let want_native_dsd = matches!(format.encoding, SampleEncoding::Dsd { .. })
            && config.dsd_strategy == DsdStrategy::Native;
        let mut native_dsd = false;
        if want_native_dsd {
            let mut query_fmt = IoFormat {
                format_type: IoFormatType::DSD,
                _placeholder: [0; 512 - std::mem::size_of::<IoFormatType>()],
            };
            if driver.future::<CanDoIoFormat>(&mut query_fmt).is_ok()
                && driver.future::<SetIoFormat>(&mut query_fmt).is_ok()
            {
                native_dsd = true;
            }
        } else {
            let mut pcm_fmt = IoFormat {
                format_type: IoFormatType::PCM,
                _placeholder: [0; 512 - std::mem::size_of::<IoFormatType>()],
            };
            let _ = driver.future::<SetIoFormat>(&mut pcm_fmt);
        }

        let target_sr = format.sample_rate as f64;
        if driver.can_sample_rate(target_sr).is_err() {
            return Err(CoreError::Backend(format!(
                "ASIO device {dev_name} does not support {target_sr} Hz"
            )));
        }
        if let Err(e) = driver.set_sample_rate(target_sr) {
            return Err(CoreError::Backend(format!(
                "ASIO set_sample_rate({target_sr}) failed on {dev_name}: {e}"
            )));
        }
        let active_sr = driver.get_sample_rate().unwrap_or(target_sr).max(8_000.0);
        if (active_sr - target_sr).abs() > 1.0 {
            return Err(CoreError::Backend(format!(
                "ASIO device {dev_name} locked at {active_sr} Hz (requested {target_sr} Hz)"
            )));
        }

        let counts = driver
            .channel_counts()
            .map_err(|e| CoreError::Backend(format!("ASIO channel_counts: {e}")))?;
        let driver_out = counts.out.max(0) as usize;
        let req_ch = format.channels.max(1) as usize;
        if (native_dsd || self.is_dop) && driver_out < req_ch {
            return Err(CoreError::Backend(format!(
                "ASIO driver exposes {driver_out} output channels, need {req_ch} for DSD/DoP"
            )));
        }
        let out_count = driver_out.min(req_ch);
        if out_count == 0 {
            return Err(CoreError::Backend("ASIO driver exposes zero output channels".into()));
        }

        let chan_ids: Vec<azo::dto::ChannelId> = (0..out_count)
            .map(|idx| azo::dto::ChannelId {
                input: false,
                index: idx as c_long,
            })
            .collect();
        let ch_info = driver
            .channel_info(chan_ids[0])
            .map_err(|e| CoreError::Backend(format!("ASIO channel_info: {e}")))?;
        let sample_type = ch_info.sample_type;
        if self.is_dop {
            let is_float = matches!(
                sample_type,
                SampleType::PCM_F32_LSB
                    | SampleType::PCM_F32_MSB
                    | SampleType::PCM_F64_LSB
                    | SampleType::PCM_F64_MSB
            );
            if is_float || asio_valid_bits(sample_type) < 24 {
                return Err(CoreError::Backend(format!(
                    "ASIO DoP requires >=24-bit integer PCM (got {sample_type:?})"
                )));
            }
        }
        if native_dsd
            && !matches!(
                sample_type,
                SampleType::DSD_I8_MSB_1 | SampleType::DSD_I8_LSB_1
            )
        {
            native_dsd = false;
        }

        let bs_info = driver
            .buffer_size()
            .map_err(|e| CoreError::Backend(format!("ASIO buffer_size: {e}")))?;
        let mut chosen_bs = match config.asio_buffer_size {
            Some(req) if req > 0 => (req as i32).clamp(bs_info.min, bs_info.max),
            _ => bs_info.preferred.clamp(bs_info.min, bs_info.max),
        }
        .max(64) as usize;
        if native_dsd {
            let min_bs = bs_info.min.max(8) as usize;
            let max_bs = bs_info.max.max(min_bs as i32) as usize;
            chosen_bs = ((chosen_bs / 8) * 8).clamp(min_bs, max_bs);
            if chosen_bs < 8 || chosen_bs % 8 != 0 {
                native_dsd = false;
            }
        }

        // SAFETY: CALLBACKS is static and ACTIVE_CB is populated strictly before start() and cleared before dispose_buffers().
        let buf_ptrs: Vec<[*mut c_void; 2]> = unsafe {
            driver
                .create_buffers(chan_ids, chosen_bs as c_long, &raw const CALLBACKS)
                .map_err(|e| CoreError::Backend(format!("ASIO create_buffers: {e}")))?
                .collect()
        };

        let (pcm_prod, pcm_cons) = RingBuffer::<i32>::new(PCM_RING_SAMPLES);
        let (dsd_prod, dsd_cons) = RingBuffer::<u8>::new(DSD_RING_BYTES);

        let pcm_scratch_len = (chosen_bs * out_count).max(SCRATCH_SAMPLES);
        let dsd_scratch_len = ((chosen_bs / 8).max(1) * out_count).max(SCRATCH_SAMPLES);
        let cb_ctx = Arc::new(AsioCallbackCtx {
            rt: UnsafeCell::new(AsioRtState {
                pcm_cons,
                dsd_cons,
                scratch_i32: vec![0i32; pcm_scratch_len],
                scratch_u8: vec![0u8; dsd_scratch_len],
                dop_silence_toggle: false,
            }),
            buf_ptrs,
            sample_type,
            buffer_size: chosen_bs,
            channels: out_count,
            is_native_dsd: native_dsd,
            is_dop: self.is_dop && !native_dsd,
            paused: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            reset_requested: AtomicBool::new(false),
            resync_requested: AtomicBool::new(false),
            dropped_buffers: AtomicU64::new(0),
        });
        let raw_cb = Arc::into_raw(cb_ctx.clone()).cast_mut();
        ACTIVE_CB.store(raw_cb, Ordering::Release);

        if let Err(e) = driver.start() {
            ACTIVE_CB.store(std::ptr::null_mut(), Ordering::Release);
            unsafe { drop(Arc::from_raw(raw_cb)) };
            let _ = driver.dispose_buffers();
            return Err(CoreError::Backend(format!("ASIO start failed: {e}")));
        }

        self.driver = Some(driver);
        self.active_clsid = Some(meta.clsid);
        self.active_name = dev_name.clone();
        self.active_format = Some(format);
        self.active_config = Some(config.clone());
        self.pcm_prod = Some(pcm_prod);
        self.dsd_prod = Some(dsd_prod);
        self.cb_ctx = Some(cb_ctx);
        self.sample_rate = active_sr as u32;
        self.sample_type = sample_type;
        self.buffer_size = chosen_bs;
        self.channels = out_count;
        self.is_native_dsd = native_dsd;

        let mode_detail = if native_dsd {
            format!("{dev_name} · Native DSD · {} Hz · buf {chosen_bs}", self.sample_rate)
        } else {
            format!(
                "{dev_name} · {:?} · {} Hz · buf {chosen_bs}",
                self.sample_type, self.sample_rate
            )
        };
        let quality = if native_dsd || asio_valid_bits(self.sample_type) >= format.bit_depth {
            SignalQuality::Lossless
        } else {
            SignalQuality::HighQuality
        };
        Ok(SignalStage {
            name: "ASIO".into(),
            detail: mode_detail,
            quality,
        })
    }

    fn set_dop_mode(&mut self, is_dop: bool) {
        self.is_dop = is_dop;
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        self.check_and_recover_reset()?;
        let Some(ref mut prod) = self.pcm_prod else {
            return Ok(0);
        };
        let in_ch = channels.max(1);
        let out_ch = self.channels.max(1);
        let in_frames = samples.len() / in_ch;
        let cap_frames = prod.slots() / out_ch;
        let frames = in_frames.min(cap_frames);
        if frames == 0 {
            return Ok(0);
        }
        let take = frames * out_ch;
        let src: &[i32] = if in_ch == out_ch {
            &samples[..take]
        } else {
            if self.write_scratch.len() < take {
                self.write_scratch.resize(take, 0);
            }
            for f in 0..frames {
                for c in 0..out_ch {
                    self.write_scratch[f * out_ch + c] = if c < in_ch {
                        samples[f * in_ch + c]
                    } else {
                        0
                    };
                }
            }
            &self.write_scratch[..take]
        };
        if let Ok(mut chunk) = prod.write_chunk(take) {
            let (first, second) = chunk.as_mut_slices();
            let n1 = first.len();
            first.copy_from_slice(&src[..n1]);
            if !second.is_empty() {
                second.copy_from_slice(&src[n1..take]);
            }
            chunk.commit_all();
            return Ok(frames);
        }
        Ok(0)
    }

    fn supports_native_dsd(&self) -> bool {
        self.is_native_dsd
    }

    fn negotiated_valid_bits(&self) -> Option<u8> {
        Some(asio_valid_bits(self.sample_type))
    }

    fn write_dsd_bytes(&mut self, bytes: &[u8], channels: usize) -> CoreResult<usize> {
        self.check_and_recover_reset()?;
        let Some(ref mut prod) = self.dsd_prod else {
            return Ok(0);
        };
        let ch = channels.max(1);
        let out_ch = self.channels.max(1);
        if ch != out_ch {
            return Err(CoreError::Backend(format!(
                "ASIO DSD channel mismatch: stream {ch} ch != driver {out_ch} ch"
            )));
        }
        let slots = (prod.slots() / out_ch) * out_ch;
        let take = slots.min((bytes.len() / out_ch) * out_ch);
        if take == 0 {
            return Ok(0);
        }
        if let Ok(mut chunk) = prod.write_chunk(take) {
            let (first, second) = chunk.as_mut_slices();
            let n1 = first.len();
            first.copy_from_slice(&bytes[..n1]);
            if !second.is_empty() {
                second.copy_from_slice(&bytes[n1..take]);
            }
            chunk.commit_all();
            return Ok(take);
        }
        Ok(0)
    }

    fn open_control_panel(&self, device_id: Option<&str>) -> CoreResult<()> {
        if let Some(ref drv) = self.driver {
            if device_id.is_none()
                || device_id
                    .and_then(Self::parse_clsid)
                    .is_some_and(|g| Some(g) == self.active_clsid)
            {
                return drv
                    .open_control_panel()
                    .map_err(|e| CoreError::Backend(format!("ASIO control panel: {e}")));
            }
        }
        let id = device_id
            .ok_or_else(|| CoreError::Backend("no ASIO device selected".into()))?;
        let meta = Self::find_metadata(id)?;
        let host = self
            .host
            .clone()
            .unwrap_or_else(Host::new);
        let drv = host
            .create_driver(&meta.clsid)
            .map_err(|e| CoreError::Backend(format!("ASIO create_driver: {e}")))?;
        let _ = drv.init(None);
        drv.open_control_panel()
            .map_err(|e| CoreError::Backend(format!("ASIO control panel: {e}")))
    }

    fn pause(&mut self) {
        if let Some(ref ctx) = self.cb_ctx {
            ctx.paused.store(true, Ordering::Release);
        }
    }

    fn resume(&mut self) {
        if let Some(ref ctx) = self.cb_ctx {
            ctx.paused.store(false, Ordering::Release);
        }
    }

    fn set_muted(&mut self, muted: bool) {
        if let Some(ref ctx) = self.cb_ctx {
            ctx.muted.store(muted, Ordering::Release);
        }
    }

    fn drain(&mut self) {
        if self
            .cb_ctx
            .as_ref()
            .is_some_and(|ctx| ctx.paused.load(Ordering::Acquire))
        {
            return;
        }
        let ch = self.channels.max(1) as u64;
        let sr = self.sample_rate.max(1) as u64;
        if self.is_native_dsd {
            if let Some(ref prod) = self.dsd_prod {
                let wait_ms = ((DSD_RING_BYTES as u64 * 8000) / (sr * ch)).saturating_add(500);
                let deadline = Instant::now() + Duration::from_millis(wait_ms);
                while prod.slots() < DSD_RING_BYTES && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        } else if let Some(ref prod) = self.pcm_prod {
            let wait_ms = ((PCM_RING_SAMPLES as u64 * 1000) / (sr * ch)).saturating_add(500);
            let deadline = Instant::now() + Duration::from_millis(wait_ms);
            while prod.slots() < PCM_RING_SAMPLES && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let out_lat = self
            .driver
            .as_ref()
            .and_then(|d| d.latencies().ok())
            .map(|l| l.out.max(0) as u64)
            .unwrap_or(0);
        let hw_frames = (self.buffer_size as u64 * 2).saturating_add(out_lat);
        let hw_ms = ((hw_frames * 1000) / sr).clamp(10, 1000);
        std::thread::sleep(Duration::from_millis(hw_ms));
    }

    fn close(&mut self) {
        if let Some(ref drv) = self.driver {
            let _ = drv.stop();
        }
        let prev_ptr = ACTIVE_CB.swap(std::ptr::null_mut(), Ordering::AcqRel);
        let wait_start = Instant::now();
        let mut spins = 0u32;
        while CB_IN_FLIGHT.load(Ordering::Acquire) > 0
            && wait_start.elapsed() < Duration::from_millis(250)
        {
            if spins < 100 {
                std::hint::spin_loop();
                spins += 1;
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        if !prev_ptr.is_null() {
            if CB_IN_FLIGHT.load(Ordering::Acquire) == 0 {
                // SAFETY: no callback is in flight and ACTIVE_CB no longer points here.
                unsafe { drop(Arc::from_raw(prev_ptr)) };
            } else if let Ok(mut retired) = RETIRED_CBS.lock() {
                retired.push(prev_ptr as usize);
            }
        }
        if let Some(drv) = self.driver.take() {
            let _ = drv.dispose_buffers();
        }
        self.pcm_prod = None;
        self.dsd_prod = None;
        self.cb_ctx = None;
        self.is_native_dsd = false;
    }
}

impl Drop for AsioBackend {
    fn drop(&mut self) {
        self.close();
    }
}

static CALLBACKS: Callbacks = Callbacks {
    buffer_switch: on_buffer_switch,
    sample_rate_did_change: on_sample_rate_did_change,
    asio_message: on_asio_message,
    buffer_switch_time_info: on_buffer_switch_time_info,
};

/// Real-time ASIO callback: zero allocations, zero locks, zero I/O.
unsafe extern "system" fn on_buffer_switch(double_buffer_index: c_long, _direct_process: Bool) {
    CB_IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    let _guard = InFlightGuard;
    let ptr = ACTIVE_CB.load(Ordering::Acquire);
    if ptr.is_null() {
        return;
    }
    let ctx = unsafe { &*ptr };
    // SAFETY: ASIO serializes `buffer_switch` calls; no other thread mutates `ctx.rt`.
    let rt = unsafe { &mut *ctx.rt.get() };
    let buf_idx = (double_buffer_index.clamp(0, 1)) as usize;
    let frames = ctx.buffer_size;
    let ch = ctx.channels.max(1);
    let paused = ctx.paused.load(Ordering::Relaxed);
    let muted = ctx.muted.load(Ordering::Relaxed);

    if ctx.is_native_dsd {
        // Per ASIO 2.2 DSD spec, bufferSize is in 1-bit DSD samples -> frames / 8 bytes per channel.
        let bytes_per_ch = asio_dsd_bytes_per_channel(frames);
        if bytes_per_ch == 0 {
            return;
        }
        let need_bytes = bytes_per_ch * ch;
        let avail = rt.dsd_cons.slots();
        let copy_bytes = if paused {
            0
        } else {
            (avail.min(need_bytes).min(rt.scratch_u8.len()) / ch) * ch
        };
        if copy_bytes > 0 {
            if let Ok(chunk) = rt.dsd_cons.read_chunk(copy_bytes) {
                let (a, b) = chunk.as_slices();
                rt.scratch_u8[..a.len()].copy_from_slice(a);
                if !b.is_empty() {
                    rt.scratch_u8[a.len()..copy_bytes].copy_from_slice(b);
                }
                chunk.commit_all();
            }
        } else if !paused && avail < need_bytes {
            ctx.dropped_buffers.fetch_add(1, Ordering::Relaxed);
        }
        let cap_u8 = need_bytes.min(rt.scratch_u8.len());
        if muted {
            rt.scratch_u8[..cap_u8].fill(0x69);
        } else if copy_bytes < cap_u8 {
            rt.scratch_u8[copy_bytes..cap_u8].fill(0x69);
        }
        for c in 0..ch {
            let dst_ptr = ctx.buf_ptrs[c][buf_idx].cast::<u8>();
            if dst_ptr.is_null() {
                continue;
            }
            let dst = unsafe { std::slice::from_raw_parts_mut(dst_ptr, bytes_per_ch) };
            pack_asio_dsd_channel(
                ctx.sample_type,
                dst,
                &rt.scratch_u8[..cap_u8],
                c,
                ch,
                bytes_per_ch,
            );
        }
        return;
    }

    let need_samples = frames * ch;
    let clamped_need = need_samples.min(rt.scratch_i32.len());
    let avail = rt.pcm_cons.slots();
    let copy_n = if paused {
        0
    } else {
        (avail.min(clamped_need) / ch) * ch
    };
    if copy_n > 0 {
        if let Ok(chunk) = rt.pcm_cons.read_chunk(copy_n) {
            let (a, b) = chunk.as_slices();
            rt.scratch_i32[..a.len()].copy_from_slice(a);
            if !b.is_empty() {
                rt.scratch_i32[a.len()..copy_n].copy_from_slice(b);
            }
            chunk.commit_all();
        }
        if ctx.is_dop {
            let top = ((rt.scratch_i32[copy_n - ch] as u32) >> 24) as u8;
            if top == 0x05 || top == 0xFA {
                rt.dop_silence_toggle = top == 0x05;
            }
        }
    } else if !paused && avail < ch {
        ctx.dropped_buffers.fetch_add(1, Ordering::Relaxed);
    }
    if muted {
        if ctx.is_dop {
            let end_f = clamped_need / ch;
            for f in 0..end_f {
                let marker: u32 = if rt.dop_silence_toggle { 0xFA } else { 0x05 };
                rt.dop_silence_toggle = !rt.dop_silence_toggle;
                let word = (((marker << 16) | 0x6969) << 8) as i32;
                let base = f * ch;
                rt.scratch_i32[base..base + ch].fill(word);
            }
        } else {
            rt.scratch_i32[..clamped_need].fill(0);
        }
    } else if copy_n < clamped_need {
        if ctx.is_dop {
            let start_f = copy_n / ch;
            let end_f = clamped_need / ch;
            for f in start_f..end_f {
                let marker: u32 = if rt.dop_silence_toggle { 0xFA } else { 0x05 };
                rt.dop_silence_toggle = !rt.dop_silence_toggle;
                let word = (((marker << 16) | 0x6969) << 8) as i32;
                let base = f * ch;
                rt.scratch_i32[base..base + ch].fill(word);
            }
        } else {
            rt.scratch_i32[copy_n..clamped_need].fill(0);
        }
    }

    let sample_bytes = asio_sample_bytes(ctx.sample_type);
    for c in 0..ch {
        let dst_ptr = ctx.buf_ptrs[c][buf_idx].cast::<u8>();
        if dst_ptr.is_null() {
            continue;
        }
        let dst = unsafe { std::slice::from_raw_parts_mut(dst_ptr, frames * sample_bytes) };
        pack_asio_pcm_channel(
            ctx.sample_type,
            dst,
            &rt.scratch_i32[..clamped_need],
            c,
            ch,
            frames,
        );
    }
}

unsafe extern "system" fn on_buffer_switch_time_info(
    params: *mut Time,
    double_buffer_index: c_long,
    direct_process: Bool,
) -> *mut Time {
    unsafe { on_buffer_switch(double_buffer_index, direct_process) };
    params
}

unsafe extern "system" fn on_sample_rate_did_change(_rate: f64) {
    let ptr = ACTIVE_CB.load(Ordering::Acquire);
    if !ptr.is_null() {
        unsafe { (*ptr).reset_requested.store(true, Ordering::Release) };
    }
}

unsafe extern "system" fn on_asio_message(
    selector: MessageSelector,
    value: c_long,
    _message: *const c_void,
    _opt: *const f64,
) -> c_long {
    match selector {
        MessageSelector::SELECTOR_SUPPORTED => {
            let v = MessageSelector(value);
            if matches!(
                v,
                MessageSelector::ENGINE_VERSION
                    | MessageSelector::RESET_REQUEST
                    | MessageSelector::BUFFER_SIZE_CHANGE
                    | MessageSelector::RESYNC_REQUEST
                    | MessageSelector::LATENCIES_CHANGED
                    | MessageSelector::SUPPORTS_TIME_INFO
            ) {
                Bool::TRUE.0
            } else {
                Bool::FALSE.0
            }
        }
        MessageSelector::ENGINE_VERSION => 2,
        MessageSelector::RESET_REQUEST | MessageSelector::BUFFER_SIZE_CHANGE => {
            let ptr = ACTIVE_CB.load(Ordering::Acquire);
            if !ptr.is_null() {
                unsafe { (*ptr).reset_requested.store(true, Ordering::Release) };
            }
            Bool::TRUE.0
        }
        MessageSelector::RESYNC_REQUEST => {
            let ptr = ACTIVE_CB.load(Ordering::Acquire);
            if !ptr.is_null() {
                unsafe { (*ptr).resync_requested.store(true, Ordering::Release) };
            }
            Bool::TRUE.0
        }
        MessageSelector::LATENCIES_CHANGED | MessageSelector::SUPPORTS_TIME_INFO => Bool::TRUE.0,
        _ => Bool::FALSE.0,
    }
}

pub fn asio_dsd_bytes_per_channel(buffer_size_samples: usize) -> usize {
    buffer_size_samples / 8
}

pub fn asio_valid_bits(sample_type: SampleType) -> u8 {
    match sample_type {
        SampleType::PCM_I16_LSB | SampleType::PCM_I16_MSB => 16,
        SampleType::PCM_I32_LSB_16 | SampleType::PCM_I32_MSB_16 => 16,
        SampleType::PCM_I32_LSB_18 | SampleType::PCM_I32_MSB_18 => 18,
        SampleType::PCM_I32_LSB_20 | SampleType::PCM_I32_MSB_20 => 20,
        SampleType::PCM_I24_LSB
        | SampleType::PCM_I24_MSB
        | SampleType::PCM_I32_LSB_24
        | SampleType::PCM_I32_MSB_24
        | SampleType::PCM_F32_LSB
        | SampleType::PCM_F32_MSB => 24,
        SampleType::PCM_I32_LSB
        | SampleType::PCM_I32_MSB
        | SampleType::PCM_F64_LSB
        | SampleType::PCM_F64_MSB => 32,
        _ => 32,
    }
}

pub fn asio_sample_bytes(sample_type: SampleType) -> usize {
    match sample_type {
        SampleType::PCM_I16_LSB | SampleType::PCM_I16_MSB => 2,
        SampleType::PCM_I24_LSB | SampleType::PCM_I24_MSB => 3,
        SampleType::PCM_F64_LSB | SampleType::PCM_F64_MSB => 8,
        SampleType::DSD_I8_LSB_1 | SampleType::DSD_I8_MSB_1 | SampleType::DSD_I8_NER_8 => 1,
        _ => 4,
    }
}

/// Packs one channel of MSB-aligned `i32` PCM samples into the driver's native ASIO buffer format.
pub fn pack_asio_pcm_channel(
    sample_type: SampleType,
    dst: &mut [u8],
    interleaved: &[i32],
    ch_idx: usize,
    channels: usize,
    frames: usize,
) {
    let ch = channels.max(1);
    let step = asio_sample_bytes(sample_type);
    for f in 0..frames {
        let s = interleaved
            .get(f * ch + ch_idx)
            .copied()
            .unwrap_or(0);
        let out = &mut dst[f * step..(f + 1) * step];
        match sample_type {
            SampleType::PCM_I16_LSB => out.copy_from_slice(&((s >> 16) as i16).to_le_bytes()),
            SampleType::PCM_I16_MSB => out.copy_from_slice(&((s >> 16) as i16).to_be_bytes()),
            SampleType::PCM_I24_LSB => out.copy_from_slice(&s.to_le_bytes()[1..4]),
            SampleType::PCM_I24_MSB => out.copy_from_slice(&s.to_be_bytes()[0..3]),
            SampleType::PCM_I32_LSB => out.copy_from_slice(&s.to_le_bytes()),
            SampleType::PCM_I32_MSB => out.copy_from_slice(&s.to_be_bytes()),
            SampleType::PCM_I32_LSB_24 => out.copy_from_slice(&(s >> 8).to_le_bytes()),
            SampleType::PCM_I32_MSB_24 => out.copy_from_slice(&(s >> 8).to_be_bytes()),
            SampleType::PCM_I32_LSB_20 => out.copy_from_slice(&(s >> 12).to_le_bytes()),
            SampleType::PCM_I32_MSB_20 => out.copy_from_slice(&(s >> 12).to_be_bytes()),
            SampleType::PCM_I32_LSB_18 => out.copy_from_slice(&(s >> 14).to_le_bytes()),
            SampleType::PCM_I32_MSB_18 => out.copy_from_slice(&(s >> 14).to_be_bytes()),
            SampleType::PCM_I32_LSB_16 => out.copy_from_slice(&(s >> 16).to_le_bytes()),
            SampleType::PCM_I32_MSB_16 => out.copy_from_slice(&(s >> 16).to_be_bytes()),
            SampleType::PCM_F32_LSB => {
                let v = (s as f64 / (i32::MAX as f64 + 1.0)) as f32;
                out.copy_from_slice(&v.to_le_bytes());
            }
            SampleType::PCM_F32_MSB => {
                let v = (s as f64 / (i32::MAX as f64 + 1.0)) as f32;
                out.copy_from_slice(&v.to_be_bytes());
            }
            SampleType::PCM_F64_LSB => {
                let v = s as f64 / (i32::MAX as f64 + 1.0);
                out.copy_from_slice(&v.to_le_bytes());
            }
            SampleType::PCM_F64_MSB => {
                let v = s as f64 / (i32::MAX as f64 + 1.0);
                out.copy_from_slice(&v.to_be_bytes());
            }
            _ => out.fill(0),
        }
    }
}

/// Packs one channel of MSB-first 1-bit DSD bytes into a native ASIO DSD buffer (`0x69` silence fill).
pub fn pack_asio_dsd_channel(
    sample_type: SampleType,
    dst: &mut [u8],
    interleaved: &[u8],
    ch_idx: usize,
    channels: usize,
    bytes_per_ch: usize,
) {
    let ch = channels.max(1);
    let reverse = sample_type == SampleType::DSD_I8_LSB_1;
    for i in 0..bytes_per_ch {
        let raw = interleaved.get(i * ch + ch_idx).copied().unwrap_or(0x69);
        dst[i] = if reverse { raw.reverse_bits() } else { raw };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_devices_never_panics_or_errors_without_asio_drivers() {
        let backend = AsioBackend::new();
        assert!(backend.list_devices().is_ok());
    }

    #[test]
    fn pack_asio_pcm_formats_match_expected_layouts() {
        let samples = [0x1234_5600_i32, -0x2000_0000_i32];
        let mut dst16 = [0u8; 2];
        pack_asio_pcm_channel(SampleType::PCM_I16_LSB, &mut dst16, &samples, 0, 2, 1);
        assert_eq!(dst16, 0x1234_i16.to_le_bytes());

        let mut dst24 = [0u8; 3];
        pack_asio_pcm_channel(SampleType::PCM_I24_LSB, &mut dst24, &samples, 0, 2, 1);
        assert_eq!(dst24, [0x56, 0x34, 0x12]);

        let mut dst32 = [0u8; 4];
        pack_asio_pcm_channel(SampleType::PCM_I32_LSB, &mut dst32, &samples, 0, 2, 1);
        assert_eq!(dst32, 0x1234_5600_i32.to_le_bytes());

        let mut dst32_24 = [0u8; 4];
        pack_asio_pcm_channel(SampleType::PCM_I32_LSB_24, &mut dst32_24, &samples, 0, 2, 1);
        assert_eq!(dst32_24, (0x1234_5600_i32 >> 8).to_le_bytes());

        let mut dstf32 = [0u8; 4];
        pack_asio_pcm_channel(SampleType::PCM_F32_LSB, &mut dstf32, &samples, 1, 2, 1);
        let fv = f32::from_le_bytes(dstf32);
        assert!((fv + 0.25).abs() < 1e-6);

        let mut dstf64 = [0u8; 8];
        pack_asio_pcm_channel(SampleType::PCM_F64_LSB, &mut dstf64, &samples, 1, 2, 1);
        let dv = f64::from_le_bytes(dstf64);
        assert!((dv + 0.25).abs() < 1e-9);
    }

    #[test]
    fn pack_asio_dsd_handles_msb_lsb_and_silence_fill() {
        let interleaved = [0b1011_0001_u8, 0xAA];
        let mut msb = [0u8; 2];
        pack_asio_dsd_channel(SampleType::DSD_I8_MSB_1, &mut msb, &interleaved, 0, 2, 2);
        assert_eq!(msb, [0b1011_0001_u8, 0x69]);

        let mut lsb = [0u8; 2];
        pack_asio_dsd_channel(SampleType::DSD_I8_LSB_1, &mut lsb, &interleaved, 0, 2, 2);
        assert_eq!(lsb, [0b1000_1101_u8, 0x69_u8.reverse_bits()]);
    }

    #[test]
    fn asio_dsd_buffer_byte_count_and_valid_bits() {
        assert_eq!(asio_dsd_bytes_per_channel(512), 64);
        assert_eq!(asio_dsd_bytes_per_channel(1024), 128);
        assert_eq!(asio_dsd_bytes_per_channel(4), 0);
        assert_eq!(asio_valid_bits(SampleType::PCM_I16_LSB), 16);
        assert_eq!(asio_valid_bits(SampleType::PCM_I24_LSB), 24);
        assert_eq!(asio_valid_bits(SampleType::PCM_I32_LSB_24), 24);
        assert_eq!(asio_valid_bits(SampleType::PCM_I32_LSB), 32);
        assert_eq!(asio_valid_bits(SampleType::PCM_F32_LSB), 24);
        assert_eq!(asio_valid_bits(SampleType::PCM_F64_LSB), 32);
    }
}
