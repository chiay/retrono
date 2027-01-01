use retrono_audio::output::LoopbackSink;
use retrono_core::{
    AudioFormat, Codec, CoreCommand, CoreEvent, OutputBackend, OutputConfig, Route, SampleEncoding,
    ZoneSummary, ZonesSnapshot,
};
use retrono_transport::{
    GroupOutputBackend, OratEndpointConfig, OratEndpointServer, OratOutputBackend, SlimProtoServer,
    framing::{read_frame, write_frame},
    monotonic_ns,
    orat::{ClockSyncEstimator, DriftCompensator},
};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn sha256_i32(samples: &[i32]) -> String {
    let mut h = Sha256::new();
    for &s in samples {
        h.update(s.to_le_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn pcm_format(rate: u32, bits: u8) -> AudioFormat {
    AudioFormat {
        codec: Codec::Flac,
        encoding: SampleEncoding::PcmInt,
        sample_rate: rate,
        bit_depth: bits,
        channels: 2,
    }
}

#[tokio::test]
async fn postcard_roundtrip_core_commands_and_events() {
    let (mut client, mut server) = tokio::io::duplex(8192);
    let cmd = CoreCommand::GroupZones {
        master_id: "local".into(),
        member_ids: vec!["orat:kitchen".into(), "slim:aa:bb:cc:dd:ee:ff".into()],
    };
    write_frame(&mut client, &cmd).await.unwrap();
    let got_cmd: CoreCommand = read_frame(&mut server).await.unwrap().unwrap();
    assert_eq!(got_cmd, cmd);

    let ev = CoreEvent::ZonesUpdated(ZonesSnapshot {
        active_zone_id: "local".into(),
        zones: vec![ZoneSummary {
            id: "local".into(),
            name: "This Computer".into(),
            backend: "WASAPI".into(),
            kind: retrono_core::EndpointKind::Local,
            playing: true,
            current_title: Some("So What".into()),
            volume: 0.8,
            muted: false,
            group_id: Some("grp-1".into()),
            is_group_master: true,
            clock_priority: 80,
            sync_drift_us: Some(42),
            output_config: OutputConfig::default(),
        }],
        discovered_endpoints: Vec::new(),
    });
    write_frame(&mut server, &ev).await.unwrap();
    let got_ev: CoreEvent = read_frame(&mut client).await.unwrap().unwrap();
    assert_eq!(got_ev, ev);

    let bm = CoreCommand::SaveBookmark {
        name: "Jazz".into(),
        route: Route::Albums,
        focus: retrono_core::FocusQuery::default(),
    };
    write_frame(&mut client, &bm).await.unwrap();
    let got_bm: CoreCommand = read_frame(&mut server).await.unwrap().unwrap();
    assert_eq!(got_bm, bm);
}

#[test]
fn clock_sync_and_drift_compensator_converge() {
    let mut est = ClockSyncEstimator::new();
    let true_offset_ns: i64 = 15_000_000; // +15 ms
    for i in 0..8u64 {
        let t1 = 1_000_000_000 + i * 50_000_000;
        let rtt_half = 250_000u64;
        let t2 = (t1 as i64 + true_offset_ns + rtt_half as i64) as u64;
        let t3 = t2 + 10_000;
        let t4 = t1 + 2 * rtt_half + 10_000;
        est.record(t1, t2, t3, t4);
    }
    let err_us = (est.offset_ns() - true_offset_ns).abs() / 1_000;
    assert!(err_us < 500, "offset error too large: {err_us} us");

    let mut comp = DriftCompensator::new(2);
    let r = comp.update_error_us(500.0);
    assert!(r < 1.0 && r >= 0.998, "expected speedup ratio < 1.0, got {r}");
    let input: Vec<i32> = (0..1024).map(|i| (i * 1000) << 8).collect();
    let mut out = Vec::new();
    comp.process_i32(&input, 0.0, &mut out);
    assert!(!out.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn orat_multi_room_sync_under_1ms_and_bit_exact() {
    let (sink_a, handle_a) = LoopbackSink::new();
    let (sink_b, handle_b) = LoopbackSink::new();

    let a_sink = sink_a.clone();
    let ep_a = OratEndpointServer::start(
        OratEndpointConfig {
            id: "ep-a".into(),
            name: "Room A".into(),
            control_bind: "127.0.0.1:0".parse().unwrap(),
            audio_bind: "127.0.0.1:0".parse().unwrap(),
            clock_priority: 90,
            enable_mdns: false,
            jitter_target_ms: 40,
            max_jitter_packets: 512,
            ..Default::default()
        },
        Arc::new(move || Box::new(a_sink.clone())),
    )
    .await
    .unwrap();

    let b_sink = sink_b.clone();
    let ep_b = OratEndpointServer::start(
        OratEndpointConfig {
            id: "ep-b".into(),
            name: "Room B".into(),
            control_bind: "127.0.0.1:0".parse().unwrap(),
            audio_bind: "127.0.0.1:0".parse().unwrap(),
            clock_priority: 50,
            enable_mdns: false,
            jitter_target_ms: 40,
            max_jitter_packets: 512,
            ..Default::default()
        },
        Arc::new(move || Box::new(b_sink.clone())),
    )
    .await
    .unwrap();

    let play_at = Arc::new(AtomicU64::new(0));
    let client_a = OratOutputBackend::new(
        "ep-a".into(),
        "Room A".into(),
        ep_a.control_addr().to_string(),
    )
    .with_group_sync(play_at.clone(), false);
    // Keep both endpoints in master (zero drift skew) for bit-exact multi-room SHA verification.
    let client_b = OratOutputBackend::new(
        "ep-b".into(),
        "Room B".into(),
        ep_b.control_addr().to_string(),
    )
    .with_group_sync(play_at.clone(), false);

    let addr_a = ep_a.control_addr().to_string();
    let stats_a = ep_a.sync_stats();
    let stats_b = ep_b.sync_stats();

    let samples: Vec<i32> = (0..4096)
        .map(|i| (((i as f64 * 0.05).sin() * 0.5) * i32::MAX as f64) as i32)
        .collect();
    let expected_sha = sha256_i32(&samples);
    let samples_c = samples.clone();

    let handle_a_wait = handle_a.clone();
    let handle_b_wait = handle_b.clone();
    let expected_len = samples.len();
    let stats_a_wait = stats_a.clone();
    let stats_b_wait = stats_b.clone();
    tokio::task::spawn_blocking(move || {
        let mut group = GroupOutputBackend::new(
            "Group AB".into(),
            vec![("A".into(), Box::new(client_a)), ("B".into(), Box::new(client_b))],
            play_at,
            false,
        )
        .with_lead_in_ms(120);
        group.open(pcm_format(44_100, 24), &OutputConfig::default()).unwrap();
        group.write_i32(&samples_c, 2).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if handle_a_wait.samples().len() >= expected_len
                && handle_b_wait.samples().len() >= expected_len
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        group.drain();
        group.close();
    })
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(50)).await;
    let got_a = handle_a.samples();
    let got_b = handle_b.samples();
    assert_eq!(
        got_a.len(),
        samples.len(),
        "Room A sample count mismatch (rx_pkts={}, nacks={})",
        stats_a_wait.packets_received.load(std::sync::atomic::Ordering::Relaxed),
        stats_a_wait.nacks_sent.load(std::sync::atomic::Ordering::Relaxed),
    );
    assert_eq!(
        got_b.len(),
        samples.len(),
        "Room B sample count mismatch (rx_pkts={}, nacks={})",
        stats_b_wait.packets_received.load(std::sync::atomic::Ordering::Relaxed),
        stats_b_wait.nacks_sent.load(std::sync::atomic::Ordering::Relaxed),
    );
    assert_eq!(sha256_i32(&got_a), expected_sha, "Room A bit-exact mismatch");
    assert_eq!(sha256_i32(&got_b), expected_sha, "Room B bit-exact mismatch");

    let start_a = stats_a.started_at_ns.load(std::sync::atomic::Ordering::Acquire);
    let start_b = stats_b.started_at_ns.load(std::sync::atomic::Ordering::Acquire);
    assert!(start_a > 0 && start_b > 0);
    let skew_us = (start_a as i128 - start_b as i128).abs() / 1_000;
    println!("ORAT multi-room start skew: {skew_us} us");
    let max_skew_us = if std::env::var_os("CI").is_some() { 5_000 } else { 1_000 };
    assert!(
        skew_us < max_skew_us,
        "start skew exceeded {max_skew_us} us: {skew_us} us"
    );

    // Verify NACK recovery on a dropped UDP packet.
    let (sink_n, handle_n) = LoopbackSink::new();
    let ep_n = OratEndpointServer::start(
        OratEndpointConfig {
            id: "ep-n".into(),
            name: "NACK Room".into(),
            control_bind: "127.0.0.1:0".parse().unwrap(),
            audio_bind: "127.0.0.1:0".parse().unwrap(),
            clock_priority: 50,
            enable_mdns: false,
            jitter_target_ms: 40,
            max_jitter_packets: 512,
            ..Default::default()
        },
        Arc::new(move || Box::new(sink_n.clone())),
    )
    .await
    .unwrap();
    let stats_n = ep_n.sync_stats();
    let ep_n_addr = ep_n.control_addr().to_string();
    let samples_n = samples.clone();
    tokio::task::spawn_blocking(move || {
        let mut c = OratOutputBackend::new("ep-n".into(), "NACK Room".into(), ep_n_addr)
            .with_simulated_drop_every(5);
        c.open(pcm_format(44_100, 24), &OutputConfig::default()).unwrap();
        c.write_i32(&samples_n, 2).unwrap();
        std::thread::sleep(Duration::from_millis(250));
        c.drain();
        c.close();
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(
        stats_n.nacks_sent.load(std::sync::atomic::Ordering::Relaxed) >= 1,
        "expected NACK to be sent on dropped packet"
    );
    assert_eq!(
        sha256_i32(&handle_n.samples()),
        expected_sha,
        "NACK recovery must reconstruct bit-exact PCM"
    );
    let _ = (addr_a, monotonic_ns());
    ep_a.shutdown();
    ep_b.shutdown();
    ep_n.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slimproto_bit_exact_pcm_and_dsd() {
    let bind: IpAddr = "127.0.0.1".parse().unwrap();
    let changed = Arc::new(tokio::sync::Notify::new());
    let changed_c = changed.clone();
    let server = SlimProtoServer::start(
        bind,
        0,
        0,
        Arc::new(move || changed_c.notify_waiters()),
    )
    .unwrap();

    let ctrl_addr = server.control_addr();
    let http_addr = server.http_addr();

    // Connect mock Squeezelite client sending HELO with DSD + DoP capability.
    let mut client = TcpStream::connect(ctrl_addr).await.unwrap();
    let mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01];
    let mac_str = "aa:bb:cc:dd:ee:01";
    let caps = b"Model=squeezelite,Name=Living Room WiiM,MaxSampleRate=384000,pcm,flc,dsf,dop";
    let mut helo_payload = vec![12u8, 0u8]; // device_id=12 (squeezelite), rev=0
    helo_payload.extend_from_slice(&mac);
    helo_payload.resize(36, 0);
    helo_payload.extend_from_slice(caps);

    client.write_all(b"HELO").await.unwrap();
    client
        .write_all(&(helo_payload.len() as u32).to_be_bytes())
        .await
        .unwrap();
    client.write_all(&helo_payload).await.unwrap();
    client.flush().await.unwrap();

    // Wait for server to register the player.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if !server.endpoints().is_empty() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "SlimProto player did not register");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // --- 1. Bit-exact 24-bit PCM verification ---
    let mut backend = server.create_backend(mac_str).unwrap();
    let pcm_samples: Vec<i32> = (0..1024).map(|i| (i * 7919) << 8).collect();
    let mut expected_pcm_bytes = Vec::with_capacity(pcm_samples.len() * 3);
    for &s in &pcm_samples {
        expected_pcm_bytes.extend_from_slice(&(s >> 8).to_le_bytes()[0..3]);
    }
    let expected_pcm_sha = sha256_bytes(&expected_pcm_bytes);
    let pcm_c = pcm_samples.clone();

    let writer = tokio::task::spawn_blocking(move || {
        backend.open(pcm_format(44_100, 24), &OutputConfig::default()).unwrap();
        backend.write_i32(&pcm_c, 2).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        backend.drain();
        backend.close();
    });

    // Read strm commands until we get 's' (start) with HTTP GET path.
    let req_path = loop {
        let mut len_buf = [0u8; 2];
        client.read_exact(&mut len_buf).await.unwrap();
        let flen = u16::from_be_bytes(len_buf) as usize;
        let mut frame = vec![0u8; flen];
        client.read_exact(&mut frame).await.unwrap();
        if &frame[0..4] == b"strm" && frame[4] == b's' {
            let http = String::from_utf8_lossy(&frame[28..]).to_string();
            let first = http.lines().next().unwrap_or("");
            break first.split_whitespace().nth(1).unwrap().to_string();
        }
    };
    assert!(req_path.ends_with(".pcm"), "expected .pcm stream, got {req_path}");

    let mut http_cli = TcpStream::connect(http_addr).await.unwrap();
    http_cli
        .write_all(format!("GET {req_path} HTTP/1.0\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut resp = Vec::new();
    http_cli.read_to_end(&mut resp).await.unwrap();
    let header_end = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let body = &resp[header_end..];
    assert_eq!(sha256_bytes(body), expected_pcm_sha, "SlimProto 24-bit PCM mismatch");
    let mut stmu = b"STMu".to_vec();
    stmu.resize(53, 0);
    client.write_all(b"STAT").await.unwrap();
    client.write_all(&(stmu.len() as u32).to_be_bytes()).await.unwrap();
    client.write_all(&stmu).await.unwrap();
    client.flush().await.unwrap();
    writer.await.unwrap();

    // --- 2. Bit-exact Native DSD verification ---
    let mut backend_dsd = server.create_backend(mac_str).unwrap();
    assert!(backend_dsd.supports_native_dsd());
    let dsd_bytes: Vec<u8> = (0..1024u32).map(|i| ((i * 37 + 13) & 0xff) as u8).collect();
    let expected_dsd_sha = sha256_bytes(&dsd_bytes);
    let dsd_c = dsd_bytes.clone();

    let writer_dsd = tokio::task::spawn_blocking(move || {
        let fmt = AudioFormat {
            codec: Codec::Dsd,
            encoding: SampleEncoding::Dsd { rate_multiplier: 64 },
            sample_rate: 2_822_400,
            bit_depth: 1,
            channels: 2,
        };
        backend_dsd.open(fmt, &OutputConfig::default()).unwrap();
        backend_dsd.write_dsd_bytes(&dsd_c, 2).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        backend_dsd.drain();
        backend_dsd.close();
    });

    let dsd_path = loop {
        let mut len_buf = [0u8; 2];
        client.read_exact(&mut len_buf).await.unwrap();
        let flen = u16::from_be_bytes(len_buf) as usize;
        let mut frame = vec![0u8; flen];
        client.read_exact(&mut frame).await.unwrap();
        if &frame[0..4] == b"strm" && frame[4] == b's' {
            let http = String::from_utf8_lossy(&frame[28..]).to_string();
            let first = http.lines().next().unwrap_or("");
            break first.split_whitespace().nth(1).unwrap().to_string();
        }
    };
    assert!(dsd_path.ends_with(".dsf"), "expected .dsf stream, got {dsd_path}");

    let mut http_cli2 = TcpStream::connect(http_addr).await.unwrap();
    http_cli2
        .write_all(format!("GET {dsd_path} HTTP/1.0\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut resp2 = Vec::new();
    http_cli2.read_to_end(&mut resp2).await.unwrap();
    let h2 = resp2.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    assert!(resp2.len() >= h2 + 92, "expected 92-byte streaming DSF header");
    assert_eq!(&resp2[h2..h2 + 4], b"DSD ");
    assert_eq!(&resp2[h2 + 28..h2 + 32], b"fmt ");
    assert_eq!(&resp2[h2 + 80..h2 + 84], b"data");
    assert_eq!(
        sha256_bytes(&resp2[h2 + 92..]),
        expected_dsd_sha,
        "SlimProto native DSD payload mismatch"
    );
    let mut stmu2 = b"STMu".to_vec();
    stmu2.resize(53, 0);
    client.write_all(b"STAT").await.unwrap();
    client.write_all(&(stmu2.len() as u32).to_be_bytes()).await.unwrap();
    client.write_all(&stmu2).await.unwrap();
    client.flush().await.unwrap();
    writer_dsd.await.unwrap();
}

#[cfg(all(feature = "airplay", feature = "chromecast", feature = "upnp"))]
#[test]
fn optional_third_party_plugins_compile_and_format_frames() {
    use retrono_core::NetworkTransport;
    use retrono_transport::plugins::{airplay, chromecast, upnp};

    assert_eq!(airplay::AirPlayTransport.protocol(), "AirPlay 2");
    let rtsp = airplay::build_rtsp_request("OPTIONS", "*", 1, None);
    assert!(rtsp.contains("RTSP/1.0") && rtsp.contains("CSeq: 1"));
    let rtp = airplay::pack_rtp_audio_packet(7, 44100, 1234, &[1, 2, 3, 4]);
    assert_eq!(rtp.len(), 16);

    assert_eq!(chromecast::ChromecastTransport.protocol(), "Chromecast");
    let cast = chromecast::build_cast_load_json("http://127.0.0.1:9000/s.flac", "audio/flac", 9);
    assert!(cast.contains("\"type\":\"LOAD\""));

    assert_eq!(upnp::UpnpTransport.protocol(), "UPnP/DLNA");
    assert!(upnp::build_ssdp_msearch().contains("MediaRenderer:1"));
    assert!(upnp::build_soap_set_uri("http://127.0.0.1:9000/s.wav").contains("SetAVTransportURI"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn orat_bridge_device_routing_advertisement_and_fallback() {
    use retrono_core::{CoreError, DeviceInfo, OutputMode, SignalQuality, SignalStage};
    use std::sync::Mutex;

    struct RecordingBackend {
        opened: Arc<Mutex<Vec<OutputConfig>>>,
        captured: Arc<Mutex<Vec<i32>>>,
    }

    impl OutputBackend for RecordingBackend {
        fn name(&self) -> &'static str {
            "Recording"
        }

        fn list_devices(&self) -> retrono_core::CoreResult<Vec<DeviceInfo>> {
            Ok(vec![
                DeviceInfo {
                    id: "hw:0,0".into(),
                    name: "Onboard HDMI (hw:0,0)".into(),
                    is_default: false,
                    backend: "ALSA".into(),
                    supports_exclusive: true,
                    supports_control_panel: false,
                },
                DeviceInfo {
                    id: "hw:1,0".into(),
                    name: "USB DAC (hw:1,0)".into(),
                    is_default: false,
                    backend: "ALSA".into(),
                    supports_exclusive: true,
                    supports_control_panel: false,
                },
                DeviceInfo {
                    id: "default".into(),
                    name: "ALSA Default".into(),
                    is_default: true,
                    backend: "ALSA".into(),
                    supports_exclusive: false,
                    supports_control_panel: false,
                },
            ])
        }

        fn open(
            &mut self,
            format: AudioFormat,
            config: &OutputConfig,
        ) -> retrono_core::CoreResult<SignalStage> {
            self.opened.lock().unwrap().push(config.clone());
            if config.device_id.as_deref() == Some("missing-dac") {
                return Err(CoreError::Backend("device not found".into()));
            }
            Ok(SignalStage {
                name: "Recording".into(),
                detail: format!("{} · {:?}", format.display_badge(), config.device_id),
                quality: SignalQuality::Lossless,
            })
        }

        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            self.captured.lock().unwrap().extend_from_slice(samples);
            Ok(samples.len() / channels.max(1))
        }

        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    let opened = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::new(Mutex::new(Vec::new()));
    let opened_f = opened.clone();
    let captured_f = captured.clone();

    let ep = OratEndpointServer::start(
        OratEndpointConfig {
            id: "pi-bridge".into(),
            name: "Pi DAC".into(),
            control_bind: "127.0.0.1:0".parse().unwrap(),
            audio_bind: "127.0.0.1:0".parse().unwrap(),
            enable_mdns: false,
            jitter_target_ms: 40,
            device_id: Some("hw:1,0".into()),
            output_mode: OutputMode::Exclusive,
            ..Default::default()
        },
        Arc::new(move || {
            Box::new(RecordingBackend {
                opened: opened_f.clone(),
                captured: captured_f.clone(),
            })
        }),
    )
    .await
    .unwrap();
    let ep_addr = ep.control_addr().to_string();

    // 1. Bridge advertises its real outputs and marks its configured device as default.
    let ep_addr_list = ep_addr.clone();
    let listed = tokio::task::spawn_blocking(move || {
        OratOutputBackend::new("pi-bridge".into(), "Pi DAC".into(), ep_addr_list)
            .list_devices()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(listed.len(), 3);
    assert!(listed.iter().any(|d| d.id == "hw:1,0" && d.is_default));
    assert!(listed.iter().any(|d| d.id == "default" && !d.is_default));

    // 2. Opening with no explicit device uses bridge's configured device ("hw:1,0").
    let ep_addr_def = ep_addr.clone();
    tokio::task::spawn_blocking(move || {
        let mut c = OratOutputBackend::new("pi-bridge".into(), "Pi DAC".into(), ep_addr_def);
        c.open(pcm_format(48_000, 24), &OutputConfig::default())
            .unwrap();
        c.close();
    })
    .await
    .unwrap();
    assert_eq!(
        opened.lock().unwrap().last().and_then(|c| c.device_id.as_deref()),
        Some("hw:1,0")
    );

    // 3. Explicit device override from Core forwards "hw:0,0" and mode.
    let ep_addr_ov = ep_addr.clone();
    tokio::task::spawn_blocking(move || {
        let mut c = OratOutputBackend::new("pi-bridge".into(), "Pi DAC".into(), ep_addr_ov);
        c.open(
            pcm_format(48_000, 24),
            &OutputConfig {
                device_id: Some("hw:0,0".into()),
                mode: OutputMode::Shared,
                ..Default::default()
            },
        )
        .unwrap();
        c.close();
    })
    .await
    .unwrap();
    {
        let hist = opened.lock().unwrap();
        let last = hist.last().unwrap();
        assert_eq!(last.device_id.as_deref(), Some("hw:0,0"));
        assert_eq!(last.mode, OutputMode::Shared);
    }
    ep.shutdown();

    // 4. Bridge configured with missing device automatically falls back to default (None) bit-exact.
    let opened_fb = Arc::new(Mutex::new(Vec::new()));
    let captured_fb = Arc::new(Mutex::new(Vec::new()));
    let opened_fbf = opened_fb.clone();
    let captured_fbf = captured_fb.clone();
    let ep_fb = OratEndpointServer::start(
        OratEndpointConfig {
            id: "pi-fb".into(),
            name: "Pi Fallback".into(),
            control_bind: "127.0.0.1:0".parse().unwrap(),
            audio_bind: "127.0.0.1:0".parse().unwrap(),
            enable_mdns: false,
            jitter_target_ms: 40,
            device_id: Some("missing-dac".into()),
            ..Default::default()
        },
        Arc::new(move || {
            Box::new(RecordingBackend {
                opened: opened_fbf.clone(),
                captured: captured_fbf.clone(),
            })
        }),
    )
    .await
    .unwrap();
    let samples: Vec<i32> = (0..256).map(|i| (i * 12_345) << 8).collect();
    let expected_hash = sha256_i32(&samples);
    let samples_tx = samples.clone();
    let ep_fb_addr = ep_fb.control_addr().to_string();
    tokio::task::spawn_blocking(move || {
        let mut c = OratOutputBackend::new("pi-fb".into(), "Pi Fallback".into(), ep_fb_addr);
        c.open(pcm_format(44_100, 24), &OutputConfig::default())
            .unwrap();
        c.write_i32(&samples_tx, 2).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        c.drain();
        c.close();
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    {
        let hist = opened_fb.lock().unwrap();
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].device_id.as_deref(), Some("missing-dac"));
        assert_eq!(hist[1].device_id, None);
    }
    assert_eq!(sha256_i32(&captured_fb.lock().unwrap()), expected_hash);
    ep_fb.shutdown();
}

#[test]
fn group_output_backend_never_duplicates_frames_on_partial_writes() {
    use std::sync::Mutex;

    struct LimitedSink {
        max_frames: usize,
        captured: Arc<Mutex<Vec<i32>>>,
    }
    impl OutputBackend for LimitedSink {
        fn name(&self) -> &'static str { "Limited" }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> { Ok(Vec::new()) }
        fn open(
            &mut self,
            format: AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            Ok(retrono_core::SignalStage {
                name: "Limited".into(),
                detail: format.display_badge(),
                quality: retrono_core::SignalQuality::Lossless,
            })
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            let ch = channels.max(1);
            let take = (samples.len() / ch).min(self.max_frames);
            self.captured.lock().unwrap().extend_from_slice(&samples[..take * ch]);
            Ok(take)
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    let cap_slow = Arc::new(Mutex::new(Vec::new()));
    let cap_fast = Arc::new(Mutex::new(Vec::new()));
    let mut group = GroupOutputBackend::new(
        "Mixed Group".into(),
        vec![
            ("Slow".into(), Box::new(LimitedSink { max_frames: 64, captured: cap_slow.clone() })),
            ("Fast".into(), Box::new(LimitedSink { max_frames: 8192, captured: cap_fast.clone() })),
        ],
        Arc::new(AtomicU64::new(0)),
        false,
    );
    group.open(pcm_format(48_000, 24), &OutputConfig::default()).unwrap();

    let samples: Vec<i32> = (0..4096 * 2).map(|i| (i * 17_321) & !0xFF).collect();
    let expected_sha = sha256_i32(&samples);
    let mut pos = 0;
    while pos < samples.len() {
        let w = group.write_i32(&samples[pos..], 2).unwrap();
        pos += w * 2;
    }
    group.drain();
    group.close();

    let got_slow = cap_slow.lock().unwrap();
    let got_fast = cap_fast.lock().unwrap();
    assert_eq!(got_slow.len(), samples.len());
    assert_eq!(got_fast.len(), samples.len());
    assert_eq!(sha256_i32(&got_slow), expected_sha);
    assert_eq!(sha256_i32(&got_fast), expected_sha);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn orat_long_stream_flow_control_and_partial_dac_writes_are_bit_exact() {
    use std::sync::Mutex;

    struct PartialSink {
        captured: Arc<Mutex<Vec<i32>>>,
        calls: u64,
    }
    impl OutputBackend for PartialSink {
        fn name(&self) -> &'static str { "Partial" }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> { Ok(Vec::new()) }
        fn open(
            &mut self,
            format: AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            Ok(retrono_core::SignalStage {
                name: "Partial".into(),
                detail: format.display_badge(),
                quality: retrono_core::SignalQuality::HighQuality,
            })
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            self.calls += 1;
            if self.calls % 3 == 0 {
                return Ok(0);
            }
            let ch = channels.max(1);
            let take = (samples.len() / ch).min(128);
            self.captured.lock().unwrap().extend_from_slice(&samples[..take * ch]);
            Ok(take)
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    let captured = Arc::new(Mutex::new(Vec::new()));
    let cap_f = captured.clone();
    let ep = OratEndpointServer::start(
        OratEndpointConfig {
            id: "ep-long".into(),
            name: "Long Room".into(),
            control_bind: "127.0.0.1:0".parse().unwrap(),
            audio_bind: "127.0.0.1:0".parse().unwrap(),
            enable_mdns: false,
            jitter_target_ms: 40,
            max_jitter_packets: 512,
            ..Default::default()
        },
        Arc::new(move || {
            Box::new(PartialSink {
                captured: cap_f.clone(),
                calls: 0,
            })
        }),
    )
    .await
    .unwrap();

    let total_frames = 40_000usize;
    let samples: Vec<i32> = (0..total_frames * 2).map(|i| (i as i32).wrapping_mul(11_003)).collect();
    let expected_sha = sha256_i32(&samples);
    let addr = ep.control_addr().to_string();
    let samples_tx = samples.clone();

    let opened_stage = tokio::task::spawn_blocking(move || {
        let mut client = OratOutputBackend::new("ep-long".into(), "Long Room".into(), addr);
        let stage = client.open(pcm_format(48_000, 24), &OutputConfig::default()).unwrap();
        let mut pos = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while pos < samples_tx.len() && std::time::Instant::now() < deadline {
            let w = client.write_i32(&samples_tx[pos..], 2).unwrap();
            if w == 0 {
                std::thread::sleep(Duration::from_millis(5));
            } else {
                pos += w * 2;
            }
        }
        assert_eq!(pos, samples_tx.len(), "timed out pushing frames under flow control");
        client.drain();
        client.close();
        stage
    })
    .await
    .unwrap();

    // Propagated remote SignalStage quality must remain HighQuality (not hardcoded Lossless).
    assert_eq!(opened_stage.quality, retrono_core::SignalQuality::HighQuality);

    let got = captured.lock().unwrap();
    assert_eq!(got.len(), samples.len(), "ORAT dropped samples on long partial-write stream");
    assert_eq!(sha256_i32(&got), expected_sha, "ORAT bit-exact SHA mismatch on long stream");
    ep.shutdown();
}

#[test]
fn group_output_backend_isolates_failing_member_and_negotiates_min_caps() {
    use std::sync::Mutex;

    struct CapSink {
        captured: Arc<Mutex<Vec<i32>>>,
        bits: u8,
        max_rate: u32,
        fail_after: Option<usize>,
        writes: usize,
        partial: bool,
    }

    impl OutputBackend for CapSink {
        fn name(&self) -> &'static str {
            "CapSink"
        }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<retrono_core::DeviceInfo>> {
            Ok(Vec::new())
        }
        fn open(
            &mut self,
            format: AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<retrono_core::SignalStage> {
            Ok(retrono_core::SignalStage {
                name: "Cap".into(),
                detail: format.display_badge(),
                quality: retrono_core::SignalQuality::Lossless,
            })
        }
        fn negotiated_valid_bits(&self) -> Option<u8> {
            Some(self.bits)
        }
        fn max_sample_rate(&self) -> u32 {
            self.max_rate
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            self.writes += 1;
            if self.fail_after == Some(self.writes) {
                return Err(retrono_core::CoreError::Backend("member disconnected".into()));
            }
            let ch = channels.max(1);
            let frames = samples.len() / ch;
            let take = if self.partial { frames / 2 } else { frames };
            self.captured
                .lock()
                .unwrap()
                .extend_from_slice(&samples[..take * ch]);
            Ok(take)
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    let cap_a = Arc::new(Mutex::new(Vec::new()));
    let cap_b = Arc::new(Mutex::new(Vec::new()));
    let sink_a = CapSink {
        captured: cap_a.clone(),
        bits: 32,
        max_rate: 384_000,
        fail_after: None,
        writes: 0,
        partial: false,
    };
    let sink_b = CapSink {
        captured: cap_b,
        bits: 16,
        max_rate: 96_000,
        fail_after: Some(2),
        writes: 0,
        partial: true,
    };

    let play_at = Arc::new(AtomicU64::new(0));
    let mut group = GroupOutputBackend::new(
        "Fault Group".into(),
        vec![("A".into(), Box::new(sink_a)), ("B".into(), Box::new(sink_b))],
        play_at,
        false,
    );
    group.open(pcm_format(48_000, 24), &OutputConfig::default()).unwrap();
    // Before B fails, group caps are the minimum across A and B.
    assert_eq!(group.negotiated_valid_bits(), Some(16));
    assert_eq!(group.max_sample_rate(), 96_000);

    let chunk1: Vec<i32> = (0..64).map(|i| i * 1000).collect();
    let chunk2: Vec<i32> = (64..128).map(|i| i * 1000).collect();
    assert_eq!(group.write_i32(&chunk1, 2).unwrap(), 32);
    // Second write drains B's pending tail -> B fails and is detached; healthy A receives chunk2 immediately.
    assert_eq!(group.write_i32(&chunk2, 2).unwrap(), 32);
    // After B is detached, only A's capabilities govern.
    assert_eq!(group.negotiated_valid_bits(), Some(32));
    assert_eq!(group.max_sample_rate(), 384_000);

    let mut expected = chunk1;
    expected.extend_from_slice(&chunk2);
    assert_eq!(*cap_a.lock().unwrap(), expected);
}

#[tokio::test]
async fn framing_incremental_reads_oversized_and_timeout() {
    use retrono_transport::framing::{
        MAX_CONTROL_FRAME_LEN, MAX_FRAME_LEN, read_frame_limited, read_frame_sync,
        read_frame_sync_limited, read_frame_with_timeout,
    };

    // 1. Valid frame streamed incrementally across small chunks (async).
    let (mut writer, mut reader) = tokio::io::duplex(128);
    let msg = CoreCommand::TogglePlayPause;
    let payload = postcard::to_stdvec(&msg).unwrap();
    let mut raw = Vec::with_capacity(4 + payload.len());
    raw.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    raw.extend_from_slice(&payload);
    let raw_c = raw.clone();
    let send_task = tokio::spawn(async move {
        for chunk in raw_c.chunks(1) {
            writer.write_all(chunk).await.unwrap();
            tokio::task::yield_now().await;
        }
    });
    let got: CoreCommand = read_frame_limited(&mut reader, MAX_CONTROL_FRAME_LEN)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got, msg);
    send_task.await.unwrap();

    // 2. Sync incremental read.
    let mut cursor = std::io::Cursor::new(raw);
    let got_sync: CoreCommand = read_frame_sync(&mut cursor).unwrap().unwrap();
    assert_eq!(got_sync, msg);

    // 3. Spoofed oversized length headers rejected immediately without OOM.
    for bad_len in [0u32, (MAX_CONTROL_FRAME_LEN + 1) as u32, (MAX_FRAME_LEN + 1) as u32, u32::MAX] {
        let mut bad_async = std::io::Cursor::new(bad_len.to_be_bytes());
        assert!(
            read_frame_limited::<_, CoreCommand>(&mut bad_async, MAX_CONTROL_FRAME_LEN)
                .await
                .is_err(),
            "expected async rejection for frame len {bad_len}"
        );
        let mut bad_sync = std::io::Cursor::new(bad_len.to_be_bytes());
        assert!(
            read_frame_sync_limited::<_, CoreCommand>(&mut bad_sync, MAX_CONTROL_FRAME_LEN).is_err(),
            "expected sync rejection for frame len {bad_len}"
        );
    }

    // 4. Stalled huge-looking (but under limit) frame times out without OOM or hang.
    let (mut writer_stall, mut reader_stall) = tokio::io::duplex(64);
    let stall_len = (200 * 1024u32).to_be_bytes();
    writer_stall.write_all(&stall_len).await.unwrap();
    writer_stall.write_all(&[1, 2, 3, 4]).await.unwrap();
    let res = read_frame_with_timeout::<_, CoreCommand>(
        &mut reader_stall,
        MAX_CONTROL_FRAME_LEN,
        Duration::from_millis(120),
    )
    .await;
    assert!(res.is_err(), "expected timeout on stalled frame payload");
    drop(writer_stall);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn orat_remote_auth_accept_reject_and_no_preauth_leak() {
    use retrono_transport::{OratRemoteMsg, OratRemoteServer, connect_remote_with_auth, constant_time_eq};
    use std::sync::atomic::{AtomicUsize, Ordering};

    assert!(constant_time_eq(b"secret", b"secret"));
    assert!(!constant_time_eq(b"secret", b"secreu"));
    assert!(!constant_time_eq(b"secret", b"secret2"));
    assert!(constant_time_eq(b"", b""));

    let init_calls = Arc::new(AtomicUsize::new(0));
    let init_calls_c = init_calls.clone();
    let (cmd_tx, cmd_rx) = flume::unbounded();
    let (evt_tx, _) = tokio::sync::broadcast::channel(16);
    let srv = OratRemoteServer::start_with_auth(
        "127.0.0.1:0".parse().unwrap(),
        cmd_tx,
        evt_tx,
        Arc::new(move || {
            init_calls_c.fetch_add(1, Ordering::SeqCst);
            vec![CoreEvent::Error("sentinel-init-event".into())]
        }),
        Arc::new(Vec::new),
        Some("top-secret-token".into()),
    )
    .unwrap();
    let addr = srv.addr();

    // 1. Sending Command before ClientHello must be rejected with no initial events leaked.
    {
        let mut s = TcpStream::connect(addr).await.unwrap();
        write_frame(&mut s, &OratRemoteMsg::Command(CoreCommand::TogglePlayPause))
            .await
            .unwrap();
        let reply: Option<OratRemoteMsg> =
            tokio::time::timeout(Duration::from_secs(2), read_frame(&mut s))
                .await
                .unwrap()
                .unwrap();
        assert!(reply.is_none(), "unauthenticated client must not receive initial_events");
    }

    // 2. ClientHello with missing or wrong token must be rejected with no initial events leaked.
    for tok in [None, Some("wrong-token".to_string())] {
        let mut s = TcpStream::connect(addr).await.unwrap();
        write_frame(
            &mut s,
            &OratRemoteMsg::ClientHello {
                client_name: "Attacker".into(),
                auth_token: tok,
            },
        )
        .await
        .unwrap();
        let reply: Option<OratRemoteMsg> =
            tokio::time::timeout(Duration::from_secs(2), read_frame(&mut s))
                .await
                .unwrap()
                .unwrap();
        assert!(reply.is_none(), "invalid token must not receive initial_events");
    }

    assert_eq!(init_calls.load(Ordering::SeqCst), 0, "initial_events must not be generated before auth");
    assert!(cmd_rx.try_recv().is_err(), "unauthenticated commands must not be forwarded");

    // 3. connect_remote_with_auth with wrong token receives nothing and cannot send commands.
    let (bad_tx, bad_rx) =
        connect_remote_with_auth(&addr.to_string(), Some("bad-token".into())).unwrap();
    let _ = bad_tx.send(CoreCommand::TogglePlayPause);
    assert!(bad_rx.recv_timeout(Duration::from_millis(200)).is_err());
    assert!(cmd_rx.recv_timeout(Duration::from_millis(200)).is_err());
    assert_eq!(init_calls.load(Ordering::SeqCst), 0);

    // 4. connect_remote_with_auth with matching token receives initial event and forwards commands.
    let (good_tx, good_rx) =
        connect_remote_with_auth(&addr.to_string(), Some("top-secret-token".into())).unwrap();
    let ev = good_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(ev, CoreEvent::Error("sentinel-init-event".into()));
    assert_eq!(init_calls.load(Ordering::SeqCst), 1);

    good_tx.send(CoreCommand::TogglePlayPause).unwrap();
    let cmd = cmd_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(cmd, CoreCommand::TogglePlayPause);

    drop(good_tx);
    drop(good_rx);
    drop(srv);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn orat_endpoint_auth_and_udp_peer_filtering() {
    use retrono_core::{DeviceInfo, SignalQuality, SignalStage};
    use retrono_transport::orat::{FLAG_PCM_I32, OratAudioPacket, OratControlMsg};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingSink {
        open_calls: Arc<AtomicUsize>,
    }
    impl OutputBackend for CountingSink {
        fn name(&self) -> &'static str {
            "Counting"
        }
        fn list_devices(&self) -> retrono_core::CoreResult<Vec<DeviceInfo>> {
            Ok(vec![DeviceInfo {
                id: "real-dac".into(),
                name: "Real Bridge DAC".into(),
                is_default: true,
                backend: "Mock".into(),
                supports_exclusive: true,
                supports_control_panel: false,
            }])
        }
        fn open(
            &mut self,
            format: AudioFormat,
            _config: &OutputConfig,
        ) -> retrono_core::CoreResult<SignalStage> {
            self.open_calls.fetch_add(1, Ordering::SeqCst);
            Ok(SignalStage {
                name: "Counting".into(),
                detail: format.display_badge(),
                quality: SignalQuality::Lossless,
            })
        }
        fn write_i32(&mut self, samples: &[i32], channels: usize) -> retrono_core::CoreResult<usize> {
            Ok(samples.len() / channels.max(1))
        }
        fn drain(&mut self) {}
        fn close(&mut self) {}
    }

    let open_calls = Arc::new(AtomicUsize::new(0));
    let oc_f = open_calls.clone();
    let ep = OratEndpointServer::start(
        OratEndpointConfig {
            id: "ep-auth".into(),
            name: "Auth Room".into(),
            control_bind: "127.0.0.1:0".parse().unwrap(),
            audio_bind: "127.0.0.1:0".parse().unwrap(),
            enable_mdns: false,
            jitter_target_ms: 40,
            auth_token: Some("bridge-secret".into()),
            ..Default::default()
        },
        Arc::new(move || {
            Box::new(CountingSink {
                open_calls: oc_f.clone(),
            })
        }),
    )
    .await
    .unwrap();
    let ctrl_addr = ep.control_addr();
    let audio_addr = ep.audio_addr();
    let stats = ep.sync_stats();

    // 1. Sending OpenStream without Hello is rejected before audio device access.
    {
        let mut s = TcpStream::connect(ctrl_addr).await.unwrap();
        write_frame(
            &mut s,
            &OratControlMsg::OpenStream {
                stream_id: 1,
                format: pcm_format(48_000, 24),
                is_dsd: false,
                is_dop: false,
                play_at_ns: None,
                is_group_slave: false,
                jitter_target_ms: 40,
                device_id: None,
                mode: retrono_core::OutputMode::Exclusive,
            },
        )
        .await
        .unwrap();
        let reply: Option<OratControlMsg> =
            tokio::time::timeout(Duration::from_secs(2), read_frame(&mut s))
                .await
                .unwrap()
                .unwrap();
        assert!(reply.is_none());
    }

    // 2. Wrong Hello token is rejected without HelloAck.
    {
        let mut s = TcpStream::connect(ctrl_addr).await.unwrap();
        write_frame(
            &mut s,
            &OratControlMsg::Hello {
                client_name: "Attacker".into(),
                auth_token: Some("wrong".into()),
            },
        )
        .await
        .unwrap();
        let reply: Option<OratControlMsg> =
            tokio::time::timeout(Duration::from_secs(2), read_frame(&mut s))
                .await
                .unwrap()
                .unwrap();
        assert!(reply.is_none());
    }

    // 3. OratOutputBackend with wrong token fails to open and never touches device.
    let bad_addr = ctrl_addr.to_string();
    let bad_open = tokio::task::spawn_blocking(move || {
        let mut c = OratOutputBackend::connect_with_auth(
            "ep-auth".into(),
            "Auth Room".into(),
            bad_addr,
            Some("wrong".into()),
        );
        c.open(pcm_format(48_000, 24), &OutputConfig::default())
    })
    .await
    .unwrap();
    assert!(bad_open.is_err());
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);

    // 4. UDP packet sent when no stream is active must be dropped.
    let send_pkt = move |bind: &str, stream_id: u32| {
        let pkt = OratAudioPacket {
            flags: FLAG_PCM_I32,
            channels: 2,
            stream_id,
            seq: 0,
            frame_offset: 0,
            payload: vec![0u8; 32],
        };
        let mut buf = Vec::new();
        pkt.encode_into(&mut buf);
        if let Ok(sock) = std::net::UdpSocket::bind(bind) {
            let _ = sock.send_to(&buf, audio_addr);
            true
        } else {
            false
        }
    };
    assert!(send_pkt("127.0.0.1:0", 1));
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(stats.packets_received.load(Ordering::Relaxed), 0);

    // 5. Authenticated client succeeds, rejects spoofed stream_id / IP UDP packets, accepts real audio.
    let good_addr = ctrl_addr.to_string();
    let stats_c = stats.clone();
    tokio::task::spawn_blocking(move || {
        let mut c = OratOutputBackend::connect_with_auth(
            "ep-auth".into(),
            "Auth Room".into(),
            good_addr,
            Some("bridge-secret".into()),
        );
        let devices = c.list_devices().unwrap();
        assert!(devices.iter().any(|d| d.id == "real-dac"));
        c.open(pcm_format(48_000, 24), &OutputConfig::default())
            .unwrap();

        // Wrong stream_id packet dropped.
        assert!(send_pkt("127.0.0.1:0", 999));
        // Wrong source IP packet dropped (when OS allows binding 127.0.0.2).
        let _ = send_pkt("127.0.0.2:0", 1);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(
            stats_c.packets_received.load(Ordering::Relaxed),
            0,
            "spoofed stream_id or peer IP packets must be dropped"
        );

        let samples = vec![1000i32; 256];
        c.write_i32(&samples, 2).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        assert!(stats_c.packets_received.load(Ordering::Relaxed) >= 1);
        c.close();
    })
    .await
    .unwrap();
    assert_eq!(open_calls.load(Ordering::SeqCst), 1);

    ep.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slimproto_mac_spoof_http_hijack_and_slowloris() {
    let bind: IpAddr = "127.0.0.1".parse().unwrap();
    let server = SlimProtoServer::start(bind, 0, 0, Arc::new(|| {})).unwrap();
    let ctrl_addr = server.control_addr();
    let http_addr = server.http_addr();

    let send_helo = |mac: [u8; 6], name: &str| {
        let mut payload = vec![12u8, 0u8];
        payload.extend_from_slice(&mac);
        payload.resize(36, 0);
        payload.extend_from_slice(format!("Name={name},MaxSampleRate=192000,pcm").as_bytes());
        let mut frame = Vec::with_capacity(8 + payload.len());
        frame.extend_from_slice(b"HELO");
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(&payload);
        frame
    };

    // 1. Register real player from 127.0.0.1.
    let mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x02];
    let mac_str = "aa:bb:cc:dd:ee:02";
    let mut client = TcpStream::connect(ctrl_addr).await.unwrap();
    client.write_all(&send_helo(mac, "Real Room")).await.unwrap();
    client.flush().await.unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if server.endpoints().iter().any(|e| e.id == format!("slim:{mac_str}")) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 2. MAC spoofing attempt from 127.0.0.2 (when OS allows binding 127.0.0.2).
    if let Ok(sock) = tokio::net::TcpSocket::new_v4() {
        if sock.bind("127.0.0.2:0".parse().unwrap()).is_ok() {
            if let Ok(mut spoofer) = sock.connect(ctrl_addr).await {
                let _ = spoofer.write_all(&send_helo(mac, "Spoof Room")).await;
                let mut buf = [0u8; 16];
                let n = tokio::time::timeout(Duration::from_secs(2), spoofer.read(&mut buf))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(n, 0, "spoofed HELO must be disconnected");
                let eps = server.endpoints();
                assert!(
                    eps.iter().any(|e| e.id == format!("slim:{mac_str}") && e.name == "Real Room"),
                    "spoofed HELO must not overwrite real player"
                );
            }
        }
    }

    // 3. Open PCM stream and verify HTTP hijack attempts fail with 403.
    let mut backend = server.create_backend(mac_str).unwrap();
    let pcm_samples: Vec<i32> = (0..256).map(|i| (i * 4099) << 8).collect();
    let mut expected_bytes = Vec::with_capacity(pcm_samples.len() * 3);
    for &s in &pcm_samples {
        expected_bytes.extend_from_slice(&(s >> 8).to_le_bytes()[0..3]);
    }
    let expected_sha = sha256_bytes(&expected_bytes);
    let pcm_c = pcm_samples.clone();

    let writer = tokio::task::spawn_blocking(move || {
        backend.open(pcm_format(44_100, 24), &OutputConfig::default()).unwrap();
        backend.write_i32(&pcm_c, 2).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        backend.drain();
        backend.close();
    });

    let req_path = loop {
        let mut len_buf = [0u8; 2];
        client.read_exact(&mut len_buf).await.unwrap();
        let flen = u16::from_be_bytes(len_buf) as usize;
        let mut frame = vec![0u8; flen];
        client.read_exact(&mut frame).await.unwrap();
        if &frame[0..4] == b"strm" && frame[4] == b's' {
            let http = String::from_utf8_lossy(&frame[28..]).to_string();
            let first = http.lines().next().unwrap_or("");
            break first.split_whitespace().nth(1).unwrap().to_string();
        }
    };

    // Missing token -> 403.
    let mut bad1 = TcpStream::connect(http_addr).await.unwrap();
    bad1.write_all(format!("GET /stream/{mac_str}.pcm HTTP/1.0\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut r1 = Vec::new();
    bad1.read_to_end(&mut r1).await.unwrap();
    assert!(String::from_utf8_lossy(&r1).starts_with("HTTP/1.0 403"));

    // Wrong token -> 403.
    let mut bad2 = TcpStream::connect(http_addr).await.unwrap();
    bad2.write_all(format!("GET /stream/{mac_str}/deadbeef.pcm HTTP/1.0\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut r2 = Vec::new();
    bad2.read_to_end(&mut r2).await.unwrap();
    assert!(String::from_utf8_lossy(&r2).starts_with("HTTP/1.0 403"));

    // Valid token from wrong IP -> 403 (when OS allows binding 127.0.0.2).
    if let Ok(sock) = tokio::net::TcpSocket::new_v4() {
        if sock.bind("127.0.0.2:0".parse().unwrap()).is_ok() {
            if let Ok(mut bad3) = sock.connect(http_addr).await {
                bad3.write_all(format!("GET {req_path} HTTP/1.0\r\n\r\n").as_bytes())
                    .await
                    .unwrap();
                let mut r3 = Vec::new();
                bad3.read_to_end(&mut r3).await.unwrap();
                assert!(String::from_utf8_lossy(&r3).starts_with("HTTP/1.0 403"));
            }
        }
    }

    // Valid token from matching peer IP -> 200 OK and bit-exact PCM.
    let mut good_http = TcpStream::connect(http_addr).await.unwrap();
    good_http
        .write_all(format!("GET {req_path} HTTP/1.0\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut resp = Vec::new();
    good_http.read_to_end(&mut resp).await.unwrap();
    let header_end = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    assert_eq!(sha256_bytes(&resp[header_end..]), expected_sha);

    let mut stmu = b"STMu".to_vec();
    stmu.resize(53, 0);
    client.write_all(b"STAT").await.unwrap();
    client.write_all(&(stmu.len() as u32).to_be_bytes()).await.unwrap();
    client.write_all(&stmu).await.unwrap();
    client.flush().await.unwrap();
    writer.await.unwrap();

    // 4. Slowloris partial HTTP request and idle control HELO both time out at ~10s.
    let http_slow = async {
        let mut s = TcpStream::connect(http_addr).await.unwrap();
        s.write_all(b"GET /stream/aa").await.unwrap();
        let mut buf = [0u8; 32];
        let n = tokio::time::timeout(Duration::from_secs(13), s.read(&mut buf))
            .await
            .expect("Slowloris HTTP connection did not time out")
            .unwrap();
        assert_eq!(n, 0);
    };
    let helo_slow = async {
        let mut s = TcpStream::connect(ctrl_addr).await.unwrap();
        let mut buf = [0u8; 32];
        let n = tokio::time::timeout(Duration::from_secs(13), s.read(&mut buf))
            .await
            .expect("Idle SlimProto HELO connection did not time out")
            .unwrap();
        assert_eq!(n, 0);
    };
    tokio::join!(http_slow, helo_slow);
}
