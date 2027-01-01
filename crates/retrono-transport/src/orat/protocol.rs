use retrono_core::{
    AudioFormat, CoreCommand, CoreEvent, DeviceInfo, EndpointCapabilities, OutputMode, SignalStage,
};
use serde::{Deserialize, Serialize};

pub const ORAT_MAGIC: [u8; 2] = *b"OR";
pub const ORAT_HEADER_LEN: usize = 24;
pub const ORAT_MAX_PAYLOAD: usize = 1200;

pub const FLAG_DSD: u8 = 0x01;
pub const FLAG_PCM_I32: u8 = 0x02;
pub const FLAG_RETX: u8 = 0x04;
pub const FLAG_DOP: u8 = 0x08;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OratControlMsg {
    Hello {
        client_name: String,
        #[serde(default)]
        auth_token: Option<String>,
    },
    HelloAck {
        endpoint_id: String,
        endpoint_name: String,
        audio_port: u16,
        capabilities: EndpointCapabilities,
        devices: Vec<DeviceInfo>,
        active_device_id: Option<String>,
    },
    OpenStream {
        stream_id: u32,
        format: AudioFormat,
        is_dsd: bool,
        #[serde(default)]
        is_dop: bool,
        play_at_ns: Option<u64>,
        is_group_slave: bool,
        jitter_target_ms: u32,
        device_id: Option<String>,
        mode: OutputMode,
    },
    StreamOpened {
        stream_id: u32,
        audio_port: u16,
        output_stage: Option<SignalStage>,
    },
    StreamError {
        stream_id: u32,
        message: String,
    },
    Pause {
        stream_id: u32,
    },
    Resume {
        stream_id: u32,
    },
    Drain {
        stream_id: u32,
        final_seq: u32,
    },
    DrainComplete {
        stream_id: u32,
    },
    CloseStream {
        stream_id: u32,
    },
    SetVolume {
        volume: f32,
        muted: bool,
    },
    ClockPing {
        seq: u32,
        t1_ns: u64,
    },
    ClockPong {
        seq: u32,
        t1_ns: u64,
        t2_ns: u64,
        t3_ns: u64,
    },
    BufferFeedback {
        stream_id: u32,
        buffered_frames: u64,
        consumed_frames: u64,
        target_frames: u64,
    },
    Nack {
        stream_id: u32,
        missing_seqs: Vec<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OratRemoteMsg {
    ClientHello {
        client_name: String,
        #[serde(default)]
        auth_token: Option<String>,
    },
    Command(CoreCommand),
    Event(CoreEvent),
}

/// Constant-time byte-slice comparison for authentication tokens.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= (x ^ y) as usize;
    }
    diff == 0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OratAudioPacket {
    pub flags: u8,
    pub channels: u8,
    pub stream_id: u32,
    pub seq: u32,
    pub frame_offset: u64,
    pub payload: Vec<u8>,
}

impl OratAudioPacket {
    pub fn is_dsd(&self) -> bool {
        (self.flags & FLAG_DSD) != 0
    }

    pub fn is_pcm_i32(&self) -> bool {
        (self.flags & FLAG_PCM_I32) != 0
    }

    pub fn is_dop(&self) -> bool {
        (self.flags & FLAG_DOP) != 0
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.clear();
        let len = self.payload.len().min(u16::MAX as usize);
        out.reserve(ORAT_HEADER_LEN + len);
        out.extend_from_slice(&ORAT_MAGIC);
        out.push(self.flags);
        out.push(self.channels);
        out.extend_from_slice(&self.stream_id.to_be_bytes());
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&self.frame_offset.to_be_bytes());
        out.extend_from_slice(&(len as u16).to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&self.payload[..len]);
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < ORAT_HEADER_LEN || data[0..2] != ORAT_MAGIC {
            return None;
        }
        let flags = data[2];
        let channels = data[3];
        let stream_id = u32::from_be_bytes(data[4..8].try_into().ok()?);
        let seq = u32::from_be_bytes(data[8..12].try_into().ok()?);
        let frame_offset = u64::from_be_bytes(data[12..20].try_into().ok()?);
        let payload_len = u16::from_be_bytes(data[20..22].try_into().ok()?) as usize;
        if data.len() < ORAT_HEADER_LEN + payload_len {
            return None;
        }
        Some(Self {
            flags,
            channels,
            stream_id,
            seq,
            frame_offset,
            payload: data[ORAT_HEADER_LEN..ORAT_HEADER_LEN + payload_len].to_vec(),
        })
    }
}
