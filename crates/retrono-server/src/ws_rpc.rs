use futures_util::{SinkExt, StreamExt};
use retrono_core::{
    CoreCommand, CoreEvent, CoreResult, LibraryStats, PlaybackState, QueueSnapshot, SearchResults,
    ZonesSnapshot,
};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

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
    pub fn start(
        bind_addr: SocketAddr,
        cmd_tx: flume::Sender<CoreCommand>,
        state: RpcStateProvider,
        evt_tx: broadcast::Sender<CoreEvent>,
    ) -> CoreResult<Self> {
        let std_listener = std::net::TcpListener::bind(bind_addr)?;
        std_listener.set_nonblocking(true)?;
        let addr = std_listener.local_addr()?;
        let listener = TcpListener::from_std(std_listener)?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop_c = shutdown.clone();

        let task = tokio::spawn(async move {
            loop {
                if stop_c.load(Ordering::Acquire) {
                    break;
                }
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let c_tx = cmd_tx.clone();
                        let s_fn = state.clone();
                        let e_rx = evt_tx.subscribe();
                        tokio::spawn(async move {
                            let _ = handle_ws_client(stream, c_tx, s_fn, e_rx).await;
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

async fn handle_ws_client(
    stream: tokio::net::TcpStream,
    cmd_tx: flume::Sender<CoreCommand>,
    state: RpcStateProvider,
    mut evt_rx: broadcast::Receiver<CoreEvent>,
) -> CoreResult<()> {
    let ws = tokio_tungstenite::accept_async(stream)
        .await
        .map_err(|e| retrono_core::CoreError::Backend(format!("ws accept failed: {e}")))?;
    let (mut ws_tx, mut ws_rx) = ws.split();
    let mut subscribed = false;

    loop {
        tokio::select! {
            incoming = ws_rx.next() => {
                let Some(Ok(msg)) = incoming else {
                    break;
                };
                match msg {
                    Message::Text(txt) => {
                        let resp = handle_json_rpc(&txt, &cmd_tx, &state, &mut subscribed).await;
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
            let pos = params
                .get("position_secs")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let _ = cmd_tx.send(CoreCommand::Seek(pos));
            rpc_ok(id, json!({ "ok": true }))
        }
        "transport.set_volume" => {
            let vol = params
                .get("volume")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32;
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
            let q = params
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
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
