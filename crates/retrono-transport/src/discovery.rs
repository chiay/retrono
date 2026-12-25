use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use retrono_core::{CoreError, CoreResult, EndpointCapabilities, EndpointKind, NetworkEndpoint};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const MDNS_CORE_SERVICE: &str = "_retrono-core._tcp.local.";
pub const MDNS_ENDPOINT_SERVICE: &str = "_retrono-endpoint._tcp.local.";

pub struct MdnsHandle {
    daemon: ServiceDaemon,
    registered: Vec<String>,
}

impl MdnsHandle {
    pub fn new() -> CoreResult<Self> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| CoreError::Backend(format!("mDNS init failed: {e}")))?;
        Ok(Self {
            daemon,
            registered: Vec::new(),
        })
    }

    pub fn advertise_core(&mut self, name: &str, port: u16) {
        let host = format!("{}.local.", hostname_slug(name));
        let props = [("role", "core"), ("proto", "orat/1")];
        if let Ok(info) = ServiceInfo::new(MDNS_CORE_SERVICE, name, &host, "", port, &props[..]) {
            let info = info.enable_addr_auto();
            let fullname = info.get_fullname().to_string();
            if self.daemon.register(info).is_ok() {
                self.registered.push(fullname);
            }
        }
    }

    pub fn advertise_endpoint(
        &self,
        id: &str,
        name: &str,
        control_port: u16,
        audio_port: u16,
        clock_priority: u8,
    ) {
        let host = format!("{}.local.", hostname_slug(id));
        let audio_s = audio_port.to_string();
        let prio_s = clock_priority.to_string();
        let props = [
            ("id", id),
            ("name", name),
            ("audio_port", audio_s.as_str()),
            ("clock_priority", prio_s.as_str()),
        ];
        if let Ok(info) =
            ServiceInfo::new(MDNS_ENDPOINT_SERVICE, name, &host, "", control_port, &props[..])
        {
            let info = info.enable_addr_auto();
            let _ = self.daemon.register(info);
        }
    }

    pub fn browse_endpoints(
        &self,
        out: Arc<Mutex<HashMap<String, NetworkEndpoint>>>,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) {
        let Ok(rx) = self.daemon.browse(MDNS_ENDPOINT_SERVICE) else {
            return;
        };
        std::thread::Builder::new()
            .name("mdns-browse-ep".into())
            .spawn(move || {
                while let Ok(event) = rx.recv() {
                    match event {
                        ServiceEvent::ServiceResolved(info) => {
                            let host = info
                                .get_addresses_v4()
                                .into_iter()
                                .next()
                                .map(|ip| ip.to_string())
                                .or_else(|| {
                                    info.get_addresses()
                                        .iter()
                                        .next()
                                        .map(|a| a.to_string())
                                })
                                .unwrap_or_else(|| info.get_hostname().trim_end_matches('.').into());
                            let id = info
                                .get_property_val_str("id")
                                .map(|s| format!("orat:{s}"))
                                .unwrap_or_else(|| format!("orat:{}", info.get_fullname()));
                            let name = info
                                .get_property_val_str("name")
                                .unwrap_or_else(|| info.get_fullname())
                                .to_string();
                            let audio_port = info
                                .get_property_val_str("audio_port")
                                .and_then(|s| s.parse::<u16>().ok())
                                .unwrap_or(info.get_port() + 1);
                            let clock_priority = info
                                .get_property_val_str("clock_priority")
                                .and_then(|s| s.parse::<u8>().ok())
                                .unwrap_or(50);
                            let ep = NetworkEndpoint {
                                id: id.clone(),
                                name,
                                kind: EndpointKind::Orat,
                                host,
                                control_port: info.get_port(),
                                audio_port,
                                capabilities: EndpointCapabilities {
                                    clock_priority,
                                    supports_native_dsd: true,
                                    supports_dop: true,
                                    ..Default::default()
                                },
                                online: true,
                            };
                            out.lock().unwrap().insert(id, ep);
                            on_change();
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            let mut map = out.lock().unwrap();
                            let before = map.len();
                            map.retain(|_, v| !fullname.contains(&v.name));
                            if map.len() != before {
                                drop(map);
                                on_change();
                            }
                        }
                        _ => {}
                    }
                }
            })
            .ok();
    }

    pub fn browse_cores(
        &self,
        out: Arc<Mutex<Vec<(String, String, u16)>>>,
    ) {
        let Ok(rx) = self.daemon.browse(MDNS_CORE_SERVICE) else {
            return;
        };
        std::thread::Builder::new()
            .name("mdns-browse-core".into())
            .spawn(move || {
                while let Ok(event) = rx.recv() {
                    if let ServiceEvent::ServiceResolved(info) = event {
                        let host = info
                            .get_addresses_v4()
                            .into_iter()
                            .next()
                            .map(|ip| ip.to_string())
                            .unwrap_or_else(|| info.get_hostname().trim_end_matches('.').into());
                        let name = info.get_fullname().to_string();
                        let port = info.get_port();
                        let mut list = out.lock().unwrap();
                        if !list.iter().any(|(_, h, p)| h == &host && *p == port) {
                            list.push((name, host, port));
                        }
                    }
                }
            })
            .ok();
    }
}

impl Drop for MdnsHandle {
    fn drop(&mut self) {
        for name in self.registered.drain(..) {
            let _ = self.daemon.unregister(&name);
        }
        let _ = self.daemon.shutdown();
    }
}

fn hostname_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "retrono".into()
    } else {
        trimmed.to_string()
    }
}
