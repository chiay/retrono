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
    pending_pcm: Vec<(Vec<i32>, usize)>,
    pending_dsd: Vec<(Vec<u8>, usize)>,
    failed: Vec<bool>,
    channels: usize,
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
        let count = members.len();
        Self {
            group_name,
            members,
            pending_pcm: (0..count).map(|_| (Vec::new(), 0)).collect(),
            pending_dsd: (0..count).map(|_| (Vec::new(), 0)).collect(),
            failed: vec![false; count],
            channels: 2,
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
        self.channels = format.channels.max(1) as usize;

        let mut worst_quality = SignalQuality::Lossless;
        let mut opened = 0usize;
        let mut last_err = None;
        for (idx, (name, backend)) in self.members.iter_mut().enumerate() {
            self.pending_pcm[idx].0.clear();
            self.pending_pcm[idx].1 = 0;
            self.pending_dsd[idx].0.clear();
            self.pending_dsd[idx].1 = 0;
            self.failed[idx] = false;
            match backend.open(format, config) {
                Ok(stage) => {
                    if stage.quality > worst_quality {
                        worst_quality = stage.quality;
                    }
                    opened += 1;
                }
                Err(e) => {
                    self.failed[idx] = true;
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

    fn set_dop_mode(&mut self, is_dop: bool) {
        for (_, backend) in &mut self.members {
            backend.set_dop_mode(is_dop);
        }
    }

    fn negotiated_valid_bits(&self) -> Option<u8> {
        self.members
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.failed[*i])
            .filter_map(|(_, (_, b))| b.negotiated_valid_bits())
            .min()
    }

    fn max_sample_rate(&self) -> u32 {
        self.members
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.failed[*i])
            .map(|(_, (_, b))| b.max_sample_rate())
            .min()
            .unwrap_or(384_000)
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> CoreResult<usize> {
        let ch = channels.max(1);
        let in_frames = samples.len() / ch;
        let mut any_pending = false;
        let mut alive = 0usize;

        // First drain any per-member remainder buffers so faster zones never receive duplicate frames.
        for (idx, (_, backend)) in self.members.iter_mut().enumerate() {
            if self.failed[idx] {
                continue;
            }
            let (buf, pos) = &mut self.pending_pcm[idx];
            if *pos < buf.len() {
                match backend.write_i32(&buf[*pos..], ch) {
                    Ok(written) => {
                        *pos = (*pos + written * ch).min(buf.len());
                    }
                    Err(_) => {
                        // Detach failed zone so it cannot permanently freeze healthy siblings.
                        self.failed[idx] = true;
                        buf.clear();
                        *pos = 0;
                        continue;
                    }
                }
                if *pos < buf.len() {
                    any_pending = true;
                } else {
                    buf.clear();
                    *pos = 0;
                }
            }
            alive += 1;
        }
        if alive == 0 {
            return Err(CoreError::Backend("all zone group members failed".into()));
        }
        if any_pending || in_frames == 0 {
            return Ok(0);
        }

        // Accept the full incoming slice exactly once across all active members, stashing any partial tails.
        let mut post_alive = 0usize;
        for (idx, (_, backend)) in self.members.iter_mut().enumerate() {
            if self.failed[idx] {
                continue;
            }
            match backend.write_i32(samples, ch) {
                Ok(w) => {
                    let written = w.min(in_frames);
                    if written < in_frames {
                        let (buf, pos) = &mut self.pending_pcm[idx];
                        buf.clear();
                        buf.extend_from_slice(&samples[written * ch..in_frames * ch]);
                        *pos = 0;
                    }
                    post_alive += 1;
                }
                Err(_) => {
                    self.failed[idx] = true;
                    self.pending_pcm[idx].0.clear();
                    self.pending_pcm[idx].1 = 0;
                }
            }
        }
        if post_alive == 0 {
            return Err(CoreError::Backend("all zone group members failed".into()));
        }
        Ok(in_frames)
    }

    fn supports_native_dsd(&self) -> bool {
        let active: Vec<_> = self
            .members
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.failed[*i])
            .collect();
        !active.is_empty() && active.iter().all(|(_, (_, b))| b.supports_native_dsd())
    }

    fn write_dsd_bytes(&mut self, bytes: &[u8], channels: usize) -> CoreResult<usize> {
        let mut any_pending = false;
        let mut alive = 0usize;
        for (idx, (_, backend)) in self.members.iter_mut().enumerate() {
            if self.failed[idx] {
                continue;
            }
            let (buf, pos) = &mut self.pending_dsd[idx];
            if *pos < buf.len() {
                match backend.write_dsd_bytes(&buf[*pos..], channels) {
                    Ok(written) => {
                        *pos = (*pos + written).min(buf.len());
                    }
                    Err(_) => {
                        self.failed[idx] = true;
                        buf.clear();
                        *pos = 0;
                        continue;
                    }
                }
                if *pos < buf.len() {
                    any_pending = true;
                } else {
                    buf.clear();
                    *pos = 0;
                }
            }
            alive += 1;
        }
        if alive == 0 {
            return Err(CoreError::Backend("all zone group members failed".into()));
        }
        if any_pending || bytes.is_empty() {
            return Ok(0);
        }

        let mut post_alive = 0usize;
        for (idx, (_, backend)) in self.members.iter_mut().enumerate() {
            if self.failed[idx] {
                continue;
            }
            match backend.write_dsd_bytes(bytes, channels) {
                Ok(w) => {
                    let written = w.min(bytes.len());
                    if written < bytes.len() {
                        let (buf, pos) = &mut self.pending_dsd[idx];
                        buf.clear();
                        buf.extend_from_slice(&bytes[written..]);
                        *pos = 0;
                    }
                    post_alive += 1;
                }
                Err(_) => {
                    self.failed[idx] = true;
                    self.pending_dsd[idx].0.clear();
                    self.pending_dsd[idx].1 = 0;
                }
            }
        }
        if post_alive == 0 {
            return Err(CoreError::Backend("all zone group members failed".into()));
        }
        Ok(bytes.len())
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
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            let mut remaining = false;
            for (idx, (_, backend)) in self.members.iter_mut().enumerate() {
                let (buf, pos) = &mut self.pending_pcm[idx];
                if *pos < buf.len() {
                    if let Ok(w) = backend.write_i32(&buf[*pos..], self.channels) {
                        *pos = (*pos + w * self.channels).min(buf.len());
                    }
                    if *pos < buf.len() {
                        remaining = true;
                    } else {
                        buf.clear();
                        *pos = 0;
                    }
                }
                let (dbuf, dpos) = &mut self.pending_dsd[idx];
                if *dpos < dbuf.len() {
                    if let Ok(w) = backend.write_dsd_bytes(&dbuf[*dpos..], self.channels) {
                        *dpos = (*dpos + w).min(dbuf.len());
                    }
                    if *dpos < dbuf.len() {
                        remaining = true;
                    } else {
                        dbuf.clear();
                        *dpos = 0;
                    }
                }
            }
            if !remaining {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        for (_, backend) in &mut self.members {
            backend.drain();
        }
    }

    fn close(&mut self) {
        for (idx, (_, backend)) in self.members.iter_mut().enumerate() {
            self.pending_pcm[idx].0.clear();
            self.pending_pcm[idx].1 = 0;
            self.pending_dsd[idx].0.clear();
            self.pending_dsd[idx].1 = 0;
            backend.close();
        }
    }
}
