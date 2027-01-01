use crate::framing::{
    MAX_CONTROL_FRAME_LEN, read_frame_limited, read_frame_sync_limited, read_frame_with_timeout,
    write_frame, write_frame_sync,
};
use crate::orat::clock::{ClockSyncEstimator, monotonic_ns};
use crate::orat::protocol::{
    FLAG_DOP, FLAG_DSD, FLAG_PCM_I32, FLAG_RETX, ORAT_MAX_PAYLOAD, OratAudioPacket, OratControlMsg,
};
use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, NetworkTransport, OutputBackend, OutputConfig,
    SignalQuality, SignalStage,
};
use std::net::{SocketAddr, UdpSocket as StdUdpSocket};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::mpsc;

const RETX_RING_CAP: usize = 512;

pub struct OratTransport;

impl NetworkTransport for OratTransport {
    fn protocol(&self) -> &'static str {
        "ORAT"
    }
}

struct SharedClientState {
    offset_ns: AtomicI64,
    buffered_frames: AtomicU64,
    consumed_frames: AtomicU64,
    target_frames: AtomicU64,
    drop_every_n: AtomicU32,
    running: AtomicBool,
    drain_done: AtomicBool,
    opened_stage: Mutex<Option<SignalStage>>,
    retx_ring: Mutex<Vec<Option<(u32, Vec<u8>)>>>,
}

