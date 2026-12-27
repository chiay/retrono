use retrono_core::{ACOUSTIC_DIMS, WAVEFORM_BINS};
use retrono_db::SqliteStore;
use retrono_library::analysis::{analyze_file, compute_album_lufs};
use std::f64::consts::PI;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn write_calibrated_wav(path: &Path, sample_rate: u32, silence_ms: u32, tone_secs: f64, db_fs: f64) {
    let channels: u16 = 2;
    let bit_depth: u16 = 24;
    let bytes_per_sample = 3usize;
    let block_align = channels * bytes_per_sample as u16;
    let silence_frames = (sample_rate as u64 * silence_ms as u64 / 1000) as usize;
    let tone_frames = (sample_rate as f64 * tone_secs) as usize;
    let total_frames = silence_frames + tone_frames + silence_frames;
    let data_size = (total_frames * block_align as usize) as u32;
    let byte_rate = sample_rate * block_align as u32;

    let amp = 10_f64.powf(db_fs / 20.0);
    let max_i24 = 8_388_607.0;

    let mut out = Vec::with_capacity(44 + data_size as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_size).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bit_depth.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());

    for i in 0..total_frames {
        let s = if i < silence_frames || i >= silence_frames + tone_frames {
            0.0
        } else {
            let t = (i - silence_frames) as f64 / sample_rate as f64;
            (2.0 * PI * 1000.0 * t).sin() * amp
        };
        let q = (s * max_i24).round() as i32;
        let b = q.to_le_bytes();
        for _ in 0..channels {
            out.extend_from_slice(&b[0..3]);
        }
    }

    fs::write(path, out).unwrap();
}

#[test]
fn calibrated_sine_matches_itu_bs1770_within_0_1_db() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("retrono_ana_{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("cal_1khz.wav");
    write_calibrated_wav(&wav, 48_000, 500, 3.0, -18.0);

    let analysis = analyze_file(1, &wav).unwrap();

    // Exact ITU-R BS.1770-4 analytical value for 0.5s silence + 3.0s 1 kHz stereo sine (-18 dBFS) + 0.5s silence:
    // K-weighting gain at 1 kHz is +0.6977 dB, canceling the -0.691 dB offset (-17.993 LUFS steady-state).
    // The 400 ms gating blocks (100 ms hop) straddling 0.5s and 3.5s remain above the -10 LU relative gate,
    // giving an exact gated mean of -18.4069 LUFS.
    assert!(
        (analysis.lufs_integrated - (-18.407)).abs() < 0.05,
        "unexpected LUFS: {} (expected ~ -18.407)",
        analysis.lufs_integrated
    );
    assert!(
        (analysis.true_peak_db - (-18.0)).abs() < 0.05,
        "unexpected true peak: {} (expected ~ -18.0)",
        analysis.true_peak_db
    );

    // Steady-state unpadded 1 kHz stereo sine at -18 dBFS must match -18.00 LUFS within ±0.05 dB.
    let steady_wav = dir.join("steady_1khz.wav");
    write_calibrated_wav(&steady_wav, 48_000, 0, 3.0, -18.0);
    let steady = analyze_file(2, &steady_wav).unwrap();
    assert!(
        (steady.lufs_integrated - (-18.0)).abs() < 0.05,
        "unexpected steady LUFS: {} (expected -18.00)",
        steady.lufs_integrated
    );
    assert!(
        (480..=520).contains(&analysis.silence_start_ms),
        "unexpected silence_start_ms: {}",
        analysis.silence_start_ms
    );
    assert!(
        (3475..=3525).contains(&analysis.silence_end_ms),
        "unexpected silence_end_ms: {}",
        analysis.silence_end_ms
    );
    assert_eq!(analysis.waveform.len(), WAVEFORM_BINS);
    assert_eq!(analysis.waveform[0], 0);
    assert_eq!(analysis.waveform[WAVEFORM_BINS - 1], 0);
    assert!(analysis.waveform[WAVEFORM_BINS / 2] > 10);

    assert_eq!(analysis.embedding.len(), ACOUSTIC_DIMS);
    assert!(analysis.embedding.iter().all(|v| v.is_finite()));

    let album_lufs = compute_album_lufs(&[analysis.lufs_integrated, -14.0]).unwrap();
    assert!(album_lufs > analysis.lufs_integrated && album_lufs < -14.0);

    let db = SqliteStore::open_in_memory().unwrap();
    let root = db.add_root(dir.clone()).unwrap();
    db.upsert_batch(vec![retrono_core::ScannedFile {
        root_id: root.id,
        path: wav.clone(),
        dir_path: dir.clone(),
        mtime_secs: 1,
        size_bytes: 100,
        title: "Cal".into(),
        artist: "Test".into(),
        album_artist: "Test".into(),
        album: "Cal Album".into(),
        year: None,
        genre: None,
        disc_no: 1,
        track_no: 1,
        duration_secs: 4.0,
        codec: "WAV".into(),
        sample_rate: 48_000,
        bit_depth: 24,
        channels: 2,
        format_badge: "WAV 24/48".into(),
        bitrate_kbps: None,
        artwork_hash: None,
        artwork_sm: None,
        artwork_lg: None,
        dominant_rgb: None,
        label: None,
        composer: None,
        conductor: None,
        ensemble: None,
        work_title: None,
        movement_title: None,
        movement_no: None,
        credits: Vec::new(),
    }])
    .unwrap();
    let track_id = db.snapshot().unwrap().tracks[0].id;
    let mut stored = analysis;
    stored.track_id = track_id;
    db.save_analysis(stored).unwrap();
    let sim = db.similar_tracks(track_id, 1).unwrap();
    assert_eq!(sim.len(), 1);
    assert_eq!(sim[0].0, track_id);

    let _ = fs::remove_dir_all(dir);
}
