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
    let sink_a_opt = std::sync::Arc::new(std::sync::Mutex::new(Some(sink_a)));
    let sink_b_opt = std::sync::Arc::new(std::sync::Mutex::new(Some(sink_b)));

    let a_factory = sink_a_opt.clone();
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
        },
        Arc::new(move || {
            let s = a_factory
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| LoopbackSink::new().0);
            Box::new(s)
        }),
    )
    .await
    .unwrap();

    let b_factory = sink_b_opt.clone();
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
        },
        Arc::new(move || {
            let s = b_factory
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| LoopbackSink::new().0);
            Box::new(s)
        }),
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
    assert!(skew_us < 1_000, "start skew exceeded 1 ms: {skew_us} us");

    // Verify NACK recovery on a dropped UDP packet.
    let (sink_n, handle_n) = LoopbackSink::new();
    let n_opt = Arc::new(std::sync::Mutex::new(Some(sink_n)));
    let n_factory = n_opt.clone();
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
        },
        Arc::new(move || {
            let s = n_factory
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| LoopbackSink::new().0);
            Box::new(s)
        }),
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
    assert_eq!(sha256_bytes(&resp2[h2..]), expected_dsd_sha, "SlimProto native DSD mismatch");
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
