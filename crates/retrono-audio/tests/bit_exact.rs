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

fn build_test_dsf(block_size: usize, sample_count: u64, left: &[u8], right: &[u8]) -> Vec<u8> {
    let data_bytes = (block_size * 2) as u64;
    let mut dsf = Vec::new();
    dsf.extend_from_slice(b"DSD ");
    dsf.extend_from_slice(&28u64.to_le_bytes());
    dsf.extend_from_slice(&(28 + 52 + 12 + data_bytes).to_le_bytes());
    dsf.extend_from_slice(&0u64.to_le_bytes());
    dsf.extend_from_slice(b"fmt ");
    dsf.extend_from_slice(&52u64.to_le_bytes());
    dsf.extend_from_slice(&1u32.to_le_bytes());
    dsf.extend_from_slice(&0u32.to_le_bytes());
    dsf.extend_from_slice(&2u32.to_le_bytes());
    dsf.extend_from_slice(&2u32.to_le_bytes());
    dsf.extend_from_slice(&2_822_400u32.to_le_bytes());
    dsf.extend_from_slice(&1u32.to_le_bytes());
    dsf.extend_from_slice(&sample_count.to_le_bytes());
    dsf.extend_from_slice(&(block_size as u32).to_le_bytes());
    dsf.extend_from_slice(&0u32.to_le_bytes());
    dsf.extend_from_slice(b"data");
    dsf.extend_from_slice(&(12 + data_bytes).to_le_bytes());
    dsf.extend_from_slice(left);
    dsf.extend_from_slice(right);
    dsf
}

#[test]
fn format_change_calls_backend_drain_before_reopen() {
    use std::sync::Mutex;

    struct EventLogSink {
        log: Arc<Mutex<Vec<String>>>,
        captured: Arc<Mutex<Vec<i32>>>,
    }

    impl retrono_core::OutputBackend for EventLogSink {
        fn name(&self) -> &'static str {
            "EventLog"
        }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> {
            Ok(Vec::new())
        }
        fn open(
            &mut self,
            format: retrono_core::AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            self.log
                .lock()
                .unwrap()
                .push(format!("open:{}", format.sample_rate));
            Ok(retrono_core::SignalStage {
                name: "EventLog".into(),
                detail: format.display_badge(),
                quality: SignalQuality::Lossless,
            })
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            self.captured.lock().unwrap().extend_from_slice(samples);
            Ok(samples.len() / channels.max(1))
        }
        fn drain(&mut self) {
            self.log.lock().unwrap().push("drain".into());
        }
        fn close(&mut self) {}
    }

    let a: Vec<i32> = (0..1024).map(|i| (i * 50_000) & !0xFFFF).collect();
    let b: Vec<i32> = (0..1024).map(|i| -(i * 40_000) & !0xFFFF).collect();
    let pa = temp_path("fmt_a_44.wav");
    let pb = temp_path("fmt_b_48.wav");
    write_wav_pcm(&pa, 44_100, 2, 16, &a);
    write_wav_pcm(&pb, 48_000, 2, 16, &b);

    let log = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::new(Mutex::new(Vec::new()));
    let sink = EventLogSink {
        log: log.clone(),
        captured: captured.clone(),
    };
    let mut queue = VecDeque::new();
    queue.push_back(pb.clone());
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d = done.clone();
    let p = ActivePipeline::spawn(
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
                d.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    while !done.load(std::sync::atomic::Ordering::Acquire) {
        std::thread::yield_now();
    }
    p.stop();
    let _ = fs::remove_file(&pa);
    let _ = fs::remove_file(&pb);

    let events = log.lock().unwrap().clone();
    assert_eq!(events, vec!["open:44100", "drain", "open:48000", "drain"]);
    let mut expected = a;
    expected.extend_from_slice(&b);
    let got = captured.lock().unwrap().clone();
    assert_eq!(got.len(), expected.len());
    assert_eq!(sha256_i32(&got), sha256_i32(&expected));
}

