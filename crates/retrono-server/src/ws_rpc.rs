use futures_util::{SinkExt, StreamExt};
use retrono_core::{
    CoreCommand, CoreEvent, CoreResult, LibraryStats, PlaybackState, QueueSnapshot, SearchResults,
    ZonesSnapshot,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, broadcast};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

pub const DEFAULT_MAX_CONNECTIONS: usize = 32;
pub const MAX_WS_MESSAGE_SIZE: usize = 64 * 1024;
pub const MAX_SEARCH_QUERY_LEN: usize = 256;
pub const SEARCH_RATE_LIMIT_MAX: usize = 10;
pub const SEARCH_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct WsRpcConfig {
    pub bind_addr: SocketAddr,
    pub auth_token: Option<String>,
    pub allowed_origins: Vec<String>,
    pub max_connections: usize,
}

impl Default for WsRpcConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            auth_token: None,
            allowed_origins: Vec::new(),
            max_connections: DEFAULT_MAX_CONNECTIONS,
        }
    }
}

#[derive(Clone)]
pub struct RpcStateProvider {
    pub playback: Arc<dyn Fn() -> PlaybackState + Send + Sync>,
    pub zones: Arc<dyn Fn() -> ZonesSnapshot + Send + Sync>,
    pub queue: Arc<dyn Fn() -> QueueSnapshot + Send + Sync>,
    pub stats: Arc<dyn Fn() -> LibraryStats + Send + Sync>,
    pub search: Arc<dyn Fn(&str) -> Option<SearchResults> + Send + Sync>,
}

pub struct WsRpcServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl WsRpcServer {
    #[allow(dead_code)]
    pub fn start(
        bind_addr: SocketAddr,
        cmd_tx: flume::Sender<CoreCommand>,
        state: RpcStateProvider,
        evt_tx: broadcast::Sender<CoreEvent>,
    ) -> CoreResult<Self> {
        Self::start_with_config(
            WsRpcConfig {
                bind_addr,
                ..Default::default()
            },
            cmd_tx,
            state,
            evt_tx,
        )
    }

    pub fn start_with_config(
        cfg: WsRpcConfig,
        cmd_tx: flume::Sender<CoreCommand>,
        state: RpcStateProvider,
        evt_tx: broadcast::Sender<CoreEvent>,
    ) -> CoreResult<Self> {
        let std_listener = std::net::TcpListener::bind(cfg.bind_addr)?;
        std_listener.set_nonblocking(true)?;
        let addr = std_listener.local_addr()?;
        let listener = TcpListener::from_std(std_listener)?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop_c = shutdown.clone();
        let auth_token = Arc::new(
            cfg.auth_token
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty()),
        );
        let allowed_origins: Arc<Vec<String>> = Arc::new(
            cfg.allowed_origins
                .into_iter()
                .map(|o| o.trim().to_string())
                .filter(|o| !o.is_empty())
                .collect(),
        );
        let max_conns = cfg.max_connections.max(1);
        let conn_sem = Arc::new(Semaphore::new(max_conns));

        let task = tokio::spawn(async move {
            loop {
                if stop_c.load(Ordering::Acquire) {
                    break;
                }
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
                            drop(stream);
                            continue;
                        };
                        let c_tx = cmd_tx.clone();
                        let s_fn = state.clone();
                        let e_rx = evt_tx.subscribe();
                        let tok = auth_token.clone();
                        let origins = allowed_origins.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let _ = handle_ws_client(stream, c_tx, s_fn, e_rx, tok, origins).await;
                        });
                    }
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
                }
            }
        });

        Ok(Self {
            addr,
            shutdown,
            task: Some(task),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Drop for WsRpcServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff: usize = a.len() ^ b.len();
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= (ba ^ bb) as usize;
    }
    diff == 0
}

fn http_error_response(status: StatusCode, body: &str) -> ErrorResponse {
    tokio_tungstenite::tungstenite::http::Response::builder()
        .status(status)
        .body(Some(body.to_string()))
        .expect("valid HTTP error response")
}

