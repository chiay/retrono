use crate::discovery::MdnsHandle;
use crate::framing::{read_frame, write_frame};
use crate::orat::clock::{DriftCompensator, monotonic_ns};
use crate::orat::protocol::{OratAudioPacket, OratControlMsg};
use retrono_audio::BackendFactory;
use retrono_core::{
    AudioFormat, CoreError, CoreResult, EndpointCapabilities, OutputBackend, OutputConfig,
    OutputMode,
};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::mpsc;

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
}

impl Default for OratEndpointConfig {
    fn default() -> Self {
        Self {
            id: "orat-bridge-1".into(),
            name: "Retrono Bridge".into(),
            control_bind: "0.0.0.0:9410".parse().unwrap(),
            audio_bind: "0.0.0.0:9411".parse().unwrap(),
            clock_priority: 50,
            enable_mdns: true,
            jitter_target_ms: 80,
            max_jitter_packets: 512,
            device_id: None,
            output_mode: OutputMode::Exclusive,
        }
    }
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
        let stop_flag = shutdown.clone();
        let stats_c = stats.clone();

        let task = tokio::spawn(async move {
            loop {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                tokio::select! {
                    res = tcp.accept() => {
                        let Ok((stream, _peer)) = res else {
                            continue;
                        };
                        let cfg_c = cfg.clone();
                        let udp_c = udp.clone();
                        let bf = backend_factory.clone();
                        let st = stats_c.clone();
                        let sf = stop_flag.clone();
                        tokio::spawn(async move {
                            let _ = handle_client(stream, udp_c, cfg_c, bf, st, sf).await;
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

struct ActiveStream {
    stream_id: u32,
    format: AudioFormat,
    is_dsd: bool,
    play_at_ns: Option<u64>,
    is_group_slave: bool,
    jitter_target_frames: u64,
    backend: Box<dyn OutputBackend>,
    next_seq: u32,
    started_playout: bool,
    paused: bool,
    buffered_frames: u64,
    consumed_frames: u64,
    reorder: BTreeMap<u32, OratAudioPacket>,
    drift: DriftCompensator,
    pcm_scratch: Vec<i32>,
    drift_scratch: Vec<i32>,
    last_nack_seq: Option<u32>,
    last_feedback_ns: u64,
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
                    // Windows' default timer tick is ~15.6 ms, so spin the final <=20 ms for sub-ms alignment.
                    if wait > 20_000_000 {
                        return Vec::new();
                    }
                    while monotonic_ns() < target_ns {
                        std::hint::spin_loop();
                    }
                }
                self.started_playout = true;
                let started = monotonic_ns();
                stats.started_at_ns.store(started, Ordering::Release);
                stats.scheduled_play_at_ns.store(target_ns, Ordering::Release);
                let err_us = (started as i128 - target_ns as i128) as i64 / 1_000;
                stats.last_drift_us.store(err_us, Ordering::Relaxed);
            } else if self.buffered_frames >= self.jitter_target_frames || self.reorder.len() >= 2 {
                self.started_playout = true;
                stats.started_at_ns.store(now, Ordering::Release);
            } else {
                return Vec::new();
            }
        }

        let ch = self.format.channels.max(1) as usize;
        while let Some(pkt) = self.reorder.remove(&self.next_seq) {
            self.next_seq = self.next_seq.wrapping_add(1);
            let frames = if pkt.is_dsd() {
                let _ = self.backend.write_dsd_bytes(&pkt.payload, ch);
                (pkt.payload.len() / (ch * 2)) as u64
            } else if pkt.is_pcm_i32() {
                self.pcm_scratch.clear();
                self.pcm_scratch.reserve(pkt.payload.len() / 4);
                for chunk in pkt.payload.chunks_exact(4) {
                    self.pcm_scratch
                        .push(i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
                let f = (self.pcm_scratch.len() / ch) as u64;
                if self.is_group_slave && !pkt.is_dop() {
                    let drift_us = stats.last_drift_us.load(Ordering::Relaxed) as f64;
                    self.drift
                        .process_i32(&self.pcm_scratch, drift_us, &mut self.drift_scratch);
                    if !self.drift_scratch.is_empty() {
                        let _ = self.backend.write_i32(&self.drift_scratch, ch);
                    }
                } else {
                    let _ = self.backend.write_i32(&self.pcm_scratch, ch);
                }
                f
            } else {
                0
            };
            self.buffered_frames = self.buffered_frames.saturating_sub(frames);
            self.consumed_frames += frames;
            stats.played_frames.fetch_add(frames, Ordering::Relaxed);
        }

        // Request selective NACK for missing sequence numbers up to the highest buffered packet.
        let mut missing = Vec::new();
        if let Some((&highest, _)) = self.reorder.iter().next_back() {
            if highest > self.next_seq {
                let gap = highest.saturating_sub(self.next_seq).min(16);
                let trigger = self.last_nack_seq != Some(self.next_seq);
                if trigger {
                    for s in 0..gap {
                        let candidate = self.next_seq.wrapping_add(s);
                        if !self.reorder.contains_key(&candidate) {
                            missing.push(candidate);
                        }
                    }
                    self.last_nack_seq = Some(self.next_seq);
                }
            }
        }
        missing
    }
}

async fn handle_client(
    stream: TcpStream,
    udp: Arc<UdpSocket>,
    cfg: OratEndpointConfig,
    backend_factory: BackendFactory,
    stats: Arc<EndpointSyncStats>,
    shutdown: Arc<AtomicBool>,
) -> CoreResult<()> {
    let _ = stream.set_nodelay(true);
    let (mut reader, mut writer) = stream.into_split();
    let (in_tx, mut in_rx) = mpsc::channel::<OratControlMsg>(128);
    let reader_task = tokio::spawn(async move {
        while let Ok(Some(msg)) = read_frame::<_, OratControlMsg>(&mut reader).await {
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
    let caps = EndpointCapabilities {
        max_sample_rate: 384_000,
        max_bit_depth: 32,
        supports_native_dsd: true,
        supports_dop: true,
        supports_hardware_volume: false,
        hardware_delay_ms: 0,
        clock_priority: cfg.clock_priority,
    };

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
                        play_at_ns,
                        is_group_slave,
                        jitter_target_ms,
                        device_id,
                        mode,
                    } => {
                        if let Some(mut prev) = active.take() {
                            prev.backend.close();
                        }
                        let mut backend = (backend_factory)();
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
                            Ok(_) => {
                                let target_frames = (format.sample_rate as u64 * jitter_target_ms as u64) / 1000;
                                active = Some(ActiveStream {
                                    stream_id,
                                    format,
                                    is_dsd,
                                    play_at_ns,
                                    is_group_slave,
                                    jitter_target_frames: target_frames,
                                    backend,
                                    next_seq: 0,
                                    started_playout: false,
                                    paused: false,
                                    buffered_frames: 0,
                                    consumed_frames: 0,
                                    reorder: BTreeMap::new(),
                                    drift: DriftCompensator::new(format.channels as usize),
                                    pcm_scratch: Vec::with_capacity(512),
                                    drift_scratch: Vec::with_capacity(512),
                                    last_nack_seq: None,
                                    last_feedback_ns: monotonic_ns(),
                                });
                                let _ = ctrl_tx.send(OratControlMsg::StreamOpened {
                                    stream_id,
                                    audio_port: udp.local_addr()?.port(),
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
                            s.backend.pause();
                        }
                    }
                    OratControlMsg::Resume { .. } => {
                        if let Some(s) = active.as_mut() {
                            s.paused = false;
                            s.backend.resume();
                        }
                    }
                    OratControlMsg::Drain { .. } => {
                        if let Some(s) = active.as_mut() {
                            // Force playout of any remaining buffered packets before draining hardware.
                            s.started_playout = true;
                            s.play_at_ns = None;
                            let _ = s.drain_ready(&stats);
                            s.backend.drain();
                        }
                    }
                    OratControlMsg::CloseStream { .. } => {
                        if let Some(mut s) = active.take() {
                            s.started_playout = true;
                            s.play_at_ns = None;
                            let _ = s.drain_ready(&stats);
                            s.backend.drain();
                            s.backend.close();
                        }
                    }
                    _ => {}
                }
            }
            udp_res = udp.recv_from(&mut udp_buf) => {
                let Ok((n, _src)) = udp_res else {
                    continue;
                };
                if let Some(pkt) = OratAudioPacket::decode(&udp_buf[..n]) {
                    stats.packets_received.fetch_add(1, Ordering::Relaxed);
                    if let Some(s) = active.as_mut() {
                        if pkt.stream_id == s.stream_id
                            && pkt.seq >= s.next_seq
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
                    if now.saturating_sub(s.last_feedback_ns) > 100_000_000 {
                        s.last_feedback_ns = now;
                        let _ = ctrl_tx.try_send(OratControlMsg::BufferFeedback {
                            stream_id: s.stream_id,
                            buffered_frames: s.buffered_frames,
                            consumed_frames: s.consumed_frames,
                            target_frames: s.jitter_target_frames,
                        });
                    }
                }
            }
        }
    }

    if let Some(mut s) = active.take() {
        s.backend.close();
    }
    reader_task.abort();
    drop(ctrl_tx);
    let _ = writer_task.await;
    Ok(())
}

pub fn make_orat_error(msg: impl Into<String>) -> CoreError {
    CoreError::Backend(msg.into())
}