#[test]
fn dsf_trailing_padding_uses_sample_count_and_no_dc_thump() {
    let block_size = 32usize;
    let sample_count = 13 * 8 + 3; // 13 full bytes + 3 valid bits per channel; rest padded with 0x00.
    let mut left = vec![0x00u8; block_size];
    let mut right = vec![0x00u8; block_size];
    for i in 0..14 {
        left[i] = (0xA1u8).wrapping_add(i as u8);
        right[i] = (0x53u8).wrapping_add(i as u8);
    }
    let path = temp_path("dsf_pad.dsf");
    fs::write(&path, build_test_dsf(block_size, sample_count, &left, &right)).unwrap();

    let mut dec = DsdDecoder::open(&path).unwrap();
    let chunk = dec.next_chunk().unwrap().unwrap();
    let next = dec.next_chunk().unwrap();
    let _ = fs::remove_file(&path);
    assert!(next.is_none(), "expected EOF after trimmed DSF block");

    let retrono_core::DecodedChunk::DsdBytes(bytes) = chunk else {
        panic!("expected DSD bytes");
    };
    assert_eq!(bytes.len(), 14 * 2, "must not emit trailing 0x00 block padding");
    for i in 0..13 {
        assert_eq!(bytes[i * 2], left[i].reverse_bits());
        assert_eq!(bytes[i * 2 + 1], right[i].reverse_bits());
    }
    // Partial final byte keeps top 3 valid bits and fills bottom 5 bits with 0x69.
    let exp_l = (left[13].reverse_bits() & 0b1110_0000) | (0x69 & 0b0001_1111);
    let exp_r = (right[13].reverse_bits() & 0b1110_0000) | (0x69 & 0b0001_1111);
    assert_eq!(bytes[26], exp_l);
    assert_eq!(bytes[27], exp_r);
}

#[test]
fn dff_prop_after_dsd_parses_cleanly() {
    let payload = [0xAAu8, 0x55, 0xCC, 0x33, 0x11, 0x22, 0x33, 0x44];
    let mut prop_body = Vec::new();
    prop_body.extend_from_slice(b"SND ");
    // FS chunk
    prop_body.extend_from_slice(b"FS  ");
    prop_body.extend_from_slice(&4u64.to_be_bytes());
    prop_body.extend_from_slice(&2_822_400u32.to_be_bytes());
    // CHNL chunk
    prop_body.extend_from_slice(b"CHNL");
    prop_body.extend_from_slice(&6u64.to_be_bytes());
    prop_body.extend_from_slice(&2u16.to_be_bytes());
    prop_body.extend_from_slice(b"SLFT");
    prop_body.extend_from_slice(b"SRGT");

    let mut body = Vec::new();
    // Place DSD chunk BEFORE PROP chunk intentionally.
    body.extend_from_slice(b"DSD ");
    body.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    body.extend_from_slice(&payload);
    body.extend_from_slice(b"PROP");
    body.extend_from_slice(&(prop_body.len() as u64).to_be_bytes());
    body.extend_from_slice(&prop_body);

    let mut dff = Vec::new();
    dff.extend_from_slice(b"FRM8");
    dff.extend_from_slice(&((4 + body.len()) as u64).to_be_bytes());
    dff.extend_from_slice(b"DSD ");
    dff.extend_from_slice(&body);

    let path = temp_path("prop_after_dsd.dff");
    fs::write(&path, dff).unwrap();
    let mut dec = DsdDecoder::open(&path).unwrap();
    assert_eq!(dec.format().sample_rate, 2_822_400);
    assert_eq!(dec.format().channels, 2);
    let chunk = dec.next_chunk().unwrap().unwrap();
    let _ = fs::remove_file(&path);
    let retrono_core::DecodedChunk::DsdBytes(bytes) = chunk else {
        panic!("expected DSD bytes");
    };
    assert_eq!(bytes, payload);
}

