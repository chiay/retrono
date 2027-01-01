use crate::framing::{
    MAX_COMMAND_FRAME_LEN, read_frame_limited, read_frame_with_timeout, write_frame,
};
use crate::orat::protocol::{OratRemoteMsg, constant_time_eq};
use retrono_core::{CoreCommand, CoreError, CoreEvent, CoreResult};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

const MAX_REMOTE_CLIENTS: usize = 32;
const REMOTE_HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_HELLO_MAX_LEN: usize = 64 * 1024;

pub struct OratRemoteServer {
    addr: SocketAddr,
    connected_clients: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl OratRemoteServer {
    pub fn start(
        bind_addr: SocketAddr,
        cmd_tx: flume::Sender<CoreCommand>,
        evt_tx: broadcast::Sender<CoreEvent>,
        initial_events: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync>,
        resync_events: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync>,
    ) -> CoreResult<Self> {
        Self::start_with_auth(
            bind_addr,
            cmd_tx,
            evt_tx,
            initial_events,
            resync_events,
            None,
        )
    }

    pub fn start_with_auth(
        bind_addr: SocketAddr,
        cmd_tx: flume::Sender<CoreCommand>,
        evt_tx: broadcast::Sender<CoreEvent>,
        initial_events: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync>,
        resync_events: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync>,
        auth_token: Option<String>,
    ) -> CoreResult<Self> {
        let std_listener = std::net::TcpListener::bind(bind_addr)?;
        std_listener.set_nonblocking(true)?;
        let addr = std_listener.local_addr()?;
        let listener = TcpListener::from_std(std_listener)?;

        let connected = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let auth_token = auth_token.map(Arc::new);
        let conn_c = connected.clone();
        let stop_c = shutdown.clone();

        let task = tokio::spawn(async move {
            loop {
                if stop_c.load(Ordering::Acquire) {
                    break;
                }
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let acquired = loop {
                            let cur = conn_c.load(Ordering::Acquire);
                            if cur >= MAX_REMOTE_CLIENTS {
                                break false;
                            }
                            if conn_c
                                .compare_exchange_weak(
                                    cur,
                                    cur + 1,
                                    Ordering::AcqRel,
                                    Ordering::Acquire,
                                )
                                .is_ok()
                            {
                                break true;
                            }
                        };
                        if !acquired {
                            drop(stream);
                            continue;
                        }
                        let c_tx = cmd_tx.clone();
                        let e_tx = evt_tx.clone();
                        let init_fn = initial_events.clone();
                        let resync_fn = resync_events.clone();
                        let token_c = auth_token.clone();
                        let cnt = conn_c.clone();
                        tokio::spawn(async move {
                            let _ = handle_remote_client(
                                stream,
                                c_tx,
                                e_tx,
                                init_fn,
                                resync_fn,
                                token_c,
                            )
                            .await;
                            cnt.fetch_sub(1, Ordering::Release);
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        });

        Ok(Self {
            addr,
            connected_clients: connected,
            shutdown,
            task: Some(task),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn connected_clients(&self) -> usize {
        self.connected_clients.load(Ordering::Relaxed)
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Drop for OratRemoteServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn handle_remote_client(
    stream: TcpStream,
    cmd_tx: flume::Sender<CoreCommand>,
    evt_tx: broadcast::Sender<CoreEvent>,
    initial_events: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync>,
    resync_events: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync>,
    auth_token: Option<Arc<String>>,
) -> CoreResult<()> {
    let _ = stream.set_nodelay(true);
    let (mut reader, mut writer) = stream.into_split();

    if let Some(expected) = auth_token {
        let hello = read_frame_with_timeout::<_, OratRemoteMsg>(
            &mut reader,
            REMOTE_HELLO_MAX_LEN,
            REMOTE_HELLO_TIMEOUT,
        )
        .await;
        match hello {
            Ok(Some(OratRemoteMsg::ClientHello {
                auth_token: Some(ref provided),
                ..
            })) if constant_time_eq(provided.as_bytes(), expected.as_bytes()) => {}
            _ => return Ok(()),
        }
    }

    let mut evt_rx = evt_tx.subscribe();
    let init = (initial_events)();
    for ev in init {
        write_frame(&mut writer, &OratRemoteMsg::Event(ev)).await?;
    }

    let write_task = tokio::spawn(async move {
        loop {
            match evt_rx.recv().await {
                Ok(ev) => {
                    if write_frame(&mut writer, &OratRemoteMsg::Event(ev))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    for ev in (resync_events)() {
                        if write_frame(&mut writer, &OratRemoteMsg::Event(ev))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    while let Ok(Some(msg)) =
        read_frame_limited::<_, OratRemoteMsg>(&mut reader, MAX_COMMAND_FRAME_LEN).await
    {
        match msg {
            OratRemoteMsg::Command(cmd) => {
                if cmd_tx.send(cmd).is_err() {
                    break;
                }
            }
            OratRemoteMsg::ClientHello { .. } | OratRemoteMsg::Event(_) => {}
        }
    }

    write_task.abort();
    Ok(())
}

/// Connect a `--remote` desktop client to a headless `retrono-server` over ORAT TCP control.
pub fn connect_remote(
    addr: &str,
) -> CoreResult<(flume::Sender<CoreCommand>, flume::Receiver<CoreEvent>)> {
    connect_remote_with_auth(addr, None)
}

/// Connect a `--remote` desktop client with an optional authentication token.
pub fn connect_remote_with_auth(
    addr: &str,
    auth_token: Option<String>,
) -> CoreResult<(flume::Sender<CoreCommand>, flume::Receiver<CoreEvent>)> {
    let addr = addr.to_string();
    let (cmd_tx, cmd_rx) = flume::unbounded::<CoreCommand>();
    let (evt_tx, evt_rx) = flume::unbounded::<CoreEvent>();

    // Perform initial TCP connect synchronously so startup failures report immediately.
    let std_stream = std::net::TcpStream::connect(&addr)
        .map_err(|e| CoreError::Backend(format!("failed to connect to remote core {addr}: {e}")))?;
    let _ = std_stream.set_nodelay(true);
    let _ = std_stream.set_nonblocking(true);

    std::thread::Builder::new()
        .name("orat-remote-client".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let Ok(stream) = TcpStream::from_std(std_stream) else {
                    return;
                };
                let (mut reader, mut writer) = stream.into_split();
                if write_frame(
                    &mut writer,
                    &OratRemoteMsg::ClientHello {
                        client_name: "Retrono Desktop".into(),
                        auth_token,
                    },
                )
                .await
                .is_err()
                {
                    return;
                }

                let writer_task = tokio::spawn(async move {
                    while let Ok(cmd) = cmd_rx.recv_async().await {
                        if write_frame(&mut writer, &OratRemoteMsg::Command(cmd))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                });

                while let Ok(Some(msg)) =
                    read_frame_limited::<_, OratRemoteMsg>(&mut reader, crate::framing::MAX_FRAME_LEN)
                        .await
                {
                    if let OratRemoteMsg::Event(ev) = msg {
                        if evt_tx.send(ev).is_err() {
                            break;
                        }
                    }
                }
                writer_task.abort();
            });
        })
        .map_err(|e| CoreError::Backend(e.to_string()))?;

    Ok((cmd_tx, evt_rx))
}
