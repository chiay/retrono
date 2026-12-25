use crate::orat::clock::monotonic_ns;
use retrono_core::{
    AudioFormat, CoreError, CoreResult, DeviceInfo, OutputBackend, OutputConfig, SignalQuality,
    SignalStage,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub struct GroupOutputBackend {
    group_name: String,
    members: Vec<(String, Box<dyn OutputBackend>)>,
    shared_play_at_ns: Arc<AtomicU64>,
    lead_in_ns: u64,
    has_slave: bool,
}

impl GroupOutputBackend {
    pub fn new(
        group_name: String,
        members: Vec<(String, Box<dyn OutputBackend>)>,
        shared_play_at_ns: Arc<AtomicU64>,
        has_slave: bool,
    ) -> Self {
        Self {
            group_name,
            members,
            shared_play_at_ns,
            lead_in_ns: 120_000_000,
            has_slave,
        }
    }

    pub fn with_lead_in_ms(mut self, ms: u64) -> Self {
        self.lead_in_ns = ms * 1_000_000;
        self
    }

    pub fn member_count(&self) -> usize {
        self.members.len()
    }
}

impl OutputBackend for GroupOutputBackend {
    fn name(&self) -> &'static str {
        "Multi-Room Group"
    }

    fn list_devices(&self) -> CoreResult<Vec<DeviceInfo>> {
        let mut out = Vec::new();
        for (_, backend) in &self.members {
            if let Ok(devs) = backend.list_devices() {
                out.extend(devs);
            }
        }
        Ok(out)
    }

    fn open(&mut self, format: AudioFormat, config: &OutputConfig) -> CoreResult<SignalStage> {
        if self.members.is_empty() {
            return Err(CoreError::Backend("zone group has no members".into()));
        }
        let target_ns = monotonic_ns().saturating_add(self.lead_in_ns);
        self.shared_play_at_ns.store(target_ns, Ordering::Release);

        let mut worst_quality = SignalQuality::Lossless;
        let mut opened = 0usize;
        let mut last_err = None;
        for (name, backend) in &mut self.members {
            match backend.open(format, config) {
                Ok(stage) => {
                    if stage.quality > worst_quality {
                        worst_quality = stage.quality;
                    }
                    opened += 1;
                }
                Err(e) => {
                    last_err = Some(format!("{name}: {e}"));
                }
            }
        }
        if opened == 0 {
            return Err(CoreError::Backend(format!(
                "failed to open any zone group member ({})",
                last_err.unwrap_or_default()
            )));
        }
        if self.has_slave && worst_quality == SignalQuality::Lossless {
            worst_quality = SignalQuality::Enhanced;
        }
        Ok(SignalStage {
            name: self.group_name.clone(),
            detail: format!("Synced group · {opened} zones · {}", format.display_badge()),
            quality: worst_quality,
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        let mut min_written = samples.len() / channels.max(1);
        for (_, backend) in &mut self.members {
            if let Ok(n) = backend.write_i32(samples, channels) {
                min_written = min_written.min(n);
            }
        }
        Ok(min_written)
    }

    fn supports_native_dsd(&self) -> bool {
        self.members.iter().all(|(_, b)| b.supports_native_dsd())
    }

    fn write_dsd_bytes(&mut self, bytes: &[u8], channels: usize) -> CoreResult<usize> {
        let mut min_written = bytes.len();
        for (_, backend) in &mut self.members {
            if let Ok(n) = backend.write_dsd_bytes(bytes, channels) {
                min_written = min_written.min(n);
            }
        }
        Ok(min_written)
    }

    fn pause(&mut self) {
        for (_, backend) in &mut self.members {
            backend.pause();
        }
    }

    fn resume(&mut self) {
        for (_, backend) in &mut self.members {
            backend.resume();
        }
    }

    fn drain(&mut self) {
        for (_, backend) in &mut self.members {
            backend.drain();
        }
    }

    fn close(&mut self) {
        for (_, backend) in &mut self.members {
            backend.close();
        }
    }
}
