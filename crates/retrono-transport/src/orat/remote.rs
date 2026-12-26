use crate::framing::{read_frame, write_frame};
use crate::orat::protocol::OratRemoteMsg;
use retrono_core::{CoreCommand, CoreError, CoreEvent, CoreResult};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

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
        let std_listener = std::net::TcpListener::bind(bind_addr)?;
        std_listener.set_nonblocking(true)?;
        let addr = std_listener.local_addr()?;
        let listener = TcpListener::from_std(std_listener)?;

        let connected = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let conn_c = connected.clone();
        let stop_c = shutdown.clone();

        let task = tokio::spawn(async move {
            loop {
                if stop_c.load(Ordering::Acquire) {
                    break;
                }
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let c_tx = cmd_tx.clone();
                        let e_rx = evt_tx.subscribe();
                        let init = (initial_events)();
                        let resync_fn = resync_events.clone();
                        let cnt = conn_c.clone();
                        cnt.fetch_add(1, Ordering::Relaxed);
                        tokio::spawn(async move {
                            let _ = handle_remote_client(stream, c_tx, e_rx, init, resync_fn).await;
                            cnt.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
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
    mut evt_rx: broadcast::Receiver<CoreEvent>,
    initial_events: Vec<CoreEvent>,
    resync_events: Arc<dyn Fn() -> Vec<CoreEvent> + Send + Sync>,
) -> CoreResult<()> {
    let _ = stream.set_nodelay(true);
    let (mut reader, mut writer) = stream.into_split();

    for ev in initial_events {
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

    while let Ok(Some(msg)) = read_frame::<_, OratRemoteMsg>(&mut reader).await {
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
                let _ = write_frame(
                    &mut writer,
                    &OratRemoteMsg::ClientHello {
                        client_name: "Retrono Desktop".into(),
                    },
                )
                .await;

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

                while let Ok(Some(msg)) = read_frame::<_, OratRemoteMsg>(&mut reader).await {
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
