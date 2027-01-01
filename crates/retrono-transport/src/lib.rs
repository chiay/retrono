pub mod discovery;
pub mod framing;
pub mod orat;
pub mod plugins;
pub mod slimproto;
pub mod sync;

pub use discovery::{MDNS_CORE_SERVICE, MDNS_ENDPOINT_SERVICE, MdnsHandle};
pub use orat::{
    ClockSyncEstimator, DriftCompensator, EndpointSyncStats, OratAudioPacket, OratControlMsg,
    OratEndpointConfig, OratEndpointServer, OratOutputBackend, OratRemoteMsg, OratRemoteServer,
    OratTransport, connect_remote, connect_remote_with_auth, constant_time_eq, monotonic_ns,
};
pub use slimproto::{
    SLIMPROTO_DEFAULT_PORT, SLIMPROTO_HTTP_DEFAULT_PORT, SlimPlayerInfo, SlimProtoOutputBackend,
    SlimProtoServer, SlimProtoTransport,
};
pub use sync::GroupOutputBackend;

use retrono_core::{CoreResult, EndpointKind, NetworkEndpoint, OutputBackend};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

pub struct TransportManager {
    mdns: Option<MdnsHandle>,
    slimproto: Option<SlimProtoServer>,
    orat_endpoints: Arc<Mutex<HashMap<String, NetworkEndpoint>>>,
    plugin_endpoints: Arc<Mutex<HashMap<String, NetworkEndpoint>>>,
}

impl Default for TransportManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TransportManager {
    pub fn new() -> Self {
        Self {
            mdns: None,
            slimproto: None,
            orat_endpoints: Arc::new(Mutex::new(HashMap::new())),
            plugin_endpoints: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn enable_mdns(
        &mut self,
        server_name: &str,
        orat_port: u16,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> CoreResult<()> {
        let mut handle = MdnsHandle::new()?;
        if orat_port > 0 {
            handle.advertise_core(server_name, orat_port);
        }
        handle.browse_endpoints(self.orat_endpoints.clone(), on_change);
        self.mdns = Some(handle);
        Ok(())
    }

    pub fn start_slimproto(
        &mut self,
        bind_ip: IpAddr,
        control_port: u16,
        http_port: u16,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> CoreResult<(std::net::SocketAddr, std::net::SocketAddr)> {
        let srv = SlimProtoServer::start(bind_ip, control_port, http_port, on_change)?;
        let addrs = (srv.control_addr(), srv.http_addr());
        self.slimproto = Some(srv);
        Ok(addrs)
    }

    pub fn stop_slimproto(&mut self) {
        if let Some(mut s) = self.slimproto.take() {
            s.shutdown();
        }
    }

    pub fn register_endpoint(&self, ep: NetworkEndpoint) {
        match ep.kind {
            EndpointKind::Orat => {
                self.orat_endpoints.lock().unwrap().insert(ep.id.clone(), ep);
            }
            _ => {
                self.plugin_endpoints.lock().unwrap().insert(ep.id.clone(), ep);
            }
        }
    }

    pub fn discovered_endpoints(&self) -> Vec<NetworkEndpoint> {
        let mut out: Vec<NetworkEndpoint> = self
            .orat_endpoints
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect();
        if let Some(ref slim) = self.slimproto {
            out.extend(slim.endpoints());
        }
        out.extend(self.plugin_endpoints.lock().unwrap().values().cloned());
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn create_endpoint_backend(
        &self,
        endpoint_id: &str,
        group_sync: Option<(Arc<AtomicU64>, bool)>,
    ) -> Option<Box<dyn OutputBackend>> {
        if let Some(mac) = endpoint_id.strip_prefix("slim:") {
            if let Some(ref slim) = self.slimproto {
                return slim.create_backend(mac).map(|b| Box::new(b) as Box<dyn OutputBackend>);
            }
        }
        if let Some(ep) = self.orat_endpoints.lock().unwrap().get(endpoint_id).cloned() {
            let mut backend = OratOutputBackend::new(
                ep.id,
                ep.name,
                format!("{}:{}", ep.host, ep.control_port),
            )
            .with_audio_port(ep.audio_port);
            if let Some((play_at, is_slave)) = group_sync {
                backend = backend.with_group_sync(play_at, is_slave);
            }
            return Some(Box::new(backend));
        }
        #[allow(unused_variables)]
        if let Some(ep) = self.plugin_endpoints.lock().unwrap().get(endpoint_id).cloned() {
            #[cfg(feature = "airplay")]
            if ep.kind == EndpointKind::AirPlay {
                return Some(Box::new(plugins::airplay::AirPlayOutputBackend::new(
                    ep.id, ep.name,
                )));
            }
            #[cfg(feature = "chromecast")]
            if ep.kind == EndpointKind::Chromecast {
                return Some(Box::new(plugins::chromecast::ChromecastOutputBackend::new(
                    ep.id,
                    ep.name,
                    format!("http://{}:{}/stream", ep.host, ep.audio_port),
                )));
            }
            #[cfg(feature = "upnp")]
            if ep.kind == EndpointKind::Upnp {
                return Some(Box::new(plugins::upnp::UpnpOutputBackend::new(
                    ep.id,
                    ep.name,
                    format!("http://{}:{}/stream", ep.host, ep.audio_port),
                )));
            }
        }
        None
    }

    pub fn shutdown(&mut self) {
        self.stop_slimproto();
        self.mdns = None;
    }
}
