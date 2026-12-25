use retrono_transport::{OratEndpointConfig, OratEndpointServer};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut name = "Retrono Bridge".to_string();
    let mut bind: IpAddr = "0.0.0.0".parse().unwrap();
    let mut port: u16 = 9410;
    let mut audio_port: u16 = 9411;
    let mut clock_priority: u8 = 50;
    let mut enable_mdns = true;
    let mut id: Option<String> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--name" if i + 1 < args.len() => {
                name = args[i + 1].clone();
                i += 1;
            }
            "--id" if i + 1 < args.len() => {
                id = Some(args[i + 1].clone());
                i += 1;
            }
            "--bind" if i + 1 < args.len() => {
                if let Ok(ip) = args[i + 1].parse() {
                    bind = ip;
                }
                i += 1;
            }
            "--port" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse() {
                    port = p;
                }
                i += 1;
            }
            "--audio-port" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse() {
                    audio_port = p;
                }
                i += 1;
            }
            "--clock-priority" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse() {
                    clock_priority = p;
                }
                i += 1;
            }
            "--no-mdns" => enable_mdns = false,
            _ => {}
        }
        i += 1;
    }

    let cfg = OratEndpointConfig {
        id: id.unwrap_or_else(|| name.to_ascii_lowercase().replace(' ', "-")),
        name: name.clone(),
        control_bind: SocketAddr::new(bind, port),
        audio_bind: SocketAddr::new(bind, audio_port),
        clock_priority,
        enable_mdns,
        jitter_target_ms: 80,
        max_jitter_packets: 512,
    };

    match OratEndpointServer::start(cfg, Arc::new(retrono_audio::output::default_backend)).await {
        Ok(srv) => {
            println!(
                "retrono-bridge '{name}' listening on control={} audio={} mdns={enable_mdns}",
                srv.control_addr(),
                srv.audio_addr()
            );
            let _ = tokio::signal::ctrl_c().await;
            srv.shutdown();
        }
        Err(err) => {
            eprintln!("retrono-bridge failed to start: {err}");
            std::process::exit(1);
        }
    }
}
