#[cfg(target_os = "windows")]
pub mod asio;
#[cfg(target_os = "linux")]
pub mod alsa;
#[cfg(target_os = "macos")]
pub mod coreaudio;
#[cfg(target_os = "windows")]
pub mod wasapi;
#[cfg(target_os = "windows")]
pub mod windows;

use retrono_core::{
    AudioFormat, CoreResult, DeviceInfo, OutputBackend, OutputConfig, OutputMode, SignalQuality,
    SignalStage,
};
use std::sync::{Arc, Mutex};

pub fn default_backend() -> Box<dyn OutputBackend> {
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsMultiBackend::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(coreaudio::CoreAudioBackend::new())
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(alsa::AlsaBackend::new())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Box::new(LoopbackSink::new().0)
    }
}

/// Minimal metadata describing an ALSA hardware playback PCM device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlsaHwEntry {
    pub card_index: i32,
    pub device_index: u32,
    pub card_name: String,
    pub pcm_name: String,
}

/// Converts enumerated ALSA hardware entries into `DeviceInfo` rows, always appending `default`.
pub fn build_alsa_device_list(entries: &[AlsaHwEntry]) -> Vec<DeviceInfo> {
    let mut devices = Vec::with_capacity(entries.len() + 1);
    for entry in entries {
        let id = format!("hw:{},{}", entry.card_index, entry.device_index);
        if devices.iter().any(|d: &DeviceInfo| d.id == id) {
            continue;
        }
        let card = entry.card_name.trim();
        let pcm = entry.pcm_name.trim();
        let label = if pcm.is_empty() || pcm.eq_ignore_ascii_case(card) {
            if card.is_empty() {
                format!("ALSA Hardware ({id})")
            } else {
                format!("{card} ({id})")
            }
        } else if card.is_empty() {
            format!("{pcm} ({id})")
        } else {
            format!("{card} — {pcm} ({id})")
        };
        devices.push(DeviceInfo {
            id,
            name: label,
            is_default: false,
            backend: "ALSA".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        });
    }
    devices.push(DeviceInfo {
        id: "default".into(),
        name: "ALSA Default".into(),
        is_default: true,
        backend: "ALSA".into(),
        supports_exclusive: false,
        supports_control_panel: false,
    });
    devices
}

/// Returns ordered ALSA PCM device candidates to try opening with graceful fallback.
pub fn alsa_open_candidates(
    requested: Option<&str>,
    mode: OutputMode,
    enumerated: &[DeviceInfo],
) -> Vec<String> {
    fn push_unique(out: &mut Vec<String>, candidate: String) {
        if !out.iter().any(|existing| existing == &candidate) {
            out.push(candidate);
        }
    }

    let mut out = Vec::new();
    let trimmed = requested.map(str::trim).filter(|s| !s.is_empty());
    if let Some(req) = trimmed {
        push_unique(&mut out, req.to_string());
        if let Some(rest) = req.strip_prefix("hw:") {
            push_unique(&mut out, format!("plughw:{rest}"));
        }
        if req != "default" {
            push_unique(&mut out, "default".to_string());
        }
    } else if mode == OutputMode::Exclusive {
        let first_hw = enumerated
            .iter()
            .find(|d| d.id.starts_with("hw:"))
            .map(|d| d.id.as_str())
            .unwrap_or("hw:0,0");
        push_unique(&mut out, first_hw.to_string());
        if let Some(rest) = first_hw.strip_prefix("hw:") {
            push_unique(&mut out, format!("plughw:{rest}"));
        }
        push_unique(&mut out, "default".to_string());
    } else {
        push_unique(&mut out, "default".to_string());
    }
    out
}

/// Minimal metadata describing a macOS CoreAudio output device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreAudioDeviceEntry {
    pub device_id: u32,
    pub name: String,
    pub is_default: bool,
}

/// Parses a `coreaudio:<id>` or bare numeric CoreAudio device id string.
pub fn parse_coreaudio_device_id(raw: Option<&str>) -> Option<u32> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        return None;
    }
    let id_part = trimmed.strip_prefix("coreaudio:").unwrap_or(trimmed);
    id_part.parse::<u32>().ok()
}

/// Converts enumerated CoreAudio output devices into `DeviceInfo` rows.
pub fn build_coreaudio_device_list(entries: &[CoreAudioDeviceEntry]) -> Vec<DeviceInfo> {
    let mut devices = Vec::with_capacity(entries.len().max(1));
    for entry in entries {
        let id = format!("coreaudio:{}", entry.device_id);
        if devices.iter().any(|d: &DeviceInfo| d.id == id) {
            continue;
        }
        let name = entry.name.trim();
        devices.push(DeviceInfo {
            id,
            name: if name.is_empty() {
                format!("CoreAudio Device {}", entry.device_id)
            } else {
                name.to_string()
            },
            is_default: entry.is_default,
            backend: "CoreAudio".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        });
    }
    if devices.is_empty() {
        devices.push(DeviceInfo {
            id: "default".into(),
            name: "System Default Output".into(),
            is_default: true,
            backend: "CoreAudio".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        });
    }
    devices
}

/// In-memory capture backend for bit-exact SHA-256 verification tests.
#[derive(Clone)]
pub struct LoopbackSink {
    captured: Arc<Mutex<Vec<i32>>>,
    format: Option<AudioFormat>,
}

