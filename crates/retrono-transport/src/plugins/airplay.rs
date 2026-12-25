use retrono_core::{
    AudioFormat, CoreResult, DeviceInfo, NetworkTransport, OutputBackend, OutputConfig,
    SignalQuality, SignalStage,
};

pub struct AirPlayTransport;

impl NetworkTransport for AirPlayTransport {
    fn protocol(&self) -> &'static str {
        "AirPlay 2"
    }
}

pub fn build_rtsp_request(method: &str, uri: &str, cseq: u32, body: Option<&str>) -> String {
    let body_str = body.unwrap_or("");
    let content_hdr = if body_str.is_empty() {
        String::new()
    } else {
        format!(
            "Content-Type: application/sdp\r\nContent-Length: {}\r\n",
            body_str.len()
        )
    };
    format!(
        "{method} {uri} RTSP/1.0\r\nCSeq: {cseq}\r\nUser-Agent: Retrono/0.1\r\n{content_hdr}\r\n{body_str}"
    )
}

pub fn pack_rtp_audio_packet(seq: u16, timestamp: u32, ssrc: u32, pcm_payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + pcm_payload.len());
    out.push(0x80); // RTP v2
    out.push(0x60); // dynamic payload type 96
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&timestamp.to_be_bytes());
    out.extend_from_slice(&ssrc.to_be_bytes());
    out.extend_from_slice(pcm_payload);
    out
}

pub struct AirPlayOutputBackend {
    id: String,
    name: String,
    seq: u16,
    timestamp: u32,
}

impl AirPlayOutputBackend {
    pub fn new(id: String, name: String) -> Self {
        Self {
            id,
            name,
            seq: 0,
            timestamp: 0,
        }
    }
}

impl OutputBackend for AirPlayOutputBackend {
    fn name(&self) -> &'static str {
        "AirPlay 2"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            is_default: false,
            backend: "AirPlay 2".into(),
            supports_exclusive: false,
            supports_control_panel: false,
        }])
    }

    fn open(&mut self, format: AudioFormat, _config: &OutputConfig) -> CoreResult<SignalStage> {
        let _ = build_rtsp_request("OPTIONS", "*", 1, None);
        Ok(SignalStage {
            name: self.name.clone(),
            detail: format!("AirPlay 2 (RAOP) · {}", format.display_badge()),
            quality: SignalQuality::HighQuality,
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        let frames = samples.len() / channels.max(1);
        let mut payload = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            payload.extend_from_slice(&((s >> 16) as i16).to_be_bytes());
        }
        let _pkt = pack_rtp_audio_packet(self.seq, self.timestamp, 0x5245_5452, &payload);
        self.seq = self.seq.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(frames as u32);
        Ok(frames)
    }

    fn drain(&mut self) {}
    fn close(&mut self) {}
}
