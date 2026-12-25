use retrono_core::{
    AudioFormat, CoreResult, DeviceInfo, NetworkTransport, OutputBackend, OutputConfig,
    SignalQuality, SignalStage,
};

pub struct UpnpTransport;

impl NetworkTransport for UpnpTransport {
    fn protocol(&self) -> &'static str {
        "UPnP/DLNA"
    }
}

pub fn build_ssdp_msearch() -> &'static str {
    "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n"
}

pub fn build_soap_set_uri(stream_url: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:SetAVTransportURI xmlns:u="urn:schemas-upnp-org:service:AVTransport:1"><InstanceID>0</InstanceID><CurrentURI>{stream_url}</CurrentURI><CurrentURIMetaData></CurrentURIMetaData></u:SetAVTransportURI></s:Body></s:Envelope>"#
    )
}

pub struct UpnpOutputBackend {
    id: String,
    name: String,
    stream_url: String,
}

impl UpnpOutputBackend {
    pub fn new(id: String, name: String, stream_url: String) -> Self {
        Self {
            id,
            name,
            stream_url,
        }
    }
}

impl OutputBackend for UpnpOutputBackend {
    fn name(&self) -> &'static str {
        "UPnP/DLNA"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            is_default: false,
            backend: "UPnP/DLNA".into(),
            supports_exclusive: false,
            supports_control_panel: false,
        }])
    }

    fn open(&mut self, format: AudioFormat, _config: &OutputConfig) -> CoreResult<SignalStage> {
        let _ = build_soap_set_uri(&self.stream_url);
        Ok(SignalStage {
            name: self.name.clone(),
            detail: format!("UPnP/OpenHome · {}", format.display_badge()),
            quality: SignalQuality::Lossless,
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        Ok(samples.len() / channels.max(1))
    }

    fn drain(&mut self) {}
    fn close(&mut self) {}
}
