use crate::orat::protocol::constant_time_eq;
use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, EndpointCapabilities, EndpointKind,
    NetworkEndpoint, NetworkTransport, OutputBackend, OutputConfig, SampleEncoding, SignalQuality,
    SignalStage,
};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

pub const SLIMPROTO_DEFAULT_PORT: u16 = 3483;
pub const SLIMPROTO_HTTP_DEFAULT_PORT: u16 = 9000;
const SLIM_IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HTTP_HEADER_BYTES: usize = 4096;

pub struct SlimProtoTransport;

impl NetworkTransport for SlimProtoTransport {
    fn protocol(&self) -> &'static str {
        "SlimProto"
    }
}

#[derive(Debug, Clone)]
pub struct SlimPlayerInfo {
    pub mac: String,
    pub name: String,
    pub device_id: u8,
    pub max_sample_rate: u32,
    pub supports_dsd: bool,
    pub supports_dop: bool,
}

struct PlayerSession {
    info: SlimPlayerInfo,
    peer_ip: IpAddr,
    stream_token: String,
    cmd_tx: mpsc::Sender<Vec<u8>>,
    stream_tx: Option<flume::Sender<Vec<u8>>>,
    active_ext: String,
    underrun_notify: Arc<AtomicBool>,
}

fn generate_stream_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut out = String::with_capacity(32);
    for salt in 0..2u64 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(seq);
        hasher.write_u128(nanos);
        hasher.write_u64(salt);
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out
}

pub struct SlimProtoServer {
    control_addr: SocketAddr,
    http_addr: SocketAddr,
    players: Arc<Mutex<HashMap<String, PlayerSession>>>,
    shutdown: Arc<AtomicBool>,
    ctrl_task: Option<tokio::task::JoinHandle<()>>,
    http_task: Option<tokio::task::JoinHandle<()>>,
}