#[test]
fn native_dsd_fallback_to_dop_and_pcm_when_unsupported() {
    use std::sync::Mutex;

    struct NativeDsdSink {
        captured_dsd: Arc<Mutex<Vec<u8>>>,
    }
    impl retrono_core::OutputBackend for NativeDsdSink {
        fn name(&self) -> &'static str { "NativeDsd" }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> { Ok(Vec::new()) }
        fn open(
            &mut self,
            format: retrono_core::AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            Ok(retrono_core::SignalStage {
                name: "NativeDsd".into(),
                detail: format.display_badge(),
                quality: SignalQuality::Lossless,
            })
        }
        fn write_i32(&mut self, _samples: &[i32], _channels: usize) -> retrono_core::CoreResult<usize> {
            panic!("PCM write called on Native DSD backend");
        }
        fn supports_native_dsd(&self) -> bool { true }
        fn write_dsd_bytes(&mut self, bytes: &[u8], _channels: usize) -> retrono_core::CoreResult<usize> {
            self.captured_dsd.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    struct RejectDopSink {
        is_dop: bool,
        saw_pcm_after_reject: Arc<std::sync::atomic::AtomicBool>,
        pcm_frames: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl retrono_core::OutputBackend for RejectDopSink {
        fn name(&self) -> &'static str { "RejectDop" }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> { Ok(Vec::new()) }
        fn set_dop_mode(&mut self, is_dop: bool) { self.is_dop = is_dop; }
        fn open(
            &mut self,
            format: retrono_core::AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            if self.is_dop {
                return Err(retrono_core::CoreError::Backend("exclusive required for DoP".into()));
            }
            if matches!(format.encoding, retrono_core::SampleEncoding::PcmInt) {
                self.saw_pcm_after_reject.store(true, std::sync::atomic::Ordering::Release);
            }
            Ok(retrono_core::SignalStage {
                name: "RejectDop".into(),
                detail: format.display_badge(),
                quality: SignalQuality::HighQuality,
            })
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            let f = samples.len() / channels.max(1);
            self.pcm_frames.fetch_add(f, std::sync::atomic::Ordering::Relaxed);
            Ok(f)
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    let block_size = 32usize;
    let left: Vec<u8> = (0..block_size).map(|i| (i * 13 + 7) as u8).collect();
    let right: Vec<u8> = (0..block_size).map(|i| (i * 19 + 1) as u8).collect();
    let path = temp_path("native_dsd_test.dsf");
    fs::write(&path, build_test_dsf(block_size, (block_size * 8) as u64, &left, &right)).unwrap();

    // 1. Native DSD backend receives exact MSB-first interleaved DSD bytes.
    let cap_dsd = Arc::new(Mutex::new(Vec::new()));
    let done1 = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d1 = done1.clone();
    let p1 = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig {
            dsd_strategy: retrono_core::DsdStrategy::Native,
            ..Default::default()
        },
        Box::new(NativeDsdSink { captured_dsd: cap_dsd.clone() }),
        1.0,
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
    let got_dsd = cap_dsd.lock().unwrap().clone();
    assert_eq!(got_dsd.len(), block_size * 2);
    for i in 0..block_size {
        assert_eq!(got_dsd[i * 2], left[i].reverse_bits());
        assert_eq!(got_dsd[i * 2 + 1], right[i].reverse_bits());
    }

    // 2. Backend rejecting DoP cleanly falls back to DSD-to-PCM instead of erroring or corrupting DoP.
    let saw_pcm = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pcm_frames = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let done2 = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d2 = done2.clone();
    let p2 = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig {
            dsd_strategy: retrono_core::DsdStrategy::DoP,
            ..Default::default()
        },
        Box::new(RejectDopSink {
            is_dop: false,
            saw_pcm_after_reject: saw_pcm.clone(),
            pcm_frames: pcm_frames.clone(),
        }),
        1.0,
        false,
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
    assert!(saw_pcm.load(std::sync::atomic::Ordering::Acquire));
    assert!(pcm_frames.load(std::sync::atomic::Ordering::Relaxed) > 0);
}

#[test]
fn drain_ring_survives_pause_and_slow_backend_backpressure() {
    use std::sync::Mutex;

    struct SlowThenAcceptSink {
        captured: Arc<Mutex<Vec<i32>>>,
        started: Option<std::time::Instant>,
    }
    impl retrono_core::OutputBackend for SlowThenAcceptSink {
        fn name(&self) -> &'static str { "SlowThenAccept" }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> { Ok(Vec::new()) }
        fn open(
            &mut self,
            format: retrono_core::AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            self.started = Some(std::time::Instant::now());
            Ok(retrono_core::SignalStage {
                name: "SlowThenAccept".into(),
                detail: format.display_badge(),
                quality: SignalQuality::Lossless,
            })
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            // Stall >160 ms (would have tripped the old 100 ms drain cap).
            if self.started.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(160)) {
                return Ok(0);
            }
            self.captured.lock().unwrap().extend_from_slice(samples);
            Ok(samples.len() / channels.max(1))
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    struct FatalWriteSink;
    impl retrono_core::OutputBackend for FatalWriteSink {
        fn name(&self) -> &'static str { "FatalWrite" }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> { Ok(Vec::new()) }
        fn open(
            &mut self,
            format: retrono_core::AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            Ok(retrono_core::SignalStage {
                name: "FatalWrite".into(),
                detail: format.display_badge(),
                quality: SignalQuality::Lossless,
            })
        }
        fn write_i32(&mut self, _samples: &[i32], _channels: usize) -> retrono_core::CoreResult<usize> {
            Err(retrono_core::CoreError::Backend("device invalidated".into()))
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    let expected: Vec<i32> = (0..1024).map(|i| (i * 123_456) & !0xFFFF).collect();
    let path = temp_path("slow_drain.wav");
    write_wav_pcm(&path, 48_000, 2, 16, &expected);

    let captured = Arc::new(Mutex::new(Vec::new()));
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d = done.clone();
    let p = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig::default(),
        Box::new(SlowThenAcceptSink {
            captured: captured.clone(),
            started: None,
        }),
        1.0,
        false,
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
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    p.stop();
    let got = captured.lock().unwrap().clone();
    assert_eq!(got.len(), expected.len());
    assert_eq!(sha256_i32(&got), sha256_i32(&expected));

    // Fatal write error must terminate cleanly without hanging.
    let done_err = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let de = done_err.clone();
    let p_err = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig::default(),
        Box::new(FatalWriteSink),
        1.0,
        false,
        0.0,
        0.0,
        false,
        DspHandle::default(),
        Arc::new(move |st| {
            if !st.playing && st.current_track.is_some() {
                de.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !done_err.load(std::sync::atomic::Ordering::Acquire) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(done_err.load(std::sync::atomic::Ordering::Acquire), "pipeline hung on fatal write error");
    p_err.stop();
    let _ = fs::remove_file(&path);
}

#[test]
fn float_wav_preserves_headroom_above_0dbfs_through_dsp() {
    let sr = 48_000u32;
    let frames = 2048usize;
    let mut wav = Vec::with_capacity(44 + frames * 2 * 4);
    let data_size = (frames * 2 * 4) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_size).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&3u16.to_le_bytes()); // IEEE Float
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 8).to_le_bytes());
    wav.extend_from_slice(&8u16.to_le_bytes());
    wav.extend_from_slice(&32u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    for i in 0..frames {
        // +3 dBFS peak (1.414) — would hard-clip if decoded to i32 before Headroom!
        let s = ((2.0 * std::f32::consts::PI * 1000.0 * i as f32 / sr as f32).sin() * 1.414) as f32;
        wav.extend_from_slice(&s.to_le_bytes());
        wav.extend_from_slice(&s.to_le_bytes());
    }
    let path = temp_path("float_over_0dbfs.wav");
    fs::write(&path, wav).unwrap();

    let mut cfg = DspConfig::default();
    cfg.enabled = true;
    cfg.headroom.enabled = true;
    cfg.headroom.gain_db = -6.0;
    let dsp_handle = DspHandle::new(cfg);

    let (sink, cap) = LoopbackSink::new();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d = done.clone();
    let p = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig::default(),
        Box::new(sink),
        1.0,
        false,
        0.0,
        0.0,
        false,
        dsp_handle,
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
    assert!(!out.is_empty());
    // After -6 dB headroom (~0.501x), +3 dBFS peak (1.414) becomes ~0.708 (well below 1.0, never flat-topped at 0.501!).
    let peak = out
        .iter()
        .skip(frames) // skip initial 256-sample ramp
        .fold(0.0f64, |m, &s| m.max((s as f64 / (i32::MAX as f64 + 1.0)).abs()));
    assert!(
        peak > 0.65 && peak < 0.78,
        "float WAV lost >0 dBFS headroom before DSP (peak={peak:.4})"
    );
}

#[test]
fn signal_path_reflects_digital_volume_and_crossfade() {
    use retrono_audio::signal_path::build_signal_path_full;
    let flac = retrono_core::AudioFormat {
        codec: retrono_core::Codec::Flac,
        encoding: retrono_core::SampleEncoding::PcmInt,
        sample_rate: 48_000,
        bit_depth: 24,
        channels: 2,
    };
    let out = retrono_core::SignalStage {
        name: "DAC".into(),
        detail: "24-bit/48 kHz".into(),
        quality: SignalQuality::Lossless,
    };
    let sp_vol = build_signal_path_full(
        flac,
        retrono_core::DsdStrategy::DoP,
        &[],
        None,
        0.5,
        0.0,
        out.clone(),
        None,
        false,
    );
    assert!(sp_vol.stages.iter().any(|s| s.name == "Digital Volume"));
    assert_eq!(sp_vol.overall_quality(), SignalQuality::HighQuality);

    let sp_xf = build_signal_path_full(
        flac,
        retrono_core::DsdStrategy::DoP,
        &[],
        None,
        1.0,
        2.0,
        out,
        None,
        false,
    );
    assert!(sp_xf.stages.iter().any(|s| s.name == "Crossfade"));
    assert_eq!(sp_xf.overall_quality(), SignalQuality::Enhanced);
}

#[test]
fn audio_engine_syncs_queue_and_current_path_after_gapless_advance() {
    let pa = temp_path("eng_a.wav");
    let pb = temp_path("eng_b.wav");
    let samples = vec![0i32; 1024];
    write_wav_pcm(&pa, 48_000, 2, 16, &samples);
    write_wav_pcm(&pb, 48_000, 2, 16, &samples);

    let (sink, _) = LoopbackSink::new();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d = done.clone();
    let mut engine = retrono_audio::AudioEngine::with_backend_factory(
        Arc::new(move || Box::new(sink.clone())),
        Arc::new(move |st| {
            if !st.playing && st.queue_len == 0 && st.current_track.is_some() {
                d.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    engine.open_files(vec![pa.clone(), pb.clone()]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !done.load(std::sync::atomic::Ordering::Acquire) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let transfer = engine.capture_transfer();
    engine.stop();
    let _ = fs::remove_file(&pa);
    let _ = fs::remove_file(&pb);

    assert_eq!(transfer.current_path.as_ref(), Some(&pb));
    assert!(transfer.queue.is_empty());
}

#[test]
fn native_dsd_fallback_uses_32bit_pcm_and_clamps_dsd256_rate() {
    use std::sync::Mutex;

    struct PcmOnlyCappedSink {
        is_dop: bool,
        opened_formats: Arc<Mutex<Vec<retrono_core::AudioFormat>>>,
    }

    impl retrono_core::OutputBackend for PcmOnlyCappedSink {
        fn name(&self) -> &'static str {
            "PcmOnlyCapped"
        }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> {
            Ok(Vec::new())
        }
        fn set_dop_mode(&mut self, is_dop: bool) {
            self.is_dop = is_dop;
        }
        fn max_sample_rate(&self) -> u32 {
            192_000
        }
        fn supports_native_dsd(&self) -> bool {
            false
        }
        fn open(
            &mut self,
            format: retrono_core::AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            if matches!(format.encoding, retrono_core::SampleEncoding::Dsd { .. }) || self.is_dop {
                return Err(retrono_core::CoreError::Unsupported("DSD/DoP unsupported".into()));
            }
            self.opened_formats.lock().unwrap().push(format);
            Ok(retrono_core::SignalStage {
                name: "PcmOnlyCapped".into(),
                detail: format.display_badge(),
                quality: SignalQuality::HighQuality,
            })
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            Ok(samples.len() / channels.max(1))
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    let block_size = 64usize;
    let left = vec![0x69u8; block_size];
    let right = vec![0x69u8; block_size];
    let mut dsf = build_test_dsf(block_size, (block_size * 8) as u64, &left, &right);
    // Patch sample_rate in fmt chunk (28 DSD + 28 fmt prefix = offset 56) to DSD256 (11_289_600 Hz).
    dsf[56..60].copy_from_slice(&11_289_600u32.to_le_bytes());

    let path = temp_path("dsd256_fallback.dsf");
    fs::write(&path, dsf).unwrap();

    let opened_formats = Arc::new(Mutex::new(Vec::new()));
    let sink = PcmOnlyCappedSink {
        is_dop: false,
        opened_formats: opened_formats.clone(),
    };
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d = done.clone();
    let p = ActivePipeline::spawn(
        path.clone(),
        VecDeque::new(),
        OutputConfig {
            dsd_strategy: retrono_core::DsdStrategy::Native,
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
                d.store(true, std::sync::atomic::Ordering::Release);
            }
        }),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done.load(std::sync::atomic::Ordering::Acquire) {
        assert!(std::time::Instant::now() < deadline, "DSD256 fallback test timed out");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    p.stop();
    let _ = fs::remove_file(&path);

    let fmts = opened_formats.lock().unwrap();
    assert_eq!(fmts.len(), 1);
    assert!(fmts[0].bit_depth >= 24, "expected >=24-bit PCM fallback, got {}", fmts[0].bit_depth);
    assert_eq!(fmts[0].bit_depth, 32);
    assert_eq!(fmts[0].sample_rate, 176_400, "DSD256->PCM should clamp to 44.1k family <= 192 kHz");
}

#[test]
fn bypassed_lossless_float_pcm_reports_float_to_int_conversion() {
    use retrono_audio::signal_path::build_signal_path_full;
    let wav_f32 = retrono_core::AudioFormat {
        codec: retrono_core::Codec::Wav,
        encoding: retrono_core::SampleEncoding::PcmFloat,
        sample_rate: 48_000,
        bit_depth: 32,
        channels: 2,
    };
    let out = retrono_core::SignalStage {
        name: "DAC".into(),
        detail: "32-bit/48 kHz".into(),
        quality: SignalQuality::Lossless,
    };
    let sp = build_signal_path_full(
        wav_f32,
        retrono_core::DsdStrategy::DoP,
        &[],
        None,
        1.0,
        0.0,
        out,
        None,
        false,
    );
    let decode = sp.stages.iter().find(|s| s.name == "Decode").unwrap();
    assert_eq!(decode.detail, "Float to Int PCM");
}