fn extract_auth_token(req: &Request) -> Option<&str> {
    if let Some(val) = req.headers().get("authorization") {
        if let Ok(s) = val.to_str() {
            let trimmed = s.trim();
            if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("bearer ") {
                return Some(trimmed[7..].trim());
            }
        }
    }
    if let Some(val) = req.headers().get("x-retrono-token") {
        if let Ok(s) = val.to_str() {
            return Some(s.trim());
        }
    }
    None
}

async fn handle_ws_client(
    stream: tokio::net::TcpStream,
    cmd_tx: flume::Sender<CoreCommand>,
    state: RpcStateProvider,
    mut evt_rx: broadcast::Receiver<CoreEvent>,
    auth_token: Arc<Option<String>>,
    allowed_origins: Arc<Vec<String>>,
) -> CoreResult<()> {
    let mut ws_cfg = WebSocketConfig::default();
    ws_cfg.max_message_size = Some(MAX_WS_MESSAGE_SIZE);
    ws_cfg.max_frame_size = Some(MAX_WS_MESSAGE_SIZE);

    let callback = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        if let Some(origin_hdr) = req.headers().get("origin") {
            let origin = origin_hdr.to_str().map(str::trim).unwrap_or("");
            if origin.is_empty()
                || allowed_origins.is_empty()
                || !allowed_origins.iter().any(|allowed| allowed == origin)
            {
                return Err(http_error_response(
                    StatusCode::FORBIDDEN,
                    "Forbidden origin",
                ));
            }
        }
        if let Some(expected) = auth_token.as_deref() {
            let ok = extract_auth_token(req)
                .is_some_and(|provided| constant_time_eq(provided.as_bytes(), expected.as_bytes()));
            if !ok {
                return Err(http_error_response(
                    StatusCode::UNAUTHORIZED,
                    "Unauthorized",
                ));
            }
        }
        Ok(resp)
    };

    let ws = tokio_tungstenite::accept_hdr_async_with_config(stream, callback, Some(ws_cfg))
        .await
        .map_err(|e| retrono_core::CoreError::Backend(format!("ws accept failed: {e}")))?;
    let (mut ws_tx, mut ws_rx) = ws.split();
    let mut subscribed = false;
    let mut search_times: VecDeque<Instant> = VecDeque::new();

    loop {
        tokio::select! {
            incoming = ws_rx.next() => {
                let Some(Ok(msg)) = incoming else {
                    break;
                };
                match msg {
                    Message::Text(txt) => {
                        let resp = handle_json_rpc(&txt, &cmd_tx, &state, &mut subscribed, &mut search_times).await;
                        if ws_tx.send(Message::Text(resp.into())).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    Message::Ping(p) => {
                        let _ = ws_tx.send(Message::Pong(p)).await;
                    }
                    _ => {}
                }
            }
            ev = evt_rx.recv(), if subscribed => {
                match ev {
                    Ok(CoreEvent::PlaybackUpdated(st)) => {
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "playback.updated",
                            "params": st,
                        });
                        if ws_tx.send(Message::Text(notif.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(CoreEvent::PlaybackPositionUpdated { position_secs, processing_speed, clipping }) => {
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "playback.position",
                            "params": {
                                "position_secs": position_secs,
                                "processing_speed": processing_speed,
                                "clipping": clipping,
                            },
                        });
                        if ws_tx.send(Message::Text(notif.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(CoreEvent::ZonesUpdated(z)) => {
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "zones.updated",
                            "params": z,
                        });
                        if ws_tx.send(Message::Text(notif.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(CoreEvent::QueueUpdated(q)) => {
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "queue.updated",
                            "params": q,
                        });
                        if ws_tx.send(Message::Text(notif.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let msgs = [
                            json!({
                                "jsonrpc": "2.0",
                                "method": "playback.updated",
                                "params": (state.playback)(),
                            }),
                            json!({
                                "jsonrpc": "2.0",
                                "method": "zones.updated",
                                "params": (state.zones)(),
                            }),
                            json!({
                                "jsonrpc": "2.0",
                                "method": "queue.updated",
                                "params": (state.queue)(),
                            }),
                        ];
                        for notif in msgs {
                            if ws_tx.send(Message::Text(notif.to_string().into())).await.is_err() {
                                return Ok(());
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    Ok(())
}

fn rpc_ok(id: Value, result: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
    .to_string()
}

fn rpc_err(id: Value, code: i32, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
    .to_string()
}

async fn handle_json_rpc(
    raw: &str,
    cmd_tx: &flume::Sender<CoreCommand>,
    state: &RpcStateProvider,
    subscribed: &mut bool,
    search_times: &mut VecDeque<Instant>,
) -> String {
    let Ok(req) = serde_json::from_str::<Value>(raw) else {
        return rpc_err(Value::Null, -32700, "parse error");
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "subscribe" => {
            *subscribed = true;
            rpc_ok(id, json!({ "subscribed": true }))
        }
        "transport.play_pause" => {
            let _ = cmd_tx.send(CoreCommand::TogglePlayPause);
            rpc_ok(id, json!({ "ok": true }))
        }
        "transport.stop" => {
            let _ = cmd_tx.send(CoreCommand::Stop);
            rpc_ok(id, json!({ "ok": true }))
        }
        "transport.next" => {
            let _ = cmd_tx.send(CoreCommand::NextTrack);
            rpc_ok(id, json!({ "ok": true }))
        }
        "transport.prev" => {
            let _ = cmd_tx.send(CoreCommand::PrevTrack);
            rpc_ok(id, json!({ "ok": true }))
        }
        "transport.seek" => {
            let Some(pos) = params.get("position_secs").and_then(Value::as_f64) else {
                return rpc_err(
                    id,
                    -32602,
                    "invalid params: position_secs must be a finite non-negative number",
                );
            };
            if !pos.is_finite() || pos < 0.0 {
                return rpc_err(
                    id,
                    -32602,
                    "invalid params: position_secs must be a finite non-negative number",
                );
            }
            let _ = cmd_tx.send(CoreCommand::Seek(pos));
            rpc_ok(id, json!({ "ok": true }))
        }
        "transport.set_volume" => {
            let Some(vol_f64) = params.get("volume").and_then(Value::as_f64) else {
                return rpc_err(
                    id,
                    -32602,
                    "invalid params: volume must be a finite number in 0.0..=1.0",
                );
            };
            if !vol_f64.is_finite() || !(0.0..=1.0).contains(&vol_f64) {
                return rpc_err(
                    id,
                    -32602,
                    "invalid params: volume must be a finite number in 0.0..=1.0",
                );
            }
            let vol = vol_f64 as f32;
            let _ = cmd_tx.send(CoreCommand::SetVolume(vol));
            rpc_ok(id, json!({ "ok": true, "volume": vol }))
        }
        "transport.toggle_mute" => {
            let _ = cmd_tx.send(CoreCommand::ToggleMute);
            rpc_ok(id, json!({ "ok": true }))
        }
        "zones.list" => rpc_ok(id, serde_json::to_value((state.zones)()).unwrap_or(Value::Null)),
        "zones.select" => {
            let zone_id = params
                .get("zone_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let _ = cmd_tx.send(CoreCommand::SelectZone(zone_id));
            rpc_ok(id, json!({ "ok": true }))
        }
        "zones.group" => {
            let master_id = params
                .get("master_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let member_ids: Vec<String> = params
                .get("member_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let _ = cmd_tx.send(CoreCommand::GroupZones {
                master_id,
                member_ids,
            });
            rpc_ok(id, json!({ "ok": true }))
        }
        "zones.ungroup" => {
            let zone_id = params
                .get("zone_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let _ = cmd_tx.send(CoreCommand::UngroupZone(zone_id));
            rpc_ok(id, json!({ "ok": true }))
        }
        "zones.transfer" => {
            let from_zone_id = params
                .get("from_zone_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let to_zone_id = params
                .get("to_zone_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let _ = cmd_tx.send(CoreCommand::TransferZone {
                from_zone_id,
                to_zone_id,
            });
            rpc_ok(id, json!({ "ok": true }))
        }
        "playback.get_state" => {
            rpc_ok(id, serde_json::to_value((state.playback)()).unwrap_or(Value::Null))
        }
        "queue.get" => rpc_ok(id, serde_json::to_value((state.queue)()).unwrap_or(Value::Null)),
        "library.stats" => {
            let getter = state.stats.clone();
            let stats = tokio::task::spawn_blocking(move || (getter)())
                .await
                .unwrap_or_default();
            rpc_ok(id, serde_json::to_value(stats).unwrap_or(Value::Null))
        }
        "library.search" => {
            let now = Instant::now();
            while search_times
                .front()
                .is_some_and(|t| now.duration_since(*t) >= SEARCH_RATE_LIMIT_WINDOW)
            {
                search_times.pop_front();
            }
            if search_times.len() >= SEARCH_RATE_LIMIT_MAX {
                return rpc_err(id, -32000, "rate limit exceeded for library.search");
            }
            let q = params
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if q.chars().count() > MAX_SEARCH_QUERY_LEN {
                return rpc_err(
                    id,
                    -32602,
                    "invalid params: search query exceeds maximum length (256)",
                );
            }
            search_times.push_back(now);
            let getter = state.search.clone();
            let res = tokio::task::spawn_blocking(move || (getter)(&q))
                .await
                .ok()
                .flatten();
            rpc_ok(id, serde_json::to_value(res).unwrap_or(Value::Null))
        }
        _ => rpc_err(id, -32601, "method not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::HeaderValue;

    fn dummy_provider() -> RpcStateProvider {
        RpcStateProvider {
            playback: Arc::new(PlaybackState::default),
            zones: Arc::new(ZonesSnapshot::default),
            queue: Arc::new(QueueSnapshot::default),
            stats: Arc::new(LibraryStats::default),
            search: Arc::new(|q| {
                Some(SearchResults {
                    query: q.to_string(),
                    ..Default::default()
                })
            }),
        }
    }

    fn start_test_server(
        auth_token: Option<&str>,
        allowed_origins: Vec<&str>,
        max_connections: usize,
    ) -> (WsRpcServer, flume::Receiver<CoreCommand>) {
        let (cmd_tx, cmd_rx) = flume::unbounded();
        let (evt_tx, _) = broadcast::channel(16);
        let cfg = WsRpcConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            auth_token: auth_token.map(String::from),
            allowed_origins: allowed_origins.into_iter().map(String::from).collect(),
            max_connections,
        };
        let srv = WsRpcServer::start_with_config(cfg, cmd_tx, dummy_provider(), evt_tx).unwrap();
        (srv, cmd_rx)
    }

    #[test]
    fn constant_time_eq_checks_exact_bytes_and_length() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret1"));
        assert!(!constant_time_eq(&[0u8; 1], &[0u8; 257]));
    }

    #[tokio::test]
    async fn origin_header_enforcement() {
        // Empty allowed_origins rejects any Origin header, allows missing Origin.
        let (mut srv, _rx) = start_test_server(None, vec![], DEFAULT_MAX_CONNECTIONS);
        let url = format!("ws://{}", srv.addr());

        let mut req = url.as_str().into_client_request().unwrap();
        req.headers_mut()
            .insert("Origin", HeaderValue::from_static("https://evil.example"));
        let err = tokio_tungstenite::connect_async(req).await.unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("403"), "expected 403 for forbidden origin, got: {msg}");

        let (ws, resp) = tokio_tungstenite::connect_async(&url).await.unwrap();
        assert_eq!(resp.status(), StatusCode::SWITCHING_PROTOCOLS);
        drop(ws);
        srv.shutdown();

        // Explicit allowlist allows matching Origin and rejects others.
        let (mut srv2, _rx2) =
            start_test_server(None, vec!["https://app.retrono.local"], DEFAULT_MAX_CONNECTIONS);
        let url2 = format!("ws://{}", srv2.addr());

        let mut bad = url2.as_str().into_client_request().unwrap();
        bad.headers_mut()
            .insert("Origin", HeaderValue::from_static("https://evil.example"));
        let err2 = tokio_tungstenite::connect_async(bad).await.unwrap_err();
        assert!(err2.to_string().contains("403"));

        let mut good = url2.as_str().into_client_request().unwrap();
        good.headers_mut().insert(
            "Origin",
            HeaderValue::from_static("https://app.retrono.local"),
        );
        let (_ws2, resp2) = tokio_tungstenite::connect_async(good).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::SWITCHING_PROTOCOLS);
        srv2.shutdown();
    }

    #[tokio::test]
    async fn auth_token_enforcement() {
        let (mut srv, _rx) = start_test_server(Some("top-secret-token"), vec![], 8);
        let url = format!("ws://{}", srv.addr());

        // Missing token -> 401
        let err_missing = tokio_tungstenite::connect_async(&url).await.unwrap_err();
        assert!(
            err_missing.to_string().contains("401"),
            "expected 401, got: {err_missing}"
        );

        // Wrong token -> 401
        let mut wrong = url.as_str().into_client_request().unwrap();
        wrong.headers_mut().insert(
            "Authorization",
            HeaderValue::from_static("Bearer wrong-token"),
        );
        let err_wrong = tokio_tungstenite::connect_async(wrong).await.unwrap_err();
        assert!(err_wrong.to_string().contains("401"));

        // Valid Authorization: Bearer -> 101 Switching Protocols
        let mut bearer = url.as_str().into_client_request().unwrap();
        bearer.headers_mut().insert(
            "Authorization",
            HeaderValue::from_static("Bearer top-secret-token"),
        );
        let (ws_b, resp_b) = tokio_tungstenite::connect_async(bearer).await.unwrap();
        assert_eq!(resp_b.status(), StatusCode::SWITCHING_PROTOCOLS);
        drop(ws_b);

        // Valid X-Retrono-Token -> 101 Switching Protocols
        let mut hdr = url.as_str().into_client_request().unwrap();
        hdr.headers_mut().insert(
            "X-Retrono-Token",
            HeaderValue::from_static("top-secret-token"),
        );
        let (ws_h, resp_h) = tokio_tungstenite::connect_async(hdr).await.unwrap();
        assert_eq!(resp_h.status(), StatusCode::SWITCHING_PROTOCOLS);
        drop(ws_h);

        srv.shutdown();
    }

    #[tokio::test]
    async fn volume_and_seek_validation() {
        let (cmd_tx, cmd_rx) = flume::unbounded();
        let state = dummy_provider();
        let mut subscribed = false;
        let mut times = VecDeque::new();

        for bad_vol in [
            r#"{"jsonrpc":"2.0","id":1,"method":"transport.set_volume","params":{"volume":-0.1}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"transport.set_volume","params":{"volume":1.5}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"transport.set_volume","params":{"volume":"NaN"}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"transport.set_volume","params":{"volume":"Infinity"}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"transport.set_volume","params":{}}"#,
        ] {
            let out = handle_json_rpc(bad_vol, &cmd_tx, &state, &mut subscribed, &mut times).await;
            let v: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["error"]["code"], -32602, "expected -32602 for {bad_vol}, got {v}");
        }
        for bad_seek in [
            r#"{"jsonrpc":"2.0","id":10,"method":"transport.seek","params":{"position_secs":-1.0}}"#,
            r#"{"jsonrpc":"2.0","id":11,"method":"transport.seek","params":{"position_secs":"NaN"}}"#,
            r#"{"jsonrpc":"2.0","id":12,"method":"transport.seek","params":{"position_secs":"Infinity"}}"#,
            r#"{"jsonrpc":"2.0","id":14,"method":"transport.seek","params":{}}"#,
        ] {
            let out = handle_json_rpc(bad_seek, &cmd_tx, &state, &mut subscribed, &mut times).await;
            let v: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["error"]["code"], -32602, "expected -32602 for {bad_seek}, got {v}");
        }
        // Overflowing JSON numbers (1e309) are rejected during JSON parsing (-32700).
        for unparseable in [
            r#"{"jsonrpc":"2.0","id":5,"method":"transport.set_volume","params":{"volume":1e309}}"#,
            r#"{"jsonrpc":"2.0","id":13,"method":"transport.seek","params":{"position_secs":1e309}}"#,
        ] {
            let out = handle_json_rpc(unparseable, &cmd_tx, &state, &mut subscribed, &mut times).await;
            let v: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["error"]["code"], -32700, "expected -32700 for {unparseable}, got {v}");
        }
        assert!(cmd_rx.try_recv().is_err(), "no invalid commands should be sent");

        // Valid values succeed
        let ok_vol = handle_json_rpc(
            r#"{"jsonrpc":"2.0","id":20,"method":"transport.set_volume","params":{"volume":0.5}}"#,
            &cmd_tx,
            &state,
            &mut subscribed,
            &mut times,
        )
        .await;
        assert!(serde_json::from_str::<Value>(&ok_vol).unwrap()["result"]["ok"] == true);
        let ok_seek = handle_json_rpc(
            r#"{"jsonrpc":"2.0","id":21,"method":"transport.seek","params":{"position_secs":12.5}}"#,
            &cmd_tx,
            &state,
            &mut subscribed,
            &mut times,
        )
        .await;
        assert!(serde_json::from_str::<Value>(&ok_seek).unwrap()["result"]["ok"] == true);
    }

    #[tokio::test]
    async fn search_query_length_and_rate_limit() {
        let (cmd_tx, _cmd_rx) = flume::unbounded();
        let state = dummy_provider();
        let mut subscribed = false;
        let mut times = VecDeque::new();

        // Overlong query rejected without consuming rate limit slot.
        let long_q = "a".repeat(MAX_SEARCH_QUERY_LEN + 1);
        let req_long = json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "library.search",
            "params": { "query": long_q }
        })
        .to_string();
        let out_long = handle_json_rpc(&req_long, &cmd_tx, &state, &mut subscribed, &mut times).await;
        let v_long: Value = serde_json::from_str(&out_long).unwrap();
        assert_eq!(v_long["error"]["code"], -32602);

        for i in 0..SEARCH_RATE_LIMIT_MAX {
            let req = json!({
                "jsonrpc": "2.0",
                "id": i + 1,
                "method": "library.search",
                "params": { "query": "jazz" }
            })
            .to_string();
            let out = handle_json_rpc(&req, &cmd_tx, &state, &mut subscribed, &mut times).await;
            let v: Value = serde_json::from_str(&out).unwrap();
            assert!(v.get("result").is_some(), "request {i} should succeed: {v}");
        }

        let req_limited = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "library.search",
            "params": { "query": "jazz" }
        })
        .to_string();
        let out_limited =
            handle_json_rpc(&req_limited, &cmd_tx, &state, &mut subscribed, &mut times).await;
        let v_limited: Value = serde_json::from_str(&out_limited).unwrap();
        assert_eq!(v_limited["error"]["code"], -32000);
    }

    #[tokio::test]
    async fn max_connections_enforced() {
        let (mut srv, _rx) = start_test_server(None, vec![], 1);
        let url = format!("ws://{}", srv.addr());

        let (_ws1, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let res2 = tokio_tungstenite::connect_async(&url).await;
        assert!(res2.is_err(), "second connection beyond cap should be rejected");
        srv.shutdown();
    }
}