impl SlimProtoServer {
    pub fn start(
        bind_ip: IpAddr,
        control_port: u16,
        http_port: u16,
        on_players_changed: Arc<dyn Fn() + Send + Sync>,
    ) -> CoreResult<Self> {
        let ctrl_std = std::net::TcpListener::bind(SocketAddr::new(bind_ip, control_port))?;
        ctrl_std.set_nonblocking(true)?;
        let control_addr = ctrl_std.local_addr()?;
        let ctrl_listener = TcpListener::from_std(ctrl_std)?;

        let http_std = std::net::TcpListener::bind(SocketAddr::new(bind_ip, http_port))?;
        http_std.set_nonblocking(true)?;
        let http_addr = http_std.local_addr()?;
        let http_listener = TcpListener::from_std(http_std)?;

        let players: Arc<Mutex<HashMap<String, PlayerSession>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        let p_ctrl = players.clone();
        let s_ctrl = shutdown.clone();
        let cb_ctrl = on_players_changed;
        let ctrl_task = tokio::spawn(async move {
            loop {
                if s_ctrl.load(Ordering::Acquire) {
                    break;
                }
                match ctrl_listener.accept().await {
                    Ok((stream, peer)) => {
                        let pm = p_ctrl.clone();
                        let cb = cb_ctrl.clone();
                        tokio::spawn(async move {
                            let _ = handle_slim_player(stream, peer.ip(), pm, cb).await;
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        });

        let p_http = players.clone();
        let s_http = shutdown.clone();
        let http_task = tokio::spawn(async move {
            loop {
                if s_http.load(Ordering::Acquire) {
                    break;
                }
                match http_listener.accept().await {
                    Ok((stream, peer)) => {
                        let pm = p_http.clone();
                        tokio::spawn(async move {
                            let _ = handle_http_stream(stream, peer.ip(), pm).await;
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        });

        Ok(Self {
            control_addr,
            http_addr,
            players,
            shutdown,
            ctrl_task: Some(ctrl_task),
            http_task: Some(http_task),
        })
    }

    pub fn control_addr(&self) -> SocketAddr {
        self.control_addr
    }

    pub fn http_addr(&self) -> SocketAddr {
        self.http_addr
    }

    pub fn endpoints(&self) -> Vec<NetworkEndpoint> {
        let map = self.players.lock().unwrap();
        map.values()
            .map(|s| NetworkEndpoint {
                id: format!("slim:{}", s.info.mac),
                name: s.info.name.clone(),
                kind: EndpointKind::SlimProto,
                host: self.control_addr.ip().to_string(),
                control_port: self.control_addr.port(),
                audio_port: self.http_addr.port(),
                capabilities: EndpointCapabilities {
                    max_sample_rate: s.info.max_sample_rate,
                    max_bit_depth: 32,
                    supports_native_dsd: s.info.supports_dsd,
                    supports_dop: s.info.supports_dop,
                    supports_hardware_volume: true,
                    hardware_delay_ms: 0,
                    clock_priority: 40,
                },
                online: true,
            })
            .collect()
    }

    pub fn create_backend(&self, mac: &str) -> Option<SlimProtoOutputBackend> {
        let map = self.players.lock().unwrap();
        let sess = map.get(mac)?;
        Some(SlimProtoOutputBackend {
            mac: mac.to_string(),
            name: sess.info.name.clone(),
            http_port: self.http_addr.port(),
            players: self.players.clone(),
            stream_tx: None,
            bit_depth: 24,
            is_dsd: false,
            dsf_header_sent: false,
            active_format: None,
        })
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(t) = self.ctrl_task.take() {
            t.abort();
        }
        if let Some(t) = self.http_task.take() {
            t.abort();
        }
    }
}

impl Drop for SlimProtoServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Outgoing SlimProto frame: `[len: u16 BE = 4 + payload.len()][opcode: 4B][payload]`.
pub fn encode_slim_frame(opcode: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total_len = (4 + payload.len()) as u16;
    let mut out = Vec::with_capacity(2 + 4 + payload.len());
    out.extend_from_slice(&total_len.to_be_bytes());
    out.extend_from_slice(opcode);
    out.extend_from_slice(payload);
    out
}

pub fn encode_strm_cmd(
    command: u8,
    format_byte: u8,
    pcm_sample_size: u8,
    pcm_sample_rate: u8,
    pcm_channels: u8,
    pcm_endianness: u8,
    server_port: u16,
    http_request: &str,
) -> Vec<u8> {
    let mut payload = Vec::with_capacity(24 + http_request.len());
    payload.push(command); // 's', 'p', 'u', 'q', 't'
    payload.push(b'0'); // autostart: '0' off / '1' on
    payload.push(format_byte); // 'p' PCM, 'f' FLAC, 'o' OGG, etc.
    payload.push(pcm_sample_size); // '0'=8,'1'=16,'2'=20,'3'=32,'4'=24
    payload.push(pcm_sample_rate); // '0'=11k .. '9'=96k, ':'=176.4k, ';'=192k, '<'=352.8k, '='=384k
    payload.push(pcm_channels); // '1' mono, '2' stereo
    payload.push(pcm_endianness); // '0' BE, '1' LE
    payload.push(0); // threshold
    payload.push(0); // spdif_enable
    payload.push(0); // trans_period
    payload.push(b'0'); // trans_type
    payload.push(0); // flags
    payload.push(0); // output_threshold
    payload.push(0); // reserved
    payload.extend_from_slice(&0u32.to_be_bytes()); // replay_gain
    payload.extend_from_slice(&server_port.to_be_bytes());
    payload.extend_from_slice(&0u32.to_be_bytes()); // server_ip (0 = control peer)
    payload.extend_from_slice(http_request.as_bytes());
    encode_slim_frame(b"strm", &payload)
}

pub fn encode_audg_cmd(gain: u32, muted: bool) -> Vec<u8> {
    let g = if muted { 0u32 } else { gain };
    let mut payload = Vec::with_capacity(18);
    payload.extend_from_slice(&g.to_be_bytes()); // old left
    payload.extend_from_slice(&g.to_be_bytes()); // old right
    payload.push(1); // adjust
    payload.push(0xFF); // preamp
    payload.extend_from_slice(&g.to_be_bytes()); // new left (16.16 fixed)
    payload.extend_from_slice(&g.to_be_bytes()); // new right (16.16 fixed)
    encode_slim_frame(b"audg", &payload)
}

fn rate_to_slim_code_checked(rate: u32) -> CoreResult<u8> {
    let code = match rate {
        11_025 => b'0',
        22_050 => b'1',
        32_000 => b'2',
        44_100 => b'3',
        48_000 => b'4',
        8_000 => b'5',
        12_000 => b'6',
        16_000 => b'7',
        24_000 => b'8',
        96_000 => b'9',
        88_200 => b'?',
        176_400 => b':',
        192_000 => b';',
        352_800 => b'<',
        384_000 => b'=',
        _ => {
            return Err(CoreError::Unsupported(format!(
                "SlimProto does not support sample rate {rate} Hz"
            )));
        }
    };
    Ok(code)
}

fn build_streaming_dsf_header(sample_rate: u32, channels: u16) -> Vec<u8> {
    let ch = channels.max(1) as u32;
    let mut h = Vec::with_capacity(92);
    h.extend_from_slice(b"DSD ");
    h.extend_from_slice(&28u64.to_le_bytes());
    h.extend_from_slice(&0u64.to_le_bytes()); // unknown streaming file size
    h.extend_from_slice(&0u64.to_le_bytes()); // no metadata pointer
    h.extend_from_slice(b"fmt ");
    h.extend_from_slice(&52u64.to_le_bytes());
    h.extend_from_slice(&1u32.to_le_bytes()); // format version
    h.extend_from_slice(&0u32.to_le_bytes()); // format ID (DSD raw)
    h.extend_from_slice(&ch.to_le_bytes()); // channel type
    h.extend_from_slice(&ch.to_le_bytes()); // channel count
    h.extend_from_slice(&sample_rate.to_le_bytes());
    h.extend_from_slice(&1u32.to_le_bytes()); // bits per sample
    h.extend_from_slice(&0u64.to_le_bytes()); // unknown streaming sample count
    h.extend_from_slice(&4096u32.to_le_bytes()); // block size per channel
    h.extend_from_slice(&0u32.to_le_bytes()); // reserved
    h.extend_from_slice(b"data");
    h.extend_from_slice(&0u64.to_le_bytes()); // unknown streaming data size
    h
}

fn depth_to_slim_code(bits: u8) -> u8 {
    match bits {
        8 => b'0',
        16 => b'1',
        20 => b'2',
        24 => b'4',
        32 => b'3',
        _ => b'4',
    }
}

fn parse_helo(payload: &[u8]) -> Option<SlimPlayerInfo> {
    if payload.len() < 10 {
        return None;
    }
    let device_id = payload[0];
    let mac = format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        payload[2], payload[3], payload[4], payload[5], payload[6], payload[7]
    );
    let caps_str = if payload.len() > 36 {
        String::from_utf8_lossy(&payload[36..]).to_string()
    } else {
        String::new()
    };
    let mut name = format!("Squeezelite ({})", &mac[9..]);
    let mut max_sample_rate = 192_000u32;
    let mut supports_dsd = false;
    let mut supports_dop = false;

    for part in caps_str.split(',') {
        let p = part.trim();
        if let Some(val) = p.strip_prefix("Name=") {
            if !val.is_empty() {
                name = val.to_string();
            }
        } else if let Some(val) = p.strip_prefix("MaxSampleRate=") {
            if let Ok(sr) = val.parse::<u32>() {
                max_sample_rate = sr;
            }
        } else if p.eq_ignore_ascii_case("dsf") || p.eq_ignore_ascii_case("dff") {
            supports_dsd = true;
        } else if p.eq_ignore_ascii_case("dop") {
            supports_dop = true;
        }
    }

    Some(SlimPlayerInfo {
        mac,
        name,
        device_id,
        max_sample_rate,
        supports_dsd,
        supports_dop,
    })
}

async fn handle_slim_player(
    stream: TcpStream,
    peer_ip: IpAddr,
    players: Arc<Mutex<HashMap<String, PlayerSession>>>,
    on_players_changed: Arc<dyn Fn() + Send + Sync>,
) -> CoreResult<()> {
    let _ = stream.set_nodelay(true);
    let peer_ip = peer_ip.to_canonical();
    let (mut reader, mut writer) = stream.into_split();
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Vec<u8>>(64);

    let writer_task = tokio::spawn(async move {
        while let Some(frame) = cmd_rx.recv().await {
            if writer.write_all(&frame).await.is_err() {
                break;
            }
            let _ = writer.flush().await;
        }
    });

    let mut registered_mac: Option<String> = None;
    let mut hdr = [0u8; 8];
    loop {
        let read_hdr = if registered_mac.is_none() {
            match tokio::time::timeout(SLIM_IO_TIMEOUT, reader.read_exact(&mut hdr)).await {
                Ok(res) => res,
                Err(_) => break,
            }
        } else {
            reader.read_exact(&mut hdr).await
        };
        if read_hdr.is_err() {
            break;
        }
        let op = &hdr[0..4];
        let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        if len > 65_536 {
            break;
        }
        let mut payload = vec![0u8; len];
        if len > 0 {
            let read_payload = if registered_mac.is_none() {
                match tokio::time::timeout(SLIM_IO_TIMEOUT, reader.read_exact(&mut payload)).await {
                    Ok(res) => res,
                    Err(_) => break,
                }
            } else {
                reader.read_exact(&mut payload).await
            };
            if read_payload.is_err() {
                break;
            }
        }
        match op {
            b"HELO" => {
                if let Some(info) = parse_helo(&payload) {
                    let mac = info.mac.clone();
                    let mut map = players.lock().unwrap();
                    if let Some(existing) = map.get(&mac) {
                        if !existing.cmd_tx.is_closed() && existing.peer_ip != peer_ip {
                            // Reject MAC spoofing / hijacking from a different peer IP.
                            break;
                        }
                    }
                    let stream_token = generate_stream_token();
                    map.insert(
                        mac.clone(),
                        PlayerSession {
                            info,
                            peer_ip,
                            stream_token,
                            cmd_tx: cmd_tx.clone(),
                            stream_tx: None,
                            active_ext: "pcm".into(),
                            underrun_notify: Arc::new(AtomicBool::new(false)),
                        },
                    );
                    drop(map);
                    registered_mac = Some(mac);
                    on_players_changed();
                } else if registered_mac.is_none() {
                    break;
                }
            }
            b"STAT" => {
                if payload.len() >= 4 {
                    match &payload[0..4] {
                        b"STMt" => {
                            let keep = encode_strm_cmd(b't', b'p', b'0', b'0', b'2', b'1', 0, "");
                            let _ = cmd_tx.try_send(keep);
                        }
                        b"STMu" => {
                            if let Some(ref mac) = registered_mac {
                                if let Some(sess) = players.lock().unwrap().get(mac) {
                                    sess.underrun_notify.store(true, Ordering::Release);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            b"BYE!" => break,
            _ => {
                if registered_mac.is_none() {
                    break;
                }
            }
        }
    }

    if let Some(mac) = registered_mac {
        let mut map = players.lock().unwrap();
        let should_remove = map
            .get(&mac)
            .is_some_and(|sess| sess.cmd_tx.same_channel(&cmd_tx));
        if should_remove {
            map.remove(&mac);
            drop(map);
            on_players_changed();
        }
    }
    drop(cmd_tx);
    let _ = writer_task.await;
    Ok(())
}

enum HttpStreamAuth {
    Allowed(flume::Receiver<Vec<u8>>),
    Forbidden,
    NotFound,
}

fn authorize_http_stream(
    players: &mut HashMap<String, PlayerSession>,
    path: &str,
    http_peer_ip: IpAddr,
) -> HttpStreamAuth {
    let http_peer_ip = http_peer_ip.to_canonical();
    let Some(rest) = path.strip_prefix("/stream/") else {
        return HttpStreamAuth::NotFound;
    };
    let Some((mac, file_part)) = rest.split_once('/') else {
        // Legacy /stream/<mac>.<ext> without per-session token is rejected.
        let mac_only = rest.split('.').next().unwrap_or("");
        return if players.contains_key(mac_only) {
            HttpStreamAuth::Forbidden
        } else {
            HttpStreamAuth::NotFound
        };
    };
    let Some((provided_token, ext)) = file_part.rsplit_once('.') else {
        return HttpStreamAuth::NotFound;
    };
    let Some(sess) = players.get_mut(mac) else {
        return HttpStreamAuth::NotFound;
    };
    if sess.peer_ip != http_peer_ip
        || provided_token.is_empty()
        || !constant_time_eq(provided_token.as_bytes(), sess.stream_token.as_bytes())
        || ext != sess.active_ext
    {
        return HttpStreamAuth::Forbidden;
    }
    let (tx, rx) = flume::bounded::<Vec<u8>>(128);
    sess.stream_tx = Some(tx);
    HttpStreamAuth::Allowed(rx)
}

async fn handle_http_stream(
    stream: TcpStream,
    peer_ip: IpAddr,
    players: Arc<Mutex<HashMap<String, PlayerSession>>>,
) -> CoreResult<()> {
    handle_http_stream_with_timeout(stream, peer_ip, players, SLIM_IO_TIMEOUT).await
}

async fn handle_http_stream_with_timeout(
    mut stream: TcpStream,
    peer_ip: IpAddr,
    players: Arc<Mutex<HashMap<String, PlayerSession>>>,
    io_timeout: Duration,
) -> CoreResult<()> {
    let mut req_buf = Vec::with_capacity(512);
    let mut tmp = [0u8; 512];
    let read_res = tokio::time::timeout(io_timeout, async {
        loop {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok::<bool, std::io::Error>(false);
            }
            req_buf.extend_from_slice(&tmp[..n]);
            if req_buf.windows(4).any(|w| w == b"\r\n\r\n")
                || req_buf.windows(2).any(|w| w == b"\n\n")
            {
                return Ok(true);
            }
            if req_buf.len() > MAX_HTTP_HEADER_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "http header too large",
                ));
            }
        }
    })
    .await;
    match read_res {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return Ok(()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::InvalidData => {
            let _ = stream
                .write_all(b"HTTP/1.0 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                .await;
            return Ok(());
        }
        _ => return Ok(()),
    }

    let req = String::from_utf8_lossy(&req_buf);
    let first_line = req.lines().next().unwrap_or("");
    let path = first_line.split_whitespace().nth(1).unwrap_or("");

    let auth = {
        let mut map = players.lock().unwrap();
        authorize_http_stream(&mut map, path, peer_ip)
    };
    let rx = match auth {
        HttpStreamAuth::Allowed(rx) => rx,
        HttpStreamAuth::Forbidden => {
            let _ = stream
                .write_all(b"HTTP/1.0 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                .await;
            return Ok(());
        }
        HttpStreamAuth::NotFound => {
            let _ = stream
                .write_all(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .await;
            return Ok(());
        }
    };

    let content_type = if path.ends_with(".dsf") {
        "audio/dsd"
    } else {
        "audio/L24"
    };
    let resp = format!(
        "HTTP/1.0 200 OK\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;

    while let Ok(chunk) = rx.recv_async().await {
        if stream.write_all(&chunk).await.is_err() {
            break;
        }
    }
    let _ = stream.shutdown().await;
    Ok(())
}

pub struct SlimProtoOutputBackend {
    mac: String,
    name: String,
    http_port: u16,
    players: Arc<Mutex<HashMap<String, PlayerSession>>>,
    stream_tx: Option<flume::Sender<Vec<u8>>>,
    bit_depth: u8,
    is_dsd: bool,
    dsf_header_sent: bool,
    active_format: Option<AudioFormat>,
}

impl SlimProtoOutputBackend {
    fn send_cmd(&self, frame: Vec<u8>) -> CoreResult<()> {
        let map = self.players.lock().unwrap();
        let sess = map
            .get(&self.mac)
            .ok_or_else(|| CoreError::Backend("SlimProto player disconnected".into()))?;
        sess.cmd_tx
            .try_send(frame)
            .map_err(|_| CoreError::Backend("SlimProto control queue full".into()))
    }

    fn ensure_stream_tx(&mut self) -> Option<flume::Sender<Vec<u8>>> {
        if let Some(ref tx) = self.stream_tx {
            if !tx.is_disconnected() {
                return Some(tx.clone());
            }
        }
        let map = self.players.lock().unwrap();
        let tx = map.get(&self.mac).and_then(|s| s.stream_tx.clone());
        if tx.is_some() {
            self.stream_tx = tx.clone();
        }
        tx
    }
}

impl OutputBackend for SlimProtoOutputBackend {
    fn name(&self) -> &'static str {
        "SlimProto"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            id: format!("slim:{}", self.mac),
            name: self.name.clone(),
            is_default: false,
            backend: "SlimProto".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        }])
    }

    fn open(&mut self, format: AudioFormat, _config: &OutputConfig) -> CoreResult<SignalStage> {
        if format.channels > 2 {
            return Err(CoreError::Unsupported(format!(
                "SlimProto supports up to 2 channels (got {})",
                format.channels
            )));
        }
        let is_dsd = matches!(format.encoding, SampleEncoding::Dsd { .. });
        let rate_code = if is_dsd {
            b'3'
        } else {
            rate_to_slim_code_checked(format.sample_rate)?
        };
        let player_max_rate = {
            let map = self.players.lock().unwrap();
            map.get(&self.mac)
                .map(|s| s.info.max_sample_rate)
                .unwrap_or(192_000)
        };
        self.active_format = Some(format);
        self.is_dsd = is_dsd;
        self.dsf_header_sent = false;
        self.bit_depth = match format.bit_depth {
            16 => 16,
            24 => 24,
            _ => 32,
        };
        let ext = if self.is_dsd { "dsf" } else { "pcm" };
        let stream_token = {
            let mut map = self.players.lock().unwrap();
            let sess = map
                .get_mut(&self.mac)
                .ok_or_else(|| CoreError::Backend("SlimProto player not connected".into()))?;
            sess.stream_tx = None;
            sess.active_ext = ext.into();
            sess.stream_token = generate_stream_token();
            sess.underrun_notify.store(false, Ordering::Release);
            sess.stream_token.clone()
        };
        self.stream_tx = None;

        let _ = self.send_cmd(encode_strm_cmd(b'q', b'p', b'0', b'0', b'2', b'1', 0, ""));
        let http_req = format!("GET /stream/{}/{stream_token}.{ext} HTTP/1.0\r\n\r\n", self.mac);
        let fmt_byte = if self.is_dsd { b'd' } else { b'p' };
        let start = encode_strm_cmd(
            b's',
            fmt_byte,
            depth_to_slim_code(self.bit_depth),
            rate_code,
            if format.channels == 1 { b'1' } else { b'2' },
            b'1', // little-endian PCM
            self.http_port,
            &http_req,
        );
        self.send_cmd(start)?;

        let quality = if !is_dsd && format.sample_rate > player_max_rate {
            SignalQuality::HighQuality
        } else {
            SignalQuality::Lossless
        };
        let detail = if self.is_dsd {
            format!("SlimProto · {} · Native DSD", format.display_badge())
        } else {
            format!("SlimProto · {} · Bit-perfect PCM", format.display_badge())
        };
        Ok(SignalStage {
            name: self.name.clone(),
            detail,
            quality,
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        let mut waited = 0;
        let tx = loop {
            if let Some(tx) = self.ensure_stream_tx() {
                break tx;
            }
            if waited >= 200 {
                return Ok(0);
            }
            std::thread::sleep(Duration::from_millis(5));
            waited += 1;
        };

        let mut bytes = Vec::with_capacity(samples.len() * (self.bit_depth as usize / 8));
        match self.bit_depth {
            16 => {
                for &s in samples {
                    bytes.extend_from_slice(&((s >> 16) as i16).to_le_bytes());
                }
            }
            24 => {
                for &s in samples {
                    let v = s >> 8;
                    let le = v.to_le_bytes();
                    bytes.extend_from_slice(&le[0..3]);
                }
            }
            _ => {
                for &s in samples {
                    bytes.extend_from_slice(&s.to_le_bytes());
                }
            }
        }
        match tx.send_timeout(bytes, Duration::from_millis(200)) {
            Ok(()) => Ok(samples.len() / channels.max(1)),
            Err(flume::SendTimeoutError::Timeout(_)) => Ok(0),
            Err(flume::SendTimeoutError::Disconnected(_)) => {
                Err(CoreError::Backend("SlimProto stream disconnected".into()))
            }
        }
    }

    fn supports_native_dsd(&self) -> bool {
        if self.active_format.is_some() {
            return self.is_dsd;
        }
        self.players
            .lock()
            .unwrap()
            .get(&self.mac)
            .is_some_and(|s| s.info.supports_dsd)
    }

    fn write_dsd_bytes(&mut self, bytes: &[u8], _channels: usize) -> CoreResult<usize> {
        let mut waited = 0;
        let tx = loop {
            if let Some(tx) = self.ensure_stream_tx() {
                break tx;
            }
            if waited >= 200 {
                return Ok(0);
            }
            std::thread::sleep(Duration::from_millis(5));
            waited += 1;
        };
        if !self.dsf_header_sent {
            if let Some(fmt) = self.active_format {
                let hdr = build_streaming_dsf_header(fmt.sample_rate, fmt.channels);
                match tx.send_timeout(hdr, Duration::from_millis(200)) {
                    Ok(()) => self.dsf_header_sent = true,
                    Err(flume::SendTimeoutError::Timeout(_)) => return Ok(0),
                    Err(flume::SendTimeoutError::Disconnected(_)) => {
                        return Err(CoreError::Backend("SlimProto stream disconnected".into()));
                    }
                }
            }
        }
        match tx.send_timeout(bytes.to_vec(), Duration::from_millis(200)) {
            Ok(()) => Ok(bytes.len()),
            Err(flume::SendTimeoutError::Timeout(_)) => Ok(0),
            Err(flume::SendTimeoutError::Disconnected(_)) => {
                Err(CoreError::Backend("SlimProto stream disconnected".into()))
            }
        }
    }

    fn pause(&mut self) {
        let _ = self.send_cmd(encode_strm_cmd(b'p', b'p', b'0', b'0', b'2', b'1', 0, ""));
    }

    fn resume(&mut self) {
        let _ = self.send_cmd(encode_strm_cmd(b'u', b'p', b'0', b'0', b'2', b'1', 0, ""));
    }

    fn drain(&mut self) {
        self.stream_tx = None;
        let notify = {
            let mut map = self.players.lock().unwrap();
            map.get_mut(&self.mac).map(|sess| {
                sess.stream_tx = None;
                sess.underrun_notify.clone()
            })
        };
        if let Some(flag) = notify {
            let deadline = std::time::Instant::now() + Duration::from_millis(2000);
            while !flag.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                if !self.players.lock().unwrap().contains_key(&self.mac) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    fn close(&mut self) {
        self.stream_tx = None;
        if let Some(sess) = self.players.lock().unwrap().get_mut(&self.mac) {
            sess.stream_tx = None;
        }
        let _ = self.send_cmd(encode_strm_cmd(b'q', b'p', b'0', b'0', b'2', b'1', 0, ""));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_session(mac: &str, ip: &str, token: &str) -> (PlayerSession, mpsc::Receiver<Vec<u8>>) {
        let (tx, rx) = mpsc::channel(4);
        (
            PlayerSession {
                info: SlimPlayerInfo {
                    mac: mac.into(),
                    name: "Test Player".into(),
                    device_id: 12,
                    max_sample_rate: 192_000,
                    supports_dsd: false,
                    supports_dop: false,
                },
                peer_ip: ip.parse::<IpAddr>().unwrap().to_canonical(),
                stream_token: token.into(),
                cmd_tx: tx,
                stream_tx: None,
                active_ext: "pcm".into(),
                underrun_notify: Arc::new(AtomicBool::new(false)),
            },
            rx,
        )
    }

    #[test]
    fn http_stream_auth_checks_ip_token_and_extension() {
        let mut map = HashMap::new();
        let (sess, _rx) = make_session("aa:bb:cc:dd:ee:01", "192.0.2.10", "tok123");
        map.insert("aa:bb:cc:dd:ee:01".into(), sess);

        let good_ip: IpAddr = "192.0.2.10".parse().unwrap();
        let bad_ip: IpAddr = "192.0.2.99".parse().unwrap();

        assert!(matches!(
            authorize_http_stream(&mut map, "/stream/aa:bb:cc:dd:ee:01.pcm", good_ip),
            HttpStreamAuth::Forbidden
        ));
        assert!(matches!(
            authorize_http_stream(&mut map, "/stream/aa:bb:cc:dd:ee:01/wrong.pcm", good_ip),
            HttpStreamAuth::Forbidden
        ));
        assert!(matches!(
            authorize_http_stream(&mut map, "/stream/aa:bb:cc:dd:ee:01/tok123.pcm", bad_ip),
            HttpStreamAuth::Forbidden
        ));
        assert!(matches!(
            authorize_http_stream(&mut map, "/stream/aa:bb:cc:dd:ee:01/tok123.dsf", good_ip),
            HttpStreamAuth::Forbidden
        ));
        assert!(matches!(
            authorize_http_stream(&mut map, "/stream/00:00:00:00:00:00/tok123.pcm", good_ip),
            HttpStreamAuth::NotFound
        ));
        assert!(matches!(
            authorize_http_stream(&mut map, "/stream/aa:bb:cc:dd:ee:01/tok123.pcm", good_ip),
            HttpStreamAuth::Allowed(_)
        ));
    }

    #[tokio::test]
    async fn http_stream_slowloris_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let players: Arc<Mutex<HashMap<String, PlayerSession>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let p_c = players.clone();
        let server_task = tokio::spawn(async move {
            let (sock, peer) = listener.accept().await.unwrap();
            let _ = handle_http_stream_with_timeout(
                sock,
                peer.ip(),
                p_c,
                Duration::from_millis(150),
            )
            .await;
        });

        let mut cli = TcpStream::connect(addr).await.unwrap();
        cli.write_all(b"GET /stream/aa:bb").await.unwrap();
        let started = std::time::Instant::now();
        let mut buf = [0u8; 64];
        let n = cli.read(&mut buf).await.unwrap();
        assert_eq!(n, 0, "server must close Slowloris connection on timeout");
        assert!(started.elapsed() < Duration::from_secs(2));
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn handle_slim_player_rejects_mac_spoofing_from_different_ip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let players: Arc<Mutex<HashMap<String, PlayerSession>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let cb: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});

        let ip_a: IpAddr = "192.0.2.10".parse().unwrap();
        let ip_b: IpAddr = "192.0.2.20".parse().unwrap();

        let make_helo = || {
            let mut payload = vec![12u8, 0u8];
            payload.extend_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x77]);
            payload.resize(36, 0);
            payload.extend_from_slice(b"Name=Real Player");
            let mut frame = Vec::with_capacity(8 + payload.len());
            frame.extend_from_slice(b"HELO");
            frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            frame.extend_from_slice(&payload);
            frame
        };

        let p1 = players.clone();
        let cb1 = cb.clone();
        let s1_task = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let _ = handle_slim_player(sock, ip_a, p1, cb1).await;
        });
        let mut real_cli = TcpStream::connect(addr).await.unwrap();
        real_cli.write_all(&make_helo()).await.unwrap();
        real_cli.flush().await.unwrap();

        // Wait until real player registers.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while players.lock().unwrap().is_empty() {
            assert!(tokio::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let orig_token = players
            .lock()
            .unwrap()
            .get("aa:bb:cc:dd:ee:77")
            .unwrap()
            .stream_token
            .clone();

        // Attacker from different IP tries to hijack the same MAC.
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let p2 = players.clone();
        let cb2 = cb.clone();
        let s2_task = tokio::spawn(async move {
            let (sock, _) = listener2.accept().await.unwrap();
            let _ = handle_slim_player(sock, ip_b, p2, cb2).await;
        });
        let mut spoof_cli = TcpStream::connect(addr2).await.unwrap();
        spoof_cli.write_all(&make_helo()).await.unwrap();
        spoof_cli.flush().await.unwrap();

        let mut buf = [0u8; 16];
        let n = tokio::time::timeout(Duration::from_secs(2), spoof_cli.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 0, "spoofed HELO connection must be closed");
        s2_task.await.unwrap();

        // Original player must remain intact with unchanged peer_ip and stream_token.
        {
            let map = players.lock().unwrap();
            let sess = map.get("aa:bb:cc:dd:ee:77").expect("real player must remain registered");
            assert_eq!(sess.peer_ip, ip_a);
            assert_eq!(sess.stream_token, orig_token);
        }

        // Clean disconnect removes the real player.
        real_cli.write_all(b"BYE!").await.unwrap();
        real_cli.write_all(&0u32.to_be_bytes()).await.unwrap();
        real_cli.flush().await.unwrap();
        s1_task.await.unwrap();
        assert!(players.lock().unwrap().is_empty());
    }
}