pub struct OratOutputBackend {
    endpoint_id: String,
    endpoint_name: String,
    control_addr: String,
    auth_token: Option<String>,
    audio_port_hint: u16,
    shared_play_at_ns: Option<Arc<AtomicU64>>,
    is_group_slave: bool,
    drop_every_n: u32,
    stream_id: u32,
    seq: u32,
    frame_offset: u64,
    sent_frames: u64,
    channels: usize,
    is_dsd: bool,
    is_dop: bool,
    rt: Option<tokio::runtime::Runtime>,
    ctrl_tx: Option<mpsc::Sender<OratControlMsg>>,
    udp: Option<Arc<StdUdpSocket>>,
    udp_target: Option<SocketAddr>,
    shared: Arc<SharedClientState>,
    pkt_scratch: Vec<u8>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl OratOutputBackend {
    pub fn new(endpoint_id: String, endpoint_name: String, control_addr: String) -> Self {
        Self::connect_with_auth(endpoint_id, endpoint_name, control_addr, None)
    }

    pub fn connect(endpoint_id: String, endpoint_name: String, control_addr: String) -> Self {
        Self::connect_with_auth(endpoint_id, endpoint_name, control_addr, None)
    }

    pub fn connect_with_auth(
        endpoint_id: String,
        endpoint_name: String,
        control_addr: String,
        auth_token: Option<String>,
    ) -> Self {
        Self {
            endpoint_id,
            endpoint_name,
            control_addr,
            auth_token,
            audio_port_hint: 0,
            shared_play_at_ns: None,
            is_group_slave: false,
            drop_every_n: 0,
            stream_id: 1,
            seq: 0,
            frame_offset: 0,
            sent_frames: 0,
            channels: 2,
            is_dsd: false,
            is_dop: false,
            rt: None,
            ctrl_tx: None,
            udp: None,
            udp_target: None,
            shared: Arc::new(SharedClientState {
                offset_ns: AtomicI64::new(0),
                buffered_frames: AtomicU64::new(0),
                consumed_frames: AtomicU64::new(0),
                target_frames: AtomicU64::new(4096),
                drop_every_n: AtomicU32::new(0),
                running: AtomicBool::new(false),
                drain_done: AtomicBool::new(false),
                opened_stage: Mutex::new(None),
                retx_ring: Mutex::new(vec![None; RETX_RING_CAP]),
            }),
            pkt_scratch: Vec::with_capacity(ORAT_MAX_PAYLOAD + 32),
            worker: None,
        }
    }

    pub fn with_group_sync(mut self, play_at_ns: Arc<AtomicU64>, is_group_slave: bool) -> Self {
        self.shared_play_at_ns = Some(play_at_ns);
        self.is_group_slave = is_group_slave;
        self
    }

    pub fn with_auth_token(mut self, auth_token: Option<String>) -> Self {
        self.auth_token = auth_token;
        self
    }

    pub fn with_audio_port(mut self, audio_port: u16) -> Self {
        self.audio_port_hint = audio_port;
        self
    }

    /// Test helper: intentionally skip sending the initial copy of every Nth UDP packet to exercise NACK recovery.
    pub fn with_simulated_drop_every(mut self, n: u32) -> Self {
        self.drop_every_n = n;
        self
    }

    pub fn clock_offset_us(&self) -> i64 {
        self.shared.offset_ns.load(Ordering::Relaxed) / 1_000
    }

    fn send_packet(&mut self, flags: u8, payload: Vec<u8>, frames: u64) -> CoreResult<()> {
        let (Some(udp), Some(target)) = (self.udp.as_ref(), self.udp_target) else {
            return Err(CoreError::Backend("ORAT stream not open".into()));
        };
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let pkt = OratAudioPacket {
            flags,
            channels: self.channels.min(255) as u8,
            stream_id: self.stream_id,
            seq,
            frame_offset: self.frame_offset,
            payload,
        };
        self.frame_offset += frames;
        pkt.encode_into(&mut self.pkt_scratch);
        {
            let mut ring = self.shared.retx_ring.lock().unwrap();
            let slot = (seq as usize) % RETX_RING_CAP;
            ring[slot] = Some((seq, self.pkt_scratch.clone()));
        }

        let drop_n = self.shared.drop_every_n.load(Ordering::Relaxed);
        if drop_n > 0 && seq > 0 && seq % drop_n == 0 {
            return Ok(());
        }

        udp.send_to(&self.pkt_scratch, target)
            .map_err(|e| CoreError::Backend(format!("ORAT udp send failed: {e}")))?;
        Ok(())
    }

    fn disconnect(&mut self) {
        if let Some(tx) = self.ctrl_tx.take() {
            let _ = tx.try_send(OratControlMsg::CloseStream {
                stream_id: self.stream_id,
            });
            std::thread::sleep(Duration::from_millis(15));
        }
        self.shared.running.store(false, Ordering::Release);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        self.udp = None;
        self.udp_target = None;
        self.rt = None;
    }
}

impl Drop for OratOutputBackend {
    fn drop(&mut self) {
        self.disconnect();
    }
}

impl OutputBackend for OratOutputBackend {
    fn name(&self) -> &'static str {
        "ORAT"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        use std::net::ToSocketAddrs;
        let timeout = Duration::from_millis(350);
        if let Ok(mut addrs) = self.control_addr.to_socket_addrs() {
            if let Some(addr) = addrs.next() {
                if let Ok(mut tcp) = std::net::TcpStream::connect_timeout(&addr, timeout) {
                    let _ = tcp.set_read_timeout(Some(timeout));
                    let _ = tcp.set_write_timeout(Some(timeout));
                    let _ = tcp.set_nodelay(true);
                    if write_frame_sync(
                        &mut tcp,
                        &OratControlMsg::Hello {
                            client_name: "Retrono Core".into(),
                            auth_token: self.auth_token.clone(),
                        },
                    )
                    .is_ok()
                    {
                        if let Ok(Some(OratControlMsg::HelloAck {
                            mut devices,
                            active_device_id,
                            ..
                        })) = read_frame_sync_limited::<_, OratControlMsg>(
                            &mut tcp,
                            MAX_CONTROL_FRAME_LEN,
                        )
                        {
                            if !devices.is_empty() {
                                if let Some(active) = active_device_id.as_deref() {
                                    if devices.iter().any(|d| d.id == active) {
                                        for d in &mut devices {
                                            d.is_default = d.id == active;
                                        }
                                    }
                                }
                                return Ok(devices);
                            }
                        }
                    }
                }
            }
        }
        Ok(vec![DeviceInfo {
            id: self.endpoint_id.clone(),
            name: self.endpoint_name.clone(),
            is_default: false,
            backend: "ORAT".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        }])
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.disconnect();
        self.channels = format.channels.max(1) as usize;
        self.seq = 0;
        self.frame_offset = 0;
        self.sent_frames = 0;
        self.shared.buffered_frames.store(0, Ordering::Relaxed);
        self.shared.consumed_frames.store(0, Ordering::Relaxed);
        self.shared.drain_done.store(false, Ordering::Release);
        *self.shared.opened_stage.lock().unwrap() = None;
        self.shared.drop_every_n.store(self.drop_every_n, Ordering::Relaxed);
        self.shared.retx_ring.lock().unwrap().fill(None);
        let req_device_id = config
            .device_id
            .clone()
            .filter(|id| !id.trim().is_empty() && id != &self.endpoint_id);
        let req_mode = config.mode;

