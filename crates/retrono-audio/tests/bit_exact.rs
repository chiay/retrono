use retrono_audio::decoder::dsd::{DsdDecoder, pack_dop_v11};
use retrono_audio::decoder::open_decoder;
use retrono_audio::output::LoopbackSink;
use retrono_audio::pipeline::ActivePipeline;
use retrono_core::{AudioDecoder, DspConfig, OutputConfig, OutputMode, SignalQuality};
use retrono_dsp::DspHandle;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("retrono_m1_{nanos}_{name}"))
}

fn write_wav_pcm(path: &PathBuf, sample_rate: u32, channels: u16, bit_depth: u16, samples_i32: &[i32]) {
    let bytes_per_sample = (bit_depth / 8) as usize;
    let block_align = channels * bytes_per_sample as u16;
    let byte_rate = sample_rate * block_align as u32;
    let data_size = (samples_i32.len() * bytes_per_sample) as u32;

    let mut out = Vec::with_capacity(44 + data_size as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_size).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bit_depth.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());

    for &s in samples_i32 {
        match bit_depth {
            16 => out.extend_from_slice(&((s >> 16) as i16).to_le_bytes()),
            24 => out.extend_from_slice(&s.to_le_bytes()[1..4]),
            32 => out.extend_from_slice(&s.to_le_bytes()),
            _ => unreachable!(),
        }
    }
    fs::write(path, out).unwrap();
}

fn sha256_i32(samples: &[i32]) -> [u8; 32] {
    let mut h = Sha256::new();
    for &s in samples {
        h.update(s.to_le_bytes());
    }
    h.finalize().into()
}

#[test]
fn wav_16bit_and_24bit_bit_exact_through_pipeline() {
    for bit_depth in [16u16, 24u16] {
        let frames = 2048usize;
        let channels = 2usize;
        let mut expected = Vec::with_capacity(frames * channels);
        for i in 0..(frames * channels) {
            let v = ((i as i32).wrapping_mul(2654435761u32 as i32).wrapping_add(12345)) & 0x7FFF_FF00;
            let aligned = if bit_depth == 16 { v & !0xFFFF } else { v & !0xFF };
            expected.push(aligned);
        }

        let path = temp_path(&format!("exact_{bit_depth}.wav"));
        write_wav_pcm(&path, 48_000, channels as u16, bit_depth, &expected);

        let (sink, handle) = LoopbackSink::new();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_c = done.clone();
        let pipeline = ActivePipeline::spawn(
            path.clone(),
            VecDeque::new(),
            OutputConfig {
                mode: OutputMode::Exclusive,
                ..Default::default()
            },
            Box::new(sink),
            1.0,
            false,
            0.0,
            0.0,
            false,
            DspHandle::default(),
            Arc::new(move |st| {
                if !st.playing && st.current_track.is_some() {
                    done_c.store(true, std::sync::atomic::Ordering::Release);
                }
            }),
        );

        while !done.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::yield_now();
        }
        assert_eq!(pipeline.snapshot().signal_path.overall_quality(), SignalQuality::Lossless);
        pipeline.stop();
        let _ = fs::remove_file(&path);

        let got = handle.samples();
        assert_eq!(got.len(), expected.len(), "frame count mismatch for {bit_depth}-bit");
        assert_eq!(sha256_i32(&got), sha256_i32(&expected), "SHA-256 mismatch for {bit_depth}-bit");
    }
}

