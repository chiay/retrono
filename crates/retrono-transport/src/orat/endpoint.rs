use crate::discovery::MdnsHandle;
use crate::framing::{
    MAX_CONTROL_FRAME_LEN, read_frame_limited, read_frame_with_timeout, write_frame,
};
use crate::orat::clock::{DriftCompensator, monotonic_ns};
use crate::orat::protocol::{OratAudioPacket, OratControlMsg, constant_time_eq};
use retrono_audio::BackendFactory;
use retrono_core::{
    AudioFormat, CoreError, CoreResult, EndpointCapabilities, OutputBackend, OutputConfig,
    OutputMode,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::mpsc;

const EP_PCM_RING_SAMPLES: usize = 262_144;
const EP_DSD_RING_BYTES: usize = 262_144;
const EP_CONSUME_SAMPLES: usize = 16_384;
const EP_CONSUME_DSD: usize = 16_384;
const NACK_RETRY_NS: u64 = 20_000_000;
const NACK_MAX_RETRIES: u32 = 15;
const DRAIN_GRACE_MS: u64 = 400;
const ENDPOINT_HELLO_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct OratEndpointConfig {
    pub id: String,
    pub name: String,
    pub control_bind: SocketAddr,
    pub audio_bind: SocketAddr,
    pub clock_priority: u8,
    pub enable_mdns: bool,
    pub jitter_target_ms: u32,
    pub max_jitter_packets: usize,
    pub device_id: Option<String>,
    pub output_mode: OutputMode,
    pub auth_token: Option<String>,
}

impl Default for OratEndpointConfig {
    fn default() -> Self {
        Self {
            id: "orat-bridge-1".into(),
            name: "Retrono Bridge".into(),
            control_bind: "127.0.0.1:9410".parse().unwrap(),
            audio_bind: "127.0.0.1:9411".parse().unwrap(),
            clock_priority: 50,
            enable_mdns: true,
            jitter_target_ms: 80,
            max_jitter_packets: 512,
            device_id: None,
            output_mode: OutputMode::Exclusive,
            auth_token: None,
        }
    }
}

pub fn validate_volume(volume: f32) -> Option<f32> {
    if volume.is_finite() && (0.0..=1.0).contains(&volume) {
        Some(volume)
    } else {
        None
    }
}

fn is_authorized_udp_packet(
    active_peer: Option<(IpAddr, u32)>,
    client_ip: IpAddr,
    src_ip: IpAddr,
    pkt_stream_id: u32,
) -> bool {
    let client_ip = client_ip.to_canonical();
    let src_ip = src_ip.to_canonical();
    active_peer == Some((client_ip, pkt_stream_id)) && src_ip == client_ip
}

pub fn resolve_endpoint_device(requested: Option<&str>, configured: Option<&str>) -> Option<String> {
    requested
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| configured.map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_string)
}

#[derive(Debug, Default)]
pub struct EndpointSyncStats {
    pub started_at_ns: AtomicU64,
    pub scheduled_play_at_ns: AtomicU64,
    pub last_drift_us: AtomicI64,
    pub played_frames: AtomicU64,
    pub packets_received: AtomicU64,
    pub nacks_sent: AtomicU64,
}