        let std_tcp = std::net::TcpStream::connect(&self.control_addr)
            .map_err(|e| CoreError::Backend(format!("ORAT connect {} failed: {e}", self.control_addr)))?;
        let _ = std_tcp.set_nodelay(true);
        let peer_ip = std_tcp.peer_addr()?.ip();
        let _ = std_tcp.set_nonblocking(true);

        let udp_bind = if peer_ip.is_loopback() {
            if peer_ip.is_ipv6() {
                "[::1]:0"
            } else {
                "127.0.0.1:0"
            }
        } else if peer_ip.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        };
        let std_udp = StdUdpSocket::bind(udp_bind)?;
        let udp_send = Arc::new(std_udp.try_clone()?);
        let _ = std_udp.set_nonblocking(true);

        let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<OratControlMsg>(128);
        let (open_ack_tx, open_ack_rx) = flume::bounded::<CoreResult<SocketAddr>>(1);
        let shared = self.shared.clone();
        shared.running.store(true, Ordering::Release);

        let play_at_base = self.shared_play_at_ns.as_ref().map(|a| {
            let v = a.load(Ordering::Acquire);
            if v > 0 { v } else { monotonic_ns() + 120_000_000 }
        });
        let stream_id = self.stream_id;
        let is_group_slave = self.is_group_slave;
        let is_dsd = matches!(format.encoding, retrono_core::SampleEncoding::Dsd { .. });
        let is_dop = self.is_dop;
        self.is_dsd = is_dsd;
        let audio_port_hint = self.audio_port_hint;
        let auth_token = self.auth_token.clone();