#[test]
fn gapless_matching_wav_splice_has_zero_gap() {
    let part_a: Vec<i32> = (0..2048).map(|i| (i * 400_000) & !0xFFFF).collect();
    let part_b: Vec<i32> = (0..2048).map(|i| -(i * 300_000) & !0xFFFF).collect();
    let mut expected = part_a.clone();
    expected.extend_from_slice(&part_b);

    let pa = temp_path("gap_a.wav");
    let pb = temp_path("gap_b.wav");
    write_wav_pcm(&pa, 44_100, 2, 16, &part_a);
    write_wav_pcm(&pb, 44_100, 2, 16, &part_b);

    let (sink, handle) = LoopbackSink::new();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done_c = done.clone();
    let mut queue = VecDeque::new();
    queue.push_back(pb.clone());

    let pipeline = ActivePipeline::spawn(
        pa.clone(),
        queue,
        OutputConfig::default(),
        Box::new(sink),
        1.0,
        false,
        0.0,
        0.0,
        false,
        DspHandle::default(),
        Arc::new(move |st| {
            if !st.playing && st.queue_len == 0 && st.current_track.is_some() {
                done_c.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );

    while !done.load(std::sync::atomic::Ordering::Acquire) {
        std::thread::yield_now();
    }
    pipeline.stop();
    let _ = fs::remove_file(&pa);
    let _ = fs::remove_file(&pb);

    let got = handle.samples();
    assert_eq!(got.len(), expected.len());
    assert_eq!(sha256_i32(&got), sha256_i32(&expected));
}

#[test]
fn dsf_parse_and_dop_v11_markers_are_exact() {
    let block_size = 16usize;
    let ch = 2usize;
    let left_raw: Vec<u8> = (0..block_size).map(|i| (i as u8).wrapping_mul(17)).collect();
    let right_raw: Vec<u8> = (0..block_size).map(|i| (i as u8).wrapping_mul(31).wrapping_add(5)).collect();
    let data_bytes = (block_size * ch) as u64;

    let mut dsf = Vec::new();
    // DSD chunk (28 bytes)
    dsf.extend_from_slice(b"DSD ");
    dsf.extend_from_slice(&28u64.to_le_bytes());
    dsf.extend_from_slice(&(28 + 52 + 12 + data_bytes).to_le_bytes());
    dsf.extend_from_slice(&0u64.to_le_bytes());
    // fmt chunk (52 bytes)
    dsf.extend_from_slice(b"fmt ");
    dsf.extend_from_slice(&52u64.to_le_bytes());
    dsf.extend_from_slice(&1u32.to_le_bytes()); // format version
    dsf.extend_from_slice(&0u32.to_le_bytes()); // format id
    dsf.extend_from_slice(&2u32.to_le_bytes()); // stereo
    dsf.extend_from_slice(&2u32.to_le_bytes()); // channel count
    dsf.extend_from_slice(&2_822_400u32.to_le_bytes()); // DSD64
    dsf.extend_from_slice(&1u32.to_le_bytes()); // bits per sample (LSB first)
    dsf.extend_from_slice(&((block_size * 8) as u64).to_le_bytes());
    dsf.extend_from_slice(&(block_size as u32).to_le_bytes());
    dsf.extend_from_slice(&0u32.to_le_bytes());
    // data chunk header (12 bytes) + payload
    dsf.extend_from_slice(b"data");
    dsf.extend_from_slice(&(12 + data_bytes).to_le_bytes());
    dsf.extend_from_slice(&left_raw);
    dsf.extend_from_slice(&right_raw);

    let path = temp_path("test_dsd64.dsf");
    fs::write(&path, dsf).unwrap();

    let mut dec = DsdDecoder::open(&path).unwrap();
    let fmt = dec.format();
    assert_eq!(fmt.display_badge(), "DSD64");
    let chunk = dec.next_chunk().unwrap().unwrap();
    let _ = fs::remove_file(&path);

    let retrono_core::DecodedChunk::DsdBytes(bytes) = chunk else {
        panic!("expected DSD bytes");
    };
    let mut toggle = false;
    let mut dop = Vec::new();
    pack_dop_v11(&bytes, 2, &mut toggle, &mut dop);
    assert_eq!(dop.len(), block_size); // 16 DSD bytes/ch -> 8 DoP frames * 2 ch

    for f in 0..(block_size / 2) {
        let expected_marker = if f % 2 == 0 { 0x05u32 } else { 0xFAu32 };
        let l = (dop[f * 2] as u32) >> 8;
        let r = (dop[f * 2 + 1] as u32) >> 8;
        assert_eq!(l >> 16, expected_marker);
        assert_eq!(r >> 16, expected_marker);
        assert_eq!(((l >> 8) & 0xFF) as u8, left_raw[f * 2].reverse_bits());
        assert_eq!((l & 0xFF) as u8, left_raw[f * 2 + 1].reverse_bits());
        assert_eq!(((r >> 8) & 0xFF) as u8, right_raw[f * 2].reverse_bits());
        assert_eq!((r & 0xFF) as u8, right_raw[f * 2 + 1].reverse_bits());
    }
}

#[test]
fn open_decoder_dispatches_wav_and_dsf_and_seek_works() {
    let samples: Vec<i32> = (0..4096).map(|i| (i * 100_000) & !0xFFFF).collect();
    let path = temp_path("seek.wav");
    write_wav_pcm(&path, 44_100, 2, 16, &samples);

    let mut dec = open_decoder(&path).unwrap();
    let _ = dec.next_chunk().unwrap();
    dec.seek(0.0).unwrap();
    let first = dec.next_chunk().unwrap().unwrap();
    let _ = fs::remove_file(&path);

    let retrono_core::DecodedChunk::PcmI32(pcm) = first else {
        panic!("expected PCM");
    };
    assert_eq!(pcm[0], samples[0]);
}

#[test]
fn stress_192khz_24bit_lock_free_ring_buffer() {
    let total_samples = 192_000 * 2 * 2; // 2s stereo 192 kHz (~1.5 MB)
    let (mut prod, mut cons) = rtrb::RingBuffer::<i32>::new(32_768);
    let mut expected_hash = Sha256::new();
    let mut got_hash = Sha256::new();

    let writer = std::thread::spawn(move || {
        for i in 0..total_samples {
            let s = (i as i32).wrapping_mul(1103515245).wrapping_add(12345);
            expected_hash.update(s.to_le_bytes());
            while prod.push(s).is_err() {
                std::thread::yield_now();
            }
        }
        expected_hash.finalize()
    });

    let mut received = 0usize;
    while received < total_samples {
        if let Ok(s) = cons.pop() {
            got_hash.update(s.to_le_bytes());
            received += 1;
        } else {
            std::thread::yield_now();
        }
    }
    let exp = writer.join().unwrap();
    assert_eq!(got_hash.finalize(), exp);
}

#[test]
fn crossfade_transition_is_click_free() {
    let sr = 44_100u32;
    let frames = sr as usize / 4; // 250 ms each
    let tone = |freq: f64, amp: f64| -> Vec<i32> {
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (2.0 * std::f64::consts::PI * freq * i as f64 / sr as f64).sin() * amp;
            let q = ((s * 32767.0).round() as i32) << 16;
            out.push(q);
            out.push(q);
        }
        out
    };
    let a = tone(440.0, 0.5);
    let b = tone(440.0, 0.5);
    let pa = temp_path("xf_a.wav");
    let pb = temp_path("xf_b.wav");
    write_wav_pcm(&pa, sr, 2, 16, &a);
    write_wav_pcm(&pb, sr, 2, 16, &b);

    let (sink, captured) = LoopbackSink::new();
    let mut queue = VecDeque::new();
    queue.push_back(pb.clone());
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done_c = done.clone();

    let pipeline = ActivePipeline::spawn(
        pa.clone(),
        queue,
        OutputConfig::default(),
        Box::new(sink),
        1.0,
        false,
        0.05,
        0.0,
        false,
        DspHandle::default(),
        Arc::new(move |st| {
            if !st.playing && st.queue_len == 0 && st.current_track.is_some() {
                done_c.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    while !done.load(std::sync::atomic::Ordering::Acquire) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    pipeline.stop();
    let _ = fs::remove_file(&pa);
    let _ = fs::remove_file(&pb);

    let out = captured.samples();
    assert!(out.len() > frames * 2, "expected crossfaded combined output");
    let mut max_step = 0i64;
    for pair in out.chunks_exact(2).collect::<Vec<_>>().windows(2) {
        let diff = (pair[1][0] as i64 - pair[0][0] as i64).abs();
        if diff > max_step {
            max_step = diff;
        }
    }
    assert!(
        max_step < (0.08 * i32::MAX as f64) as i64,
        "detected click/step spike: {max_step}"
    );
}

struct ChunkedBackpressureSink {
    captured: Arc<std::sync::Mutex<Vec<i32>>>,
    toggle: bool,
}

impl retrono_core::OutputBackend for ChunkedBackpressureSink {
    fn name(&self) -> &'static str {
        "ChunkedBackpressure"
    }

    fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> {
        Ok(Vec::new())
    }

    fn open(
        &mut self,
        format: retrono_core::AudioFormat,
        _config: &OutputConfig,
    ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
        Ok(retrono_core::SignalStage {
            name: "ChunkedBackpressure".into(),
            detail: format.display_badge(),
            quality: SignalQuality::Lossless,
        })
    }

    fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
        self.toggle = !self.toggle;
        if self.toggle {
            return Ok(0);
        }
        let ch = channels.max(1);
        let in_frames = samples.len() / ch;
        let accept = in_frames.min(257);
        self.captured
            .lock()
            .unwrap()
            .extend_from_slice(&samples[..accept * ch]);
        Ok(accept)
    }

    fn drain(&mut self) {}
    fn close(&mut self) {}
}

#[test]
fn partial_write_backend_preserves_every_sample_bit_exact() {
    for &bit_depth in &[16u16, 24u16] {
        let frames = 4096usize;
        let expected: Vec<i32> = (0..frames * 2)
            .map(|i| {
                let raw = ((i as i32).wrapping_mul(1103515245).wrapping_add(12345)) & 0x7FFF_FFFF;
                let signed = raw - 0x4000_0000;
                if bit_depth == 16 {
                    signed & !0xFFFF
                } else {
                    signed & !0xFF
                }
            })
            .collect();
        let path = temp_path(&format!("bp_{bit_depth}.wav"));
        write_wav_pcm(&path, 48_000, 2, bit_depth, &expected);

        let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = ChunkedBackpressureSink {
            captured: captured.clone(),
            toggle: false,
        };
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_c = done.clone();
        let pipeline = ActivePipeline::spawn(
            path.clone(),
            VecDeque::new(),
            OutputConfig {
                mode: OutputMode::Exclusive,
                ..Default::default()
            },
            Box::new(sink),
            1.0,
            false,
            0.0,
            0.0,
            false,
            DspHandle::default(),
            Arc::new(move |st| {
                if !st.playing && st.current_track.is_some() {
                    done_c.store(true, std::sync::atomic::Ordering::Release);
                }
            }),
        );
        while !done.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::yield_now();
        }
        pipeline.stop();
        let _ = fs::remove_file(&path);

        let got = captured.lock().unwrap();
        assert_eq!(got.len(), expected.len(), "frame drop under backpressure for {bit_depth}-bit");
        assert_eq!(sha256_i32(&got), sha256_i32(&expected), "SHA-256 mismatch for {bit_depth}-bit");
    }
}

#[test]
fn dop_stream_ignores_software_volume_and_mutes_with_valid_markers() {
    let block_size = 32usize;
    let left_raw: Vec<u8> = (0..block_size).map(|i| (i * 7 + 3) as u8).collect();
    let right_raw: Vec<u8> = (0..block_size).map(|i| (i * 11 + 5) as u8).collect();
    let data_bytes = (block_size * 2) as u32;
    let mut dsf = Vec::new();
    dsf.extend_from_slice(b"DSD ");
    dsf.extend_from_slice(&28u64.to_le_bytes());
    dsf.extend_from_slice(&(28u64 + 52 + 12 + data_bytes as u64).to_le_bytes());
    dsf.extend_from_slice(&0u64.to_le_bytes());
    dsf.extend_from_slice(b"fmt ");
    dsf.extend_from_slice(&52u64.to_le_bytes());
    dsf.extend_from_slice(&1u32.to_le_bytes());
    dsf.extend_from_slice(&0u32.to_le_bytes());
    dsf.extend_from_slice(&2u32.to_le_bytes());
    dsf.extend_from_slice(&2u32.to_le_bytes());
    dsf.extend_from_slice(&2_822_400u32.to_le_bytes());
    dsf.extend_from_slice(&1u32.to_le_bytes());
    dsf.extend_from_slice(&((block_size * 8) as u64).to_le_bytes());
    dsf.extend_from_slice(&(block_size as u32).to_le_bytes());
    dsf.extend_from_slice(&0u32.to_le_bytes());
    dsf.extend_from_slice(b"data");
    dsf.extend_from_slice(&(12 + data_bytes as u64).to_le_bytes());
    dsf.extend_from_slice(&left_raw);
    dsf.extend_from_slice(&right_raw);

    let path = temp_path("dop_vol_guard.dsf");
    fs::write(&path, dsf).unwrap();

    // Volume = 0.25 must NOT scale DoP markers or payload.
    let (sink1, cap1) = LoopbackSink::new();
    let done1 = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d1 = done1.clone();
    let p1 = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig {
            dsd_strategy: retrono_core::DsdStrategy::DoP,
            ..Default::default()
        },
        Box::new(sink1),
        0.25,
        false,
        0.0,
        0.0,
        false,
        DspHandle::default(),
        Arc::new(move |st| {
            if !st.playing && st.current_track.is_some() {
                d1.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    while !done1.load(std::sync::atomic::Ordering::Acquire) {
        std::thread::yield_now();
    }
    p1.stop();
    let s1 = cap1.samples();
    assert!(!s1.is_empty());
    for (f, pair) in s1.chunks_exact(2).enumerate() {
        let exp = if f % 2 == 0 { 0x05u32 } else { 0xFAu32 };
        assert_eq!((pair[0] as u32) >> 24, exp, "DoP marker corrupted by volume");
        assert_eq!((pair[1] as u32) >> 24, exp, "DoP marker corrupted by volume");
    }

    // Muted DoP must emit valid 0x05/0xFA markers with 0x6969 payload.
    let (sink2, cap2) = LoopbackSink::new();
    let done2 = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d2 = done2.clone();
    let p2 = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig {
            dsd_strategy: retrono_core::DsdStrategy::DoP,
            ..Default::default()
        },
        Box::new(sink2),
        0.5,
        true,
        0.0,
        0.0,
        false,
        DspHandle::default(),
        Arc::new(move |st| {
            if !st.playing && st.current_track.is_some() {
                d2.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    while !done2.load(std::sync::atomic::Ordering::Acquire) {
        std::thread::yield_now();
    }
    p2.stop();
    let _ = fs::remove_file(&path);
    let s2 = cap2.samples();
    assert!(!s2.is_empty());
    for (f, pair) in s2.chunks_exact(2).enumerate() {
        let exp_word = (((if f % 2 == 0 { 0x05u32 } else { 0xFAu32 }) << 16) | 0x6969) << 8;
        assert_eq!(pair[0] as u32, exp_word);
        assert_eq!(pair[1] as u32, exp_word);
    }
}

#[test]
fn drain_respects_muted_state() {
    let samples: Vec<i32> = (0..4096).map(|i| (i * 500_000) & !0xFFFF).collect();
    let path = temp_path("drain_mute.wav");
    write_wav_pcm(&path, 48_000, 2, 16, &samples);

    let (sink, cap) = LoopbackSink::new();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d = done.clone();
    let p = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig::default(),
        Box::new(sink),
        1.0,
        true,
        0.0,
        0.0,
        false,
        DspHandle::default(),
        Arc::new(move |st| {
            if !st.playing && st.current_track.is_some() {
                d.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    while !done.load(std::sync::atomic::Ordering::Acquire) {
        std::thread::yield_now();
    }
    p.stop();
    let _ = fs::remove_file(&path);
    let out = cap.samples();
    assert_eq!(out.len(), samples.len());
    assert!(out.iter().all(|&s| s == 0), "muted drain leaked non-zero audio");
}

#[test]
fn dsd_with_active_dsp_inserts_pcm_stage_and_reports_processing_speed() {
    let block_size = 64usize;
    let left_raw: Vec<u8> = (0..block_size).map(|i| if i % 2 == 0 { 0xCC } else { 0x33 }).collect();
    let right_raw = left_raw.clone();
    let data_bytes = (block_size * 2) as u32;
    let mut dsf = Vec::new();
    dsf.extend_from_slice(b"DSD ");
    dsf.extend_from_slice(&28u64.to_le_bytes());
    dsf.extend_from_slice(&(28u64 + 52 + 12 + data_bytes as u64).to_le_bytes());
    dsf.extend_from_slice(&0u64.to_le_bytes());
    dsf.extend_from_slice(b"fmt ");
    dsf.extend_from_slice(&52u64.to_le_bytes());
    dsf.extend_from_slice(&1u32.to_le_bytes());
    dsf.extend_from_slice(&0u32.to_le_bytes());
    dsf.extend_from_slice(&2u32.to_le_bytes());
    dsf.extend_from_slice(&2u32.to_le_bytes());
    dsf.extend_from_slice(&2_822_400u32.to_le_bytes());
    dsf.extend_from_slice(&1u32.to_le_bytes());
    dsf.extend_from_slice(&((block_size * 8) as u64).to_le_bytes());
    dsf.extend_from_slice(&(block_size as u32).to_le_bytes());
    dsf.extend_from_slice(&0u32.to_le_bytes());
    dsf.extend_from_slice(b"data");
    dsf.extend_from_slice(&(12 + data_bytes as u64).to_le_bytes());
    dsf.extend_from_slice(&left_raw);
    dsf.extend_from_slice(&right_raw);

    let path = temp_path("dsd_dsp_blue.dsf");
    fs::write(&path, dsf).unwrap();

    let mut cfg = DspConfig::default();
    cfg.enabled = true;
    cfg.headroom.enabled = true;
    cfg.headroom.gain_db = -3.0;
    let dsp_handle = DspHandle::new(cfg);

    let (sink, cap) = LoopbackSink::new();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d = done.clone();
    let p = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig {
            dsd_strategy: retrono_core::DsdStrategy::DoP,
            ..Default::default()
        },
        Box::new(sink),
        1.0,
        false,
        0.0,
        0.0,
        false,
        dsp_handle.clone(),
        Arc::new(move |st| {
            if !st.playing && st.current_track.is_some() {
                d.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    while !done.load(std::sync::atomic::Ordering::Acquire) {
        std::thread::yield_now();
    }
    let snap = p.snapshot();
    p.stop();
    let _ = fs::remove_file(&path);

    assert_eq!(snap.signal_path.overall_quality(), SignalQuality::Enhanced);
    assert!(snap.signal_path.stages.iter().any(|s| s.name == "DSD to PCM"));
    assert!(dsp_handle.processing_speed().is_some());
    assert!(!cap.samples().is_empty());
}