pub struct OratEndpointServer {
    control_addr: SocketAddr,
    audio_addr: SocketAddr,
    stats: Arc<EndpointSyncStats>,
    shutdown: Arc<AtomicBool>,
    _mdns: Option<MdnsHandle>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl OratEndpointServer {
    pub async fn start(
        cfg: OratEndpointConfig,
        backend_factory: BackendFactory,
    ) -> CoreResult<Self> {
        let tcp = TcpListener::bind(cfg.control_bind).await?;
        let control_addr = tcp.local_addr()?;
        let udp = Arc::new(UdpSocket::bind(cfg.audio_bind).await?);
        let audio_addr = udp.local_addr()?;

        let mdns = if cfg.enable_mdns {
            let handle = MdnsHandle::new().ok();
            if let Some(ref h) = handle {
                h.advertise_endpoint(
                    &cfg.id,
                    &cfg.name,
                    control_addr.port(),
                    audio_addr.port(),
                    cfg.clock_priority,
                );
            }
            handle
        } else {
            None
        };

        let stats = Arc::new(EndpointSyncStats::default());
        let shutdown = Arc::new(AtomicBool::new(false));
        let active_udp_peer: Arc<Mutex<Option<(IpAddr, u32)>>> = Arc::new(Mutex::new(None));
        let stop_flag = shutdown.clone();
        let stats_c = stats.clone();

        let task = tokio::spawn(async move {
            loop {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                tokio::select! {
                    res = tcp.accept() => {
                        let Ok((stream, peer)) = res else {
                            continue;
                        };
                        let cfg_c = cfg.clone();
                        let udp_c = udp.clone();
                        let bf = backend_factory.clone();
                        let st = stats_c.clone();
                        let sf = stop_flag.clone();
                        let aup = active_udp_peer.clone();
                        tokio::spawn(async move {
                            let _ = handle_client(stream, peer.ip(), udp_c, cfg_c, bf, st, sf, aup).await;
                        });
                    }
                    _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                }
            }
        });

        Ok(Self {
            control_addr,
            audio_addr,
            stats,
            shutdown,
            _mdns: mdns,
            task: Some(task),
        })
    }

    pub fn control_addr(&self) -> SocketAddr {
        self.control_addr
    }

    pub fn audio_addr(&self) -> SocketAddr {
        self.audio_addr
    }

    pub fn sync_stats(&self) -> Arc<EndpointSyncStats> {
        self.stats.clone()
    }

    pub fn shutdown(mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Drop for OratEndpointServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

enum EpOutCtrl {
    Pause,
    Resume,
    Drain(flume::Sender<()>),
    Stop,
}

struct EndpointAudioOut {
    pcm_prod: Producer<i32>,
    dsd_prod: Producer<u8>,
    ctrl_tx: flume::Sender<EpOutCtrl>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    ring_frames: Arc<AtomicU64>,
    channels: usize,
    join: Option<std::thread::JoinHandle<()>>,
}

impl EndpointAudioOut {
    fn spawn(backend: Box<dyn OutputBackend>, channels: usize) -> Self {
        let ch = channels.max(1);
        let (pcm_prod, pcm_cons) = RingBuffer::<i32>::new(EP_PCM_RING_SAMPLES);
        let (dsd_prod, dsd_cons) = RingBuffer::<u8>::new(EP_DSD_RING_BYTES);
        let (ctrl_tx, ctrl_rx) = flume::unbounded();
        let paused = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let ring_frames = Arc::new(AtomicU64::new(0));

        let p_c = paused.clone();
        let s_c = stopped.clone();
        let rf_c = ring_frames.clone();
        let join = std::thread::Builder::new()
            .name("orat-ep-out".into())
            .spawn(move || {
                run_endpoint_audio_out(backend, pcm_cons, dsd_cons, ctrl_rx, ch, p_c, s_c, rf_c);
            })
            .expect("failed to spawn orat endpoint audio thread");

        Self {
            pcm_prod,
            dsd_prod,
            ctrl_tx,
            paused,
            stopped,
            ring_frames,
            channels: ch,
            join: Some(join),
        }
    }

    fn buffered_frames(&self) -> u64 {
        self.ring_frames.load(Ordering::Relaxed)
    }

    fn try_push_pcm(&mut self, samples: &[i32]) -> bool {
        if samples.is_empty() {
            return true;
        }
        if self.pcm_prod.slots() < samples.len() {
            return false;
        }
        if let Ok(mut chunk) = self.pcm_prod.write_chunk(samples.len()) {
            let (a, b) = chunk.as_mut_slices();
            let n1 = a.len();
            a.copy_from_slice(&samples[..n1]);
            if !b.is_empty() {
                b.copy_from_slice(&samples[n1..]);
            }
            chunk.commit_all();
            self.ring_frames
                .fetch_add((samples.len() / self.channels) as u64, Ordering::Relaxed);
            return true;
        }
        false
    }

    fn try_push_dsd(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return true;
        }
        if self.dsd_prod.slots() < bytes.len() {
            return false;
        }
        if let Ok(mut chunk) = self.dsd_prod.write_chunk(bytes.len()) {
            let (a, b) = chunk.as_mut_slices();
            let n1 = a.len();
            a.copy_from_slice(&bytes[..n1]);
            if !b.is_empty() {
                b.copy_from_slice(&bytes[n1..]);
            }
            chunk.commit_all();
            self.ring_frames
                .fetch_add((bytes.len() / (self.channels * 2)) as u64, Ordering::Relaxed);
            return true;
        }
        false
    }

    fn pause(&self) {
        self.paused.store(true, Ordering::Release);
        let _ = self.ctrl_tx.send(EpOutCtrl::Pause);
    }

    fn resume(&self) {
        self.paused.store(false, Ordering::Release);
        let _ = self.ctrl_tx.send(EpOutCtrl::Resume);
    }

    fn start_drain(&self) -> flume::Receiver<()> {
        let (tx, rx) = flume::bounded(1);
        let _ = self.ctrl_tx.send(EpOutCtrl::Drain(tx));
        rx
    }

    fn close_and_drain(&mut self) {
        let rx = self.start_drain();
        let _ = rx.recv_timeout(Duration::from_secs(3));
        self.stopped.store(true, Ordering::Release);
        let _ = self.ctrl_tx.send(EpOutCtrl::Stop);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }

    fn close_immediate(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.ctrl_tx.send(EpOutCtrl::Stop);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for EndpointAudioOut {
    fn drop(&mut self) {
        self.close_immediate();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_endpoint_audio_out(
    mut backend: Box<dyn OutputBackend>,
    mut pcm_cons: Consumer<i32>,
    mut dsd_cons: Consumer<u8>,
    ctrl_rx: flume::Receiver<EpOutCtrl>,
    channels: usize,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    ring_frames: Arc<AtomicU64>,
) {
    let ch = channels.max(1);
    let pair_stride = ch * 2;
    let mut pcm_buf = vec![0i32; EP_CONSUME_SAMPLES];
    let mut dsd_buf = vec![0u8; EP_CONSUME_DSD];

    let flush_pcm = |cons: &mut Consumer<i32>,
                     backend: &mut dyn OutputBackend,
                     buf: &mut [i32],
                     rf: &AtomicU64|
     -> Option<usize> {
        let avail = cons.slots();
        let max_s = (buf.len() / ch) * ch;
        let take = (avail.min(max_s) / ch) * ch;
        if take == 0 {
            return Some(0);
        }
        let Ok(chunk) = cons.read_chunk(take) else {
            return Some(0);
        };
        let (a, b) = chunk.as_slices();
        let n1 = a.len();
        buf[..n1].copy_from_slice(a);
        if !b.is_empty() {
            buf[n1..take].copy_from_slice(b);
        }
        match backend.write_i32(&buf[..take], ch) {
            Ok(frames) => {
                let consumed = (frames * ch).min(take);
                chunk.commit(consumed);
                if frames > 0 {
                    let _ = rf.try_update(Ordering::AcqRel, Ordering::Relaxed, |v| {
                        Some(v.saturating_sub(frames as u64))
                    });
                }
                Some(frames)
            }
            Err(_) => {
                chunk.commit(0);
                None
            }
        }
    };

    let flush_dsd = |cons: &mut Consumer<u8>,
                     backend: &mut dyn OutputBackend,
                     buf: &mut [u8],
                     rf: &AtomicU64|
     -> Option<usize> {
        let avail = cons.slots();
        let max_b = (buf.len() / pair_stride) * pair_stride;
        let take = (avail.min(max_b) / pair_stride) * pair_stride;
        if take == 0 {
            return Some(0);
        }
        let Ok(chunk) = cons.read_chunk(take) else {
            return Some(0);
        };
        let (a, b) = chunk.as_slices();
        let n1 = a.len();
        buf[..n1].copy_from_slice(a);
        if !b.is_empty() {
            buf[n1..take].copy_from_slice(b);
        }
        match backend.write_dsd_bytes(&buf[..take], ch) {
            Ok(bytes) => {
                let consumed = bytes.min(take);
                chunk.commit(consumed);
                if consumed > 0 {
                    let _ = rf.try_update(Ordering::AcqRel, Ordering::Relaxed, |v| {
                        Some(v.saturating_sub((consumed / pair_stride) as u64))
                    });
                }
                Some(consumed)
            }
            Err(_) => {
                chunk.commit(0);
                None
            }
        }
    };

    loop {
        while let Ok(ctrl) = ctrl_rx.try_recv() {
            match ctrl {
                EpOutCtrl::Pause => backend.pause(),
                EpOutCtrl::Resume => backend.resume(),
                EpOutCtrl::Drain(ack) => {
                    let mut stalls = 0u32;
                    while !stopped.load(Ordering::Acquire)
                        && (pcm_cons.slots() >= ch || dsd_cons.slots() >= pair_stride)
                    {
                        let mut wrote = false;
                        if dsd_cons.slots() >= pair_stride {
                            match flush_dsd(&mut dsd_cons, &mut *backend, &mut dsd_buf, &ring_frames) {
                                Some(n) if n > 0 => wrote = true,
                                None => break,
                                _ => {}
                            }
                        }
                        if pcm_cons.slots() >= ch {
                            match flush_pcm(&mut pcm_cons, &mut *backend, &mut pcm_buf, &ring_frames) {
                                Some(n) if n > 0 => wrote = true,
                                None => break,
                                _ => {}
                            }
                        }
                        if wrote {
                            stalls = 0;
                        } else {
                            stalls += 1;
                            if stalls > 1500 {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                    backend.drain();
                    let _ = ack.send(());
                }
                EpOutCtrl::Stop => {
                    backend.close();
                    return;
                }
            }
        }

        if stopped.load(Ordering::Acquire) {
            backend.close();
            return;
        }
        if paused.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let mut did_work = false;
        if dsd_cons.slots() >= pair_stride {
            match flush_dsd(&mut dsd_cons, &mut *backend, &mut dsd_buf, &ring_frames) {
                Some(n) if n > 0 => did_work = true,
                None => {
                    backend.close();
                    return;
                }
                _ => {}
            }
        }
        if pcm_cons.slots() >= ch {
            match flush_pcm(&mut pcm_cons, &mut *backend, &mut pcm_buf, &ring_frames) {
                Some(n) if n > 0 => did_work = true,
                None => {
                    backend.close();
                    return;
                }
                _ => {}
            }
        }
        if !did_work {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

struct ActiveStream {
    stream_id: u32,
    format: AudioFormat,
    is_dsd: bool,
    play_at_ns: Option<u64>,
    playout_origin_ns: u64,
    is_group_slave: bool,
    jitter_target_frames: u64,
    audio_out: EndpointAudioOut,
    next_seq: u32,
    started_playout: bool,
    paused: bool,
    buffered_frames: u64,
    consumed_frames: u64,
    reorder: BTreeMap<u32, OratAudioPacket>,
    drift: DriftCompensator,
    pcm_scratch: Vec<i32>,
    drift_scratch: Vec<i32>,
    pending_drift: Vec<i32>,
    pending_drift_pos: usize,
    last_nack_seq: Option<u32>,
    last_nack_ns: u64,
    nack_retries: u32,
    last_feedback_ns: u64,
    drain_wait: Option<(u32, Instant)>,
    drain_started: bool,
}

impl ActiveStream {
    fn drain_ready(&mut self, stats: &EndpointSyncStats) -> Vec<u32> {
        if self.paused {
            return Vec::new();
        }
        let now = monotonic_ns();
        if !self.started_playout {
            if let Some(target_ns) = self.play_at_ns {
                if now < target_ns {
                    let wait = target_ns - now;
                    // Never busy-spin the Tokio control task for long windows; only tighten the final <=1.5 ms.
                    if wait > 1_500_000 {
                        return Vec::new();
                    }
                    while monotonic_ns() < target_ns {
                        std::hint::spin_loop();
                    }
                }
                self.started_playout = true;
                let started = monotonic_ns();
                self.playout_origin_ns = started;
                stats.started_at_ns.store(started, Ordering::Release);
                stats.scheduled_play_at_ns.store(target_ns, Ordering::Release);
                let err_us = (started as i128 - target_ns as i128) as i64 / 1_000;
                stats.last_drift_us.store(err_us, Ordering::Relaxed);
            } else if self.buffered_frames >= self.jitter_target_frames || self.reorder.len() >= 2 {
                self.started_playout = true;
                self.playout_origin_ns = now;
                stats.started_at_ns.store(now, Ordering::Release);
            } else {
                return Vec::new();
            }
        }

        let ch = self.format.channels.max(1) as usize;
        let sr = self.format.sample_rate.max(1) as u128;

        // First flush any previously resampled drift output so packets are never double-fed into DriftCompensator.
        if self.pending_drift_pos < self.pending_drift.len() {
            if self
                .audio_out
                .try_push_pcm(&self.pending_drift[self.pending_drift_pos..])
            {
                self.pending_drift.clear();
                self.pending_drift_pos = 0;
            } else {
                return Vec::new();
            }
        }

        while let Some(pkt) = self.reorder.get(&self.next_seq) {
            let (pushed, frames) = if pkt.is_dsd() {
                let f = (pkt.payload.len() / (ch * 2)) as u64;
                (self.audio_out.try_push_dsd(&pkt.payload), f)
            } else if pkt.is_pcm_i32() {
                self.pcm_scratch.clear();
                self.pcm_scratch.reserve(pkt.payload.len() / 4);
                for chunk in pkt.payload.chunks_exact(4) {
                    self.pcm_scratch
                        .push(i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
                let f = (self.pcm_scratch.len() / ch) as u64;
                if self.is_group_slave && !pkt.is_dop() {
                    let played_frames = self
                        .consumed_frames
                        .saturating_sub(self.audio_out.buffered_frames());
                    let expected_ns = self.playout_origin_ns.saturating_add(
                        (played_frames as u128 * 1_000_000_000u128 / sr) as u64,
                    );
                    let err_us = (monotonic_ns() as i128 - expected_ns as i128) as i64 / 1_000;
                    stats.last_drift_us.store(err_us, Ordering::Relaxed);
                    self.drift
                        .process_i32(&self.pcm_scratch, err_us as f64, &mut self.drift_scratch);
                    if !self.audio_out.try_push_pcm(&self.drift_scratch) {
                        // Consume the packet from reorder now and stash resampled output in pending_drift.
                        self.pending_drift.clear();
                        self.pending_drift.extend_from_slice(&self.drift_scratch);
                        self.pending_drift_pos = 0;
                        self.reorder.remove(&self.next_seq);
                        self.next_seq = self.next_seq.wrapping_add(1);
                        self.last_nack_seq = None;
                        self.nack_retries = 0;
                        self.buffered_frames = self.buffered_frames.saturating_sub(f);
                        self.consumed_frames += f;
                        stats.played_frames.fetch_add(f, Ordering::Relaxed);
                        break;
                    }
                    (true, f)
                } else {
                    (self.audio_out.try_push_pcm(&self.pcm_scratch), f)
                }
            } else {
                (true, 0)
            };
            if !pushed {
                // Output ring is full; leave packet in reorder queue and retry on next tick.
                break;
            }
            self.reorder.remove(&self.next_seq);
            self.next_seq = self.next_seq.wrapping_add(1);
            self.last_nack_seq = None;
            self.nack_retries = 0;
            self.buffered_frames = self.buffered_frames.saturating_sub(frames);
            self.consumed_frames += frames;
            stats.played_frames.fetch_add(frames, Ordering::Relaxed);
        }

        // Request selective NACK with timed retries so double packet loss never deadlocks playout.
        let mut missing = Vec::new();
        if let Some((&highest, _)) = self.reorder.iter().next_back() {
            if highest > self.next_seq {
                let now_ns = monotonic_ns();
                let should_send = if self.last_nack_seq != Some(self.next_seq) {
                    self.last_nack_seq = Some(self.next_seq);
                    self.nack_retries = 0;
                    true
                } else if now_ns.saturating_sub(self.last_nack_ns) >= NACK_RETRY_NS {
                    self.nack_retries += 1;
                    if self.nack_retries >= NACK_MAX_RETRIES {
                        // Skip permanently lost packet after bounded retries to prevent deadlock.
                        self.next_seq = self.next_seq.wrapping_add(1);
                        self.last_nack_seq = None;
                        self.nack_retries = 0;
                        false
                    } else {
                        true
                    }
                } else {
                    false
                };
                if should_send {
                    self.last_nack_ns = now_ns;
                    let gap = highest.saturating_sub(self.next_seq).min(16);
                    for s in 0..gap {
                        let candidate = self.next_seq.wrapping_add(s);
                        if !self.reorder.contains_key(&candidate) {
                            missing.push(candidate);
                        }
                    }
                }
            }
        }
        missing
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_client(
    stream: TcpStream,
    peer_ip: IpAddr,
    udp: Arc<UdpSocket>,
    cfg: OratEndpointConfig,
    backend_factory: BackendFactory,
    stats: Arc<EndpointSyncStats>,
    shutdown: Arc<AtomicBool>,
    active_udp_peer: Arc<Mutex<Option<(IpAddr, u32)>>>,
) -> CoreResult<()> {
    let _ = stream.set_nodelay(true);
    let client_ip = peer_ip.to_canonical();
    let (mut reader, mut writer) = stream.into_split();

    let caps = EndpointCapabilities {
        max_sample_rate: 384_000,
        max_bit_depth: 32,
        supports_native_dsd: true,
        supports_dop: true,
        supports_hardware_volume: false,
        hardware_delay_ms: 0,
        clock_priority: cfg.clock_priority,
    };

    // Require Hello as the very first message before allowing any control command or device access.
    let hello = read_frame_with_timeout::<_, OratControlMsg>(
        &mut reader,
        MAX_CONTROL_FRAME_LEN,
        ENDPOINT_HELLO_TIMEOUT,
    )
    .await;
    let provided_token = match hello {
        Ok(Some(OratControlMsg::Hello { auth_token, .. })) => auth_token,
        _ => return Ok(()),
    };
    if let Some(ref expected) = cfg.auth_token {
        let valid = provided_token
            .as_deref()
            .is_some_and(|p| constant_time_eq(p.as_bytes(), expected.as_bytes()));
        if !valid {
            return Ok(());
        }
    }

    let devices = (backend_factory)().list_devices().unwrap_or_default();
    if write_frame(
        &mut writer,
        &OratControlMsg::HelloAck {
            endpoint_id: cfg.id.clone(),
            endpoint_name: cfg.name.clone(),
            audio_port: udp.local_addr()?.port(),
            capabilities: caps.clone(),
            devices,
            active_device_id: cfg.device_id.clone(),
        },
    )
    .await
    .is_err()
    {
        return Ok(());
    }

    let (in_tx, mut in_rx) = mpsc::channel::<OratControlMsg>(128);
    let reader_task = tokio::spawn(async move {
        while let Ok(Some(msg)) =
            read_frame_limited::<_, OratControlMsg>(&mut reader, MAX_CONTROL_FRAME_LEN).await
        {
            if in_tx.send(msg).await.is_err() {
                break;
            }
        }
    });
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<OratControlMsg>(128);

    let writer_task = tokio::spawn(async move {
        while let Some(msg) = ctrl_rx.recv().await {
            if write_frame(&mut writer, &msg).await.is_err() {
                break;
            }
        }
    });

    let mut active: Option<ActiveStream> = None;
    let mut udp_buf = vec![0u8; 2048];
    let mut tick = tokio::time::interval(Duration::from_millis(2));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        tokio::select! {
            msg_opt = in_rx.recv() => {
                let Some(msg) = msg_opt else {
                    break;
                };
                match msg {
                    OratControlMsg::Hello { .. } => {
                        let devices = (backend_factory)().list_devices().unwrap_or_default();
                        let _ = ctrl_tx.send(OratControlMsg::HelloAck {
                            endpoint_id: cfg.id.clone(),
                            endpoint_name: cfg.name.clone(),
                            audio_port: udp.local_addr()?.port(),
                            capabilities: caps.clone(),
                            devices,
                            active_device_id: cfg.device_id.clone(),
                        }).await;
                    }
                    OratControlMsg::ClockPing { seq, t1_ns } => {
                        let t2_ns = monotonic_ns();
                        let t3_ns = monotonic_ns();
                        let _ = ctrl_tx.send(OratControlMsg::ClockPong {
                            seq,
                            t1_ns,
                            t2_ns,
                            t3_ns,
                        }).await;
                    }
                    OratControlMsg::OpenStream {
                        stream_id,
                        format,
                        is_dsd,
                        is_dop,
                        play_at_ns,
                        is_group_slave,
                        jitter_target_ms,
                        device_id,
                        mode,
                    } => {
                        if let Some(mut prev) = active.take() {
                            let mut guard = active_udp_peer.lock().unwrap();
                            if *guard == Some((client_ip, prev.stream_id)) {
                                *guard = None;
                            }
                            prev.audio_out.close_immediate();
                        }
                        let mut backend = (backend_factory)();
                        backend.set_dop_mode(is_dop);
                        let chosen_device =
                            resolve_endpoint_device(device_id.as_deref(), cfg.device_id.as_deref());
                        let effective_mode = if device_id
                            .as_deref()
                            .is_some_and(|s| !s.trim().is_empty())
                        {
                            mode
                        } else {
                            cfg.output_mode
                        };
                        let out_cfg = OutputConfig {
                            device_id: chosen_device,
                            mode: effective_mode,
                            ..Default::default()
                        };
                        let open_res = match backend.open(format, &out_cfg) {
                            Ok(stage) => Ok(stage),
                            Err(first_err) if out_cfg.device_id.is_some() => {
                                eprintln!(
                                    "retrono-bridge: failed to open device {:?} ({first_err}); falling back to default",
                                    out_cfg.device_id
                                );
                                let fallback_cfg = OutputConfig {
                                    device_id: None,
                                    mode: effective_mode,
                                    ..Default::default()
                                };
                                backend.open(format, &fallback_cfg)
                            }
                            Err(e) => Err(e),
                        };
                        match open_res {
                            Ok(stage) => {
                                let target_frames = (format.sample_rate as u64 * jitter_target_ms as u64) / 1000;
                                let audio_out = EndpointAudioOut::spawn(backend, format.channels as usize);
                                active = Some(ActiveStream {
                                    stream_id,
                                    format,
                                    is_dsd,
                                    play_at_ns,
                                    playout_origin_ns: 0,
                                    is_group_slave,
                                    jitter_target_frames: target_frames,
                                    audio_out,
                                    next_seq: 0,
                                    started_playout: false,
                                    paused: false,
                                    buffered_frames: 0,
                                    consumed_frames: 0,
                                    reorder: BTreeMap::new(),
                                    drift: DriftCompensator::new(format.channels as usize),
                                    pcm_scratch: Vec::with_capacity(512),
                                    drift_scratch: Vec::with_capacity(512),
                                    pending_drift: Vec::new(),
                                    pending_drift_pos: 0,
                                    last_nack_seq: None,
                                    last_nack_ns: 0,
                                    nack_retries: 0,
                                    last_feedback_ns: monotonic_ns(),
                                    drain_wait: None,
                                    drain_started: false,
                                });
                                *active_udp_peer.lock().unwrap() = Some((client_ip, stream_id));
                                let _ = ctrl_tx.send(OratControlMsg::StreamOpened {
                                    stream_id,
                                    audio_port: udp.local_addr()?.port(),
                                    output_stage: Some(stage),
                                }).await;
                            }
                            Err(e) => {
                                let _ = ctrl_tx.send(OratControlMsg::StreamError {
                                    stream_id,
                                    message: e.to_string(),
                                }).await;
                            }
                        }
                    }
                    OratControlMsg::Pause { .. } => {
                        if let Some(s) = active.as_mut() {
                            s.paused = true;
                            s.audio_out.pause();
                        }
                    }
                    OratControlMsg::Resume { .. } => {
                        if let Some(s) = active.as_mut() {
                            s.paused = false;
                            s.audio_out.resume();
                        }
                    }
                    OratControlMsg::Drain { final_seq, .. } => {
                        if let Some(s) = active.as_mut() {
                            // Force playout and wait for final_seq (or grace window) before draining hardware.
                            s.started_playout = true;
                            s.play_at_ns = None;
                            s.drain_wait = Some((final_seq, Instant::now()));
                            s.drain_started = false;
                            let _ = s.drain_ready(&stats);
                        }
                    }
                    OratControlMsg::SetVolume { volume, muted } => {
                        if let Some(validated) = validate_volume(volume) {
                            let _ = (validated, muted);
                        }
                    }
                    OratControlMsg::CloseStream { .. } => {
                        if let Some(mut s) = active.take() {
                            {
                                let mut guard = active_udp_peer.lock().unwrap();
                                if *guard == Some((client_ip, s.stream_id)) {
                                    *guard = None;
                                }
                            }
                            s.started_playout = true;
                            s.play_at_ns = None;
                            let _ = s.drain_ready(&stats);
                            if s.is_group_slave {
                                s.drift.flush_i32(&mut s.drift_scratch);
                                if !s.drift_scratch.is_empty() {
                                    let _ = s.audio_out.try_push_pcm(&s.drift_scratch);
                                }
                            }
                            s.audio_out.close_and_drain();
                        }
                    }
                    _ => {}
                }
            }
            udp_res = udp.recv_from(&mut udp_buf) => {
                let Ok((n, src)) = udp_res else {
                    continue;
                };
                if let Some(pkt) = OratAudioPacket::decode(&udp_buf[..n]) {
                    let Some(s) = active.as_mut() else {
                        continue;
                    };
                    let authorized_peer = *active_udp_peer.lock().unwrap();
                    if !is_authorized_udp_packet(authorized_peer, client_ip, src.ip(), pkt.stream_id)
                        || pkt.stream_id != s.stream_id
                    {
                        continue;
                    }
                    stats.packets_received.fetch_add(1, Ordering::Relaxed);
                    if pkt.seq >= s.next_seq
                        && s.reorder.len() < cfg.max_jitter_packets
                        && !s.reorder.contains_key(&pkt.seq)
                    {
                        let ch = s.format.channels.max(1) as u64;
                        let frames = if pkt.is_dsd() {
                            pkt.payload.len() as u64 / (ch * 2)
                        } else {
                            pkt.payload.len() as u64 / (ch * 4)
                        };
                        s.buffered_frames += frames;
                        s.reorder.insert(pkt.seq, pkt);
                        let missing = s.drain_ready(&stats);
                        if !missing.is_empty() {
                            stats.nacks_sent.fetch_add(missing.len() as u64, Ordering::Relaxed);
                            let _ = ctrl_tx.try_send(OratControlMsg::Nack {
                                stream_id: s.stream_id,
                                missing_seqs: missing,
                            });
                        }
                        let _ = s.is_dsd;
                    }
                }
            }
            _ = tick.tick() => {
                if let Some(s) = active.as_mut() {
                    let missing = s.drain_ready(&stats);
                    if !missing.is_empty() {
                        stats.nacks_sent.fetch_add(missing.len() as u64, Ordering::Relaxed);
                        let _ = ctrl_tx.try_send(OratControlMsg::Nack {
                            stream_id: s.stream_id,
                            missing_seqs: missing,
                        });
                    }
                    let now = monotonic_ns();
                    if now.saturating_sub(s.last_feedback_ns) > 25_000_000 {
                        s.last_feedback_ns = now;
                        let total_buf = s.buffered_frames + s.audio_out.buffered_frames();
                        let _ = ctrl_tx.try_send(OratControlMsg::BufferFeedback {
                            stream_id: s.stream_id,
                            buffered_frames: total_buf,
                            consumed_frames: s.consumed_frames,
                            target_frames: s.jitter_target_frames,
                        });
                    }
                    if let Some((final_seq, since)) = s.drain_wait {
                        if !s.drain_started
                            && ((s.next_seq >= final_seq && s.reorder.is_empty())
                                || since.elapsed() >= Duration::from_millis(DRAIN_GRACE_MS))
                        {
                            s.drain_started = true;
                            if s.is_group_slave {
                                s.drift.flush_i32(&mut s.drift_scratch);
                                if !s.drift_scratch.is_empty() {
                                    let _ = s.audio_out.try_push_pcm(&s.drift_scratch);
                                }
                            }
                            let done_rx = s.audio_out.start_drain();
                            let tx_c = ctrl_tx.clone();
                            let sid = s.stream_id;
                            tokio::task::spawn_blocking(move || {
                                let _ = done_rx.recv_timeout(Duration::from_secs(3));
                                let _ = tx_c.try_send(OratControlMsg::DrainComplete {
                                    stream_id: sid,
                                });
                            });
                        }
                    }
                }
            }
        }
    }

    if let Some(mut s) = active.take() {
        let mut guard = active_udp_peer.lock().unwrap();
        if *guard == Some((client_ip, s.stream_id)) {
            *guard = None;
        }
        drop(guard);
        s.audio_out.close_immediate();
    }
    reader_task.abort();
    drop(ctrl_tx);
    let _ = writer_task.await;
    Ok(())
}

pub fn make_orat_error(msg: impl Into<String>) -> CoreError {
    CoreError::Backend(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrono_core::{Codec, SampleEncoding, SignalStage};

    struct BlockingSink {
        allow_writes: Arc<AtomicBool>,
        captured: Arc<std::sync::Mutex<Vec<i32>>>,
    }

    impl OutputBackend for BlockingSink {
        fn name(&self) -> &'static str {
            "BlockingSink"
        }
        fn list_devices(&self) -> CoreResult<Vec<retrono_core::DeviceInfo>> {
            Ok(Vec::new())
        }
        fn open(&mut self, format: AudioFormat, _config: &OutputConfig) -> CoreResult<SignalStage> {
            Ok(SignalStage {
                name: "Blocking".into(),
                detail: format.display_badge(),
                quality: retrono_core::SignalQuality::Lossless,
            })
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
            if !self.allow_writes.load(Ordering::Acquire) {
                return Ok(0);
            }
            self.captured.lock().unwrap().extend_from_slice(samples);
            Ok(samples.len() / channels.max(1))
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    #[test]
    fn active_stream_stashes_pending_drift_without_double_feeding() {
        let allow = Arc::new(AtomicBool::new(false));
        let cap = Arc::new(std::sync::Mutex::new(Vec::new()));
        let fmt = AudioFormat {
            codec: Codec::Flac,
            encoding: SampleEncoding::PcmInt,
            sample_rate: 48_000,
            bit_depth: 24,
            channels: 2,
        };
        let backend = Box::new(BlockingSink {
            allow_writes: allow.clone(),
            captured: cap.clone(),
        });
        let audio_out = EndpointAudioOut::spawn(backend, 2);
        let mut s = ActiveStream {
            stream_id: 1,
            format: fmt,
            is_dsd: false,
            play_at_ns: None,
            playout_origin_ns: monotonic_ns(),
            is_group_slave: true,
            jitter_target_frames: 0,
            audio_out,
            next_seq: 0,
            started_playout: true,
            paused: false,
            buffered_frames: 0,
            consumed_frames: 0,
            reorder: BTreeMap::new(),
            drift: DriftCompensator::new(2),
            pcm_scratch: Vec::new(),
            drift_scratch: Vec::new(),
            pending_drift: Vec::new(),
            pending_drift_pos: 0,
            last_nack_seq: None,
            last_nack_ns: 0,
            nack_retries: 0,
            last_feedback_ns: monotonic_ns(),
            drain_wait: None,
            drain_started: false,
        };
        // Use >= DRIFT_CHUNK (256) frames so DriftCompensator emits resampled samples.
        let mut payload = Vec::with_capacity(512 * 2 * 4);
        for i in 0..(512 * 2i32) {
            payload.extend_from_slice(&(i * 1000).to_le_bytes());
        }
        s.reorder.insert(
            0,
            OratAudioPacket {
                flags: crate::orat::protocol::FLAG_PCM_I32,
                channels: 2,
                stream_id: 1,
                seq: 0,
                frame_offset: 0,
                payload,
            },
        );
        s.buffered_frames = 512;
        let stats = EndpointSyncStats::default();
        // Force ring buffer full so try_push_pcm returns false inside slave drift path.
        let filler = vec![0i32; EP_PCM_RING_SAMPLES];
        assert!(s.audio_out.try_push_pcm(&filler));
        let _ = s.drain_ready(&stats);
        assert_eq!(s.next_seq, 1, "packet must be consumed once into pending_drift");
        assert!(s.reorder.is_empty(), "packet must not remain in reorder queue");
        assert!(!s.pending_drift.is_empty(), "resampled output must be stashed");
        assert_eq!(s.consumed_frames, 512);
        assert!(s.audio_out.buffered_frames() >= 512);

        // Unblock sink and ensure pending_drift drains cleanly.
        allow.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(20));
        let _ = s.drain_ready(&stats);
        assert!(s.pending_drift.is_empty(), "pending_drift should flush once ring frees");
        s.audio_out.close_immediate();
    }

    #[test]
    fn default_endpoint_binds_loopback_without_auth() {
        let cfg = OratEndpointConfig::default();
        assert!(cfg.control_bind.ip().is_loopback());
        assert!(cfg.audio_bind.ip().is_loopback());
        assert!(cfg.auth_token.is_none());
    }

    #[test]
    fn udp_peer_verification_filters_mismatched_ip_and_stream() {
        let ip_a: IpAddr = "192.0.2.10".parse().unwrap();
        let ip_b: IpAddr = "192.0.2.20".parse().unwrap();
        assert!(!is_authorized_udp_packet(None, ip_a, ip_a, 1));
        assert!(is_authorized_udp_packet(Some((ip_a, 1)), ip_a, ip_a, 1));
        assert!(!is_authorized_udp_packet(Some((ip_a, 1)), ip_a, ip_b, 1));
        assert!(!is_authorized_udp_packet(Some((ip_a, 1)), ip_a, ip_a, 2));
        let v4_mapped: IpAddr = "::ffff:192.0.2.10".parse().unwrap();
        assert!(is_authorized_udp_packet(Some((ip_a, 1)), ip_a, v4_mapped, 1));
    }

    #[test]
    fn validate_volume_rejects_non_finite_and_out_of_range() {
        assert_eq!(validate_volume(0.0), Some(0.0));
        assert_eq!(validate_volume(0.5), Some(0.5));
        assert_eq!(validate_volume(1.0), Some(1.0));
        assert_eq!(validate_volume(-0.01), None);
        assert_eq!(validate_volume(1.01), None);
        assert_eq!(validate_volume(f32::NAN), None);
        assert_eq!(validate_volume(f32::INFINITY), None);
        assert_eq!(validate_volume(f32::NEG_INFINITY), None);
    }
}