        let worker = std::thread::Builder::new()
            .name("orat-ctrl".into())
            .spawn(move || {
                let Ok(wrt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = open_ack_tx.send(Err(CoreError::Backend("failed to init orat runtime".into())));
                    return;
                };
                wrt.block_on(async move {
                    let Ok(mut tcp) = TcpStream::from_std(std_tcp) else {
                        let _ = open_ack_tx.send(Err(CoreError::Backend("invalid tcp socket".into())));
                        return;
                    };
                    let Ok(udp_retx) = UdpSocket::from_std(std_udp) else {
                        let _ = open_ack_tx.send(Err(CoreError::Backend("invalid udp socket".into())));
                        return;
                    };
                    if write_frame(
                        &mut tcp,
                        &OratControlMsg::Hello {
                            client_name: "Retrono Core".into(),
                            auth_token,
                        },
                    )
                    .await
                    .is_err()
                    {
                        let _ = open_ack_tx.send(Err(CoreError::Backend("ORAT Hello failed".into())));
                        return;
                    }
                    let ack_audio_port = match read_frame_with_timeout::<_, OratControlMsg>(
                        &mut tcp,
                        MAX_CONTROL_FRAME_LEN,
                        Duration::from_secs(3),
                    )
                    .await
                    {
                        Ok(Some(OratControlMsg::HelloAck { audio_port, .. })) => audio_port,
                        _ => {
                            let _ = open_ack_tx.send(Err(CoreError::Backend(
                                "ORAT HelloAck failed or authentication rejected".into(),
                            )));
                            return;
                        }
                    };
                    let _ = audio_port_hint;
                    let udp_target = SocketAddr::new(peer_ip, ack_audio_port);

                    let (mut reader, mut writer) = tcp.into_split();
                    let mut clock = ClockSyncEstimator::new();
                    let mut ping_seq = 0u32;
                    let mut ping_tick = tokio::time::interval(Duration::from_millis(200));
                    let mut opened_notified = false;

                    // Prime clock sync before OpenStream.
                    let init_ping = OratControlMsg::ClockPing {
                        seq: ping_seq,
                        t1_ns: monotonic_ns(),
                    };
                    ping_seq = ping_seq.wrapping_add(1);
                    let _ = write_frame(&mut writer, &init_ping).await;
                    if let Ok(Some(OratControlMsg::ClockPong { t1_ns, t2_ns, t3_ns, .. })) =
                        read_frame_with_timeout::<_, OratControlMsg>(
                            &mut reader,
                            MAX_CONTROL_FRAME_LEN,
                            Duration::from_secs(3),
                        )
                        .await
                    {
                        clock.record(t1_ns, t2_ns, t3_ns, monotonic_ns());
                        shared.offset_ns.store(clock.offset_ns(), Ordering::Relaxed);
                    }
                    let offset_ns = shared.offset_ns.load(Ordering::Relaxed);
                    let mapped_play_at =
                        play_at_base.map(|t| (t as i128 + offset_ns as i128).max(0) as u64);

                    let _ = write_frame(
                        &mut writer,
                        &OratControlMsg::OpenStream {
                            stream_id,
                            format,
                            is_dsd,
                            is_dop,
                            play_at_ns: mapped_play_at,
                            is_group_slave,
                            jitter_target_ms: 80,
                            device_id: req_device_id,
                            mode: req_mode,
                        },
                    )
                    .await;

                    let (in_tx, mut in_rx) = mpsc::channel::<OratControlMsg>(128);
                    let reader_task = tokio::spawn(async move {
                        while let Ok(Some(msg)) =
                            read_frame_limited::<_, OratControlMsg>(
                                &mut reader,
                                MAX_CONTROL_FRAME_LEN,
                            )
                            .await
                        {
                            if in_tx.send(msg).await.is_err() {
                                break;
                            }
                        }
                    });

                    loop {
                        if !shared.running.load(Ordering::Acquire) {
                            break;
                        }
                        tokio::select! {
                            Some(msg) = ctrl_rx.recv() => {
                                if write_frame(&mut writer, &msg).await.is_err() {
                                    break;
                                }
                            }
                            msg_opt = in_rx.recv() => {
                                let Some(msg) = msg_opt else {
                                    break;
                                };
                                match msg {
                                    OratControlMsg::StreamOpened { output_stage, .. } => {
                                        if !opened_notified {
                                            opened_notified = true;
                                            *shared.opened_stage.lock().unwrap() = output_stage;
                                            let _ = open_ack_tx.send(Ok(udp_target));
                                        }
                                    }
                                    OratControlMsg::StreamError { message, .. } => {
                                        if !opened_notified {
                                            opened_notified = true;
                                            let _ = open_ack_tx.send(Err(CoreError::Backend(message)));
                                        }
                                    }
                                    OratControlMsg::ClockPong { t1_ns, t2_ns, t3_ns, .. } => {
                                        clock.record(t1_ns, t2_ns, t3_ns, monotonic_ns());
                                        shared.offset_ns.store(clock.offset_ns(), Ordering::Relaxed);
                                    }
                                    OratControlMsg::BufferFeedback {
                                        buffered_frames,
                                        consumed_frames,
                                        target_frames,
                                        ..
                                    } => {
                                        shared.buffered_frames.store(buffered_frames, Ordering::Relaxed);
                                        shared.consumed_frames.store(consumed_frames, Ordering::Relaxed);
                                        shared.target_frames.store(target_frames.max(1024), Ordering::Relaxed);
                                    }
                                    OratControlMsg::DrainComplete { .. } => {
                                        shared.drain_done.store(true, Ordering::Release);
                                    }
                                    OratControlMsg::Nack { missing_seqs, .. } => {
                                        let to_resend: Vec<Vec<u8>> = {
                                            let ring = shared.retx_ring.lock().unwrap();
                                            missing_seqs
                                                .iter()
                                                .filter_map(|&ms| {
                                                    let slot = (ms as usize) % RETX_RING_CAP;
                                                    ring.get(slot).and_then(|opt| opt.as_ref()).and_then(|(s, bytes)| {
                                                        if *s == ms {
                                                            let mut copy = bytes.clone();
                                                            if copy.len() >= 3 {
                                                                copy[2] |= FLAG_RETX;
                                                            }
                                                            Some(copy)
                                                        } else {
                                                            None
                                                        }
                                                    })
                                                })
                                                .collect()
                                        };
                                        for pkt_bytes in to_resend {
                                            let _ = udp_retx.send_to(&pkt_bytes, udp_target).await;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            _ = ping_tick.tick() => {
                                let ping = OratControlMsg::ClockPing {
                                    seq: ping_seq,
                                    t1_ns: monotonic_ns(),
                                };
                                ping_seq = ping_seq.wrapping_add(1);
                                let _ = write_frame(&mut writer, &ping).await;
                            }
                        }
                    }
                    reader_task.abort();
                    if !opened_notified {
                        let _ = open_ack_tx.send(Err(CoreError::Backend("ORAT control closed".into())));
                    }
                });
            })
            .map_err(|e| CoreError::Backend(e.to_string()))?;

        let udp_target = open_ack_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| CoreError::Backend("ORAT OpenStream timeout".into()))??;

        self.rt = None;
        self.ctrl_tx = Some(ctrl_tx);
        self.udp = Some(udp_send);
        self.udp_target = Some(udp_target);
        self.worker = Some(worker);

        let remote_stage = self.shared.opened_stage.lock().unwrap().clone();
        let (detail, quality) = if let Some(rs) = remote_stage {
            let q = if is_group_slave && !self.is_dop && rs.quality == SignalQuality::Lossless {
                SignalQuality::Enhanced
            } else {
                rs.quality
            };
            (format!("ORAT -> {}", rs.detail), q)
        } else {
            let d = if is_group_slave {
                format!("ORAT · {} · Synced slave", format.display_badge())
            } else {
                format!("ORAT · {} · Clock-slave UDP", format.display_badge())
            };
            let q = if is_group_slave && !self.is_dop {
                SignalQuality::Enhanced
            } else {
                SignalQuality::Lossless
            };
            (d, q)
        };
        Ok(SignalStage {
            name: self.endpoint_name.clone(),
            detail,
            quality,
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        let ch = channels.max(1);
        let frame_bytes = ch * 4;
        let max_frames = (ORAT_MAX_PAYLOAD / frame_bytes).max(1);
        let total_frames = samples.len() / ch;
        let target = self.shared.target_frames.load(Ordering::Relaxed).max(4096);
        let high_water = (target * 4).max(16_384);
        let buffered = self.shared.buffered_frames.load(Ordering::Relaxed);
        let consumed = self.shared.consumed_frames.load(Ordering::Relaxed);
        let in_flight = self.sent_frames.saturating_sub(consumed);
        if buffered >= high_water || in_flight >= high_water {
            return Ok(0);
        }
        let budget = high_water.saturating_sub(in_flight.max(buffered)) as usize;
        let limit_frames = total_frames.min(budget.max(1));
        let mut written = 0usize;

        let flags = if self.is_dop {
            FLAG_PCM_I32 | FLAG_DOP
        } else {
            FLAG_PCM_I32
        };
        while written < limit_frames {
            let take_frames = (limit_frames - written).min(max_frames);
            let start = written * ch;
            let end = start + take_frames * ch;
            let mut payload = Vec::with_capacity(take_frames * frame_bytes);
            for &s in &samples[start..end] {
                payload.extend_from_slice(&s.to_le_bytes());
            }
            self.send_packet(flags, payload, take_frames as u64)?;
            self.sent_frames += take_frames as u64;
            written += take_frames;
        }
        Ok(written)
    }

    fn set_dop_mode(&mut self, is_dop: bool) {
        self.is_dop = is_dop;
    }

    fn supports_native_dsd(&self) -> bool {
        self.is_dsd
    }

    fn write_dsd_bytes(&mut self, bytes: &[u8], channels: usize) -> CoreResult<usize> {
        let ch = channels.max(1);
        let pair_bytes = ch * 2;
        let target = self.shared.target_frames.load(Ordering::Relaxed).max(4096);
        let high_water = (target * 4).max(16_384);
        let buffered = self.shared.buffered_frames.load(Ordering::Relaxed);
        let consumed = self.shared.consumed_frames.load(Ordering::Relaxed);
        let in_flight = self.sent_frames.saturating_sub(consumed);
        if buffered >= high_water || in_flight >= high_water {
            return Ok(0);
        }
        let budget = high_water.saturating_sub(in_flight.max(buffered)) as usize;
        let max_chunk = (ORAT_MAX_PAYLOAD / pair_bytes).max(1) * pair_bytes;
        let limit_bytes = (bytes.len() / pair_bytes).min(budget.max(1)) * pair_bytes;
        let mut pos = 0usize;
        while pos < limit_bytes {
            let end = (pos + max_chunk).min(limit_bytes);
            let frames = ((end - pos) / pair_bytes) as u64;
            self.send_packet(FLAG_DSD, bytes[pos..end].to_vec(), frames)?;
            self.sent_frames += frames;
            pos = end;
        }
        Ok(pos)
    }

    fn pause(&mut self) {
        if let Some(tx) = self.ctrl_tx.as_ref() {
            let _ = tx.try_send(OratControlMsg::Pause {
                stream_id: self.stream_id,
            });
        }
    }

    fn resume(&mut self) {
        if let Some(tx) = self.ctrl_tx.as_ref() {
            let _ = tx.try_send(OratControlMsg::Resume {
                stream_id: self.stream_id,
            });
        }
    }

    fn drain(&mut self) {
        self.shared.drain_done.store(false, Ordering::Release);
        if let Some(tx) = self.ctrl_tx.as_ref() {
            let _ = tx.try_send(OratControlMsg::Drain {
                stream_id: self.stream_id,
                final_seq: self.seq,
            });
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !self.shared.drain_done.load(Ordering::Acquire)
            && self.shared.running.load(Ordering::Acquire)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn close(&mut self) {
        self.disconnect();
    }
}
