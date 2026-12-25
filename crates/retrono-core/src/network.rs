use crate::audio::OutputConfig;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum EndpointKind {
    #[default]
    Local,
    Orat,
    SlimProto,
    AirPlay,
    Chromecast,
    Upnp,
}

impl EndpointKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::Orat => "ORAT",
            Self::SlimProto => "SlimProto",
            Self::AirPlay => "AirPlay 2",
            Self::Chromecast => "Chromecast",
            Self::Upnp => "UPnP/DLNA",
        }
    }

    pub fn is_network(self) -> bool {
        !matches!(self, Self::Local)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointCapabilities {
    pub max_sample_rate: u32,
    pub max_bit_depth: u8,
    pub supports_native_dsd: bool,
    pub supports_dop: bool,
    pub supports_hardware_volume: bool,
    pub hardware_delay_ms: u32,
    pub clock_priority: u8,
}

impl Default for EndpointCapabilities {
    fn default() -> Self {
        Self {
            max_sample_rate: 384_000,
            max_bit_depth: 32,
            supports_native_dsd: false,
            supports_dop: true,
            supports_hardware_volume: false,
            hardware_delay_ms: 0,
            clock_priority: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkEndpoint {
    pub id: String,
    pub name: String,
    pub kind: EndpointKind,
    pub host: String,
    pub control_port: u16,
    pub audio_port: u16,
    pub capabilities: EndpointCapabilities,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneSummary {
    pub id: String,
    pub name: String,
    pub backend: String,
    pub kind: EndpointKind,
    pub playing: bool,
    pub current_title: Option<String>,
    pub volume: f32,
    pub muted: bool,
    pub group_id: Option<String>,
    pub is_group_master: bool,
    pub clock_priority: u8,
    pub sync_drift_us: Option<i64>,
    pub output_config: OutputConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ZonesSnapshot {
    pub active_zone_id: String,
    pub zones: Vec<ZoneSummary>,
    pub discovered_endpoints: Vec<NetworkEndpoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSettings {
    pub server_name: String,
    pub orat_port: u16,
    pub slimproto_enabled: bool,
    pub slimproto_port: u16,
    pub ws_rpc_enabled: bool,
    pub ws_rpc_port: u16,
    pub mdns_enabled: bool,
    pub remote_core_addr: Option<String>,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            server_name: "Retrono Core".into(),
            orat_port: 9400,
            slimproto_enabled: true,
            slimproto_port: 3483,
            ws_rpc_enabled: true,
            ws_rpc_port: 9402,
            mdns_enabled: true,
            remote_core_addr: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerStatus {
    pub mode: String,
    pub orat_listening: Option<String>,
    pub slimproto_listening: Option<String>,
    pub ws_rpc_listening: Option<String>,
    pub connected_clients: usize,
    #[serde(default)]
    pub data_dir: String,
    #[serde(default)]
    pub is_portable: bool,
}

impl Default for ServerStatus {
    fn default() -> Self {
        Self {
            mode: "Embedded".into(),
            orat_listening: None,
            slimproto_listening: None,
            ws_rpc_listening: None,
            connected_clients: 0,
            data_dir: String::new(),
            is_portable: false,
        }
    }
}
