use retrono_core::{
    AudioFormat, CoreResult, DeviceInfo, NetworkTransport, OutputBackend, OutputConfig,
    SignalQuality, SignalStage,
};

pub struct ChromecastTransport;

impl NetworkTransport for ChromecastTransport {
    fn protocol(&self) -> &'static str {
        "Chromecast"
    }
}

pub fn build_cast_load_json(stream_url: &str, content_type: &str, request_id: u32) -> String {
    format!(
        r#"{{"type":"LOAD","requestId":{request_id},"autoplay":true,"media":{{"contentId":"{stream_url}","streamType":"LIVE","contentType":"{content_type}"}}}}"#
    )
}

pub struct ChromecastOutputBackend {
    id: String,
    name: String,
    stream_url: String,
}

impl ChromecastOutputBackend {
    pub fn new(id: String, name: String, stream_url: String) -> Self {
        Self {
            id,
            name,
            stream_url,
        }
    }
}

impl OutputBackend for ChromecastOutputBackend {
    fn name(&self) -> &'static str {
        "Chromecast"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            is_default: false,
            backend: "Chromecast".into(),
            supports_exclusive: false,
            supports_control_panel: false,
        }])
    }

    fn open(&mut self, format: AudioFormat, _config: &OutputConfig) -> CoreResult<SignalStage> {
        let _ = build_cast_load_json(&self.stream_url, "audio/flac", 1);
        Ok(SignalStage {
            name: self.name.clone(),
            detail: format!("Chromecast · {}", format.display_badge()),
            quality: SignalQuality::HighQuality,
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        Ok(samples.len() / channels.max(1))
    }

    fn drain(&mut self) {}
    fn close(&mut self) {}
}
