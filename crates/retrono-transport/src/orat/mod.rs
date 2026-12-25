pub mod client;
pub mod clock;
pub mod endpoint;
pub mod protocol;
pub mod remote;

pub use client::{OratOutputBackend, OratTransport};
pub use clock::{ClockSyncEstimator, DriftCompensator, monotonic_ns};
pub use endpoint::{EndpointSyncStats, OratEndpointConfig, OratEndpointServer};
pub use protocol::{
    FLAG_DSD, FLAG_PCM_I32, FLAG_RETX, ORAT_HEADER_LEN, ORAT_MAX_PAYLOAD, OratAudioPacket,
    OratControlMsg, OratRemoteMsg,
};
pub use remote::{OratRemoteServer, connect_remote};