#[derive(Clone)]
pub struct LoopbackHandle(Arc<Mutex<Vec<i32>>>);

impl LoopbackHandle {
    pub fn samples(&self) -> Vec<i32> {
        self.0.lock().unwrap().clone()
    }
}

impl LoopbackSink {
    pub fn new() -> (Self, LoopbackHandle) {
        let buf = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                captured: buf.clone(),
                format: None,
            },
            LoopbackHandle(buf),
        )
    }
}

impl OutputBackend for LoopbackSink {
    fn name(&self) -> &'static str {
        "Loopback"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            id: "loopback".into(),
            name: "Loopback Capture".into(),
            is_default: true,
            backend: "Loopback".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        }])
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        self.format = Some(format);
        let is_excl = config.mode == OutputMode::Exclusive;
        Ok(SignalStage {
            name: "Loopback Sink".into(),
            detail: format!("{} · Bit-exact capture", format.display_badge()),
            quality: if is_excl {
                SignalQuality::Lossless
            } else {
                SignalQuality::HighQuality
            },
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        self.captured.lock().unwrap().extend_from_slice(samples);
        Ok(samples.len() / channels.max(1))
    }

    fn drain(&mut self) {}

    fn close(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_alsa_device_list_formats_multi_card_and_default() {
        let entries = vec![
            AlsaHwEntry {
                card_index: 0,
                device_index: 0,
                card_name: "vc4-hdmi".into(),
                pcm_name: "MAI PCM".into(),
            },
            AlsaHwEntry {
                card_index: 1,
                device_index: 0,
                card_name: "USB Audio DAC".into(),
                pcm_name: "USB Audio DAC".into(),
            },
            AlsaHwEntry {
                card_index: 1,
                device_index: 0,
                card_name: "Duplicate".into(),
                pcm_name: "Dup".into(),
            },
        ];
        let list = build_alsa_device_list(&entries);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, "hw:0,0");
        assert_eq!(list[0].name, "vc4-hdmi — MAI PCM (hw:0,0)");
        assert!(list[0].supports_exclusive);
        assert!(!list[0].is_default);
        assert_eq!(list[1].id, "hw:1,0");
        assert_eq!(list[1].name, "USB Audio DAC (hw:1,0)");
        assert_eq!(list[2].id, "default");
        assert!(list[2].is_default);
        assert!(!list[2].supports_exclusive);

        let empty = build_alsa_device_list(&[]);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].id, "default");
        assert!(empty[0].is_default);
    }

    #[test]
    fn alsa_open_candidates_follow_fallback_order() {
        let enumerated = build_alsa_device_list(&[AlsaHwEntry {
            card_index: 1,
            device_index: 0,
            card_name: "USB DAC".into(),
            pcm_name: "USB Audio".into(),
        }]);

        assert_eq!(
            alsa_open_candidates(Some("hw:1,0"), OutputMode::Exclusive, &enumerated),
            vec!["hw:1,0", "plughw:1,0", "default"]
        );
        assert_eq!(
            alsa_open_candidates(Some("plughw:1,0"), OutputMode::Exclusive, &enumerated),
            vec!["plughw:1,0", "default"]
        );
        assert_eq!(
            alsa_open_candidates(Some("default"), OutputMode::Exclusive, &enumerated),
            vec!["default"]
        );
        assert_eq!(
            alsa_open_candidates(None, OutputMode::Exclusive, &enumerated),
            vec!["hw:1,0", "plughw:1,0", "default"]
        );
        assert_eq!(
            alsa_open_candidates(None, OutputMode::Exclusive, &[]),
            vec!["hw:0,0", "plughw:0,0", "default"]
        );
        assert_eq!(
            alsa_open_candidates(None, OutputMode::Shared, &enumerated),
            vec!["default"]
        );
    }

    #[test]
    fn parse_and_build_coreaudio_device_list() {
        assert_eq!(parse_coreaudio_device_id(Some("coreaudio:42")), Some(42));
        assert_eq!(parse_coreaudio_device_id(Some("42")), Some(42));
        assert_eq!(parse_coreaudio_device_id(Some("default")), None);
        assert_eq!(parse_coreaudio_device_id(Some("   ")), None);
        assert_eq!(parse_coreaudio_device_id(Some("bad")), None);
        assert_eq!(parse_coreaudio_device_id(None), None);

        let entries = vec![
            CoreAudioDeviceEntry {
                device_id: 10,
                name: "MacBook Pro Speakers".into(),
                is_default: true,
            },
            CoreAudioDeviceEntry {
                device_id: 24,
                name: "USB DAC".into(),
                is_default: false,
            },
            CoreAudioDeviceEntry {
                device_id: 24,
                name: "Duplicate USB DAC".into(),
                is_default: false,
            },
        ];
        let list = build_coreaudio_device_list(&entries);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "coreaudio:10");
        assert!(list[0].is_default);
        assert_eq!(list[1].id, "coreaudio:24");
        assert_eq!(list[1].name, "USB DAC");
        assert!(!list[1].is_default);

        let empty = build_coreaudio_device_list(&[]);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].id, "default");
        assert!(empty[0].is_default);
    }
}
