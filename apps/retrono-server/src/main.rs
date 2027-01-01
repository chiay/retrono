use retrono_server::ServerConfig;
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut cfg = ServerConfig::default();
    cfg.auth_token = std::env::var("RETRONO_AUTH_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut explicit_dir: Option<PathBuf> = None;
    let mut force_portable = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" if i + 1 < args.len() => {
                explicit_dir = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            "--portable" => force_portable = true,
            "--bind" if i + 1 < args.len() => {
                if let Ok(ip) = args[i + 1].parse() {
                    cfg.bind_ip = ip;
                }
                i += 1;
            }
            "--auth-token" if i + 1 < args.len() => {
                let tok = args[i + 1].trim().to_string();
                cfg.auth_token = (!tok.is_empty()).then_some(tok);
                i += 1;
            }
            "--allowed-origin" if i + 1 < args.len() => {
                let origin = args[i + 1].trim().to_string();
                if !origin.is_empty() {
                    cfg.allowed_origins.push(origin);
                }
                i += 1;
            }
            "--name" if i + 1 < args.len() => {
                cfg.network.server_name = args[i + 1].clone();
                i += 1;
            }
            "--orat-port" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse() {
                    cfg.network.orat_port = p;
                }
                i += 1;
            }
            "--slimproto-port" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse() {
                    cfg.network.slimproto_port = p;
                }
                i += 1;
            }
            "--slimproto-http-port" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse() {
                    cfg.slimproto_http_port = p;
                }
                i += 1;
            }
            "--ws-port" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse() {
                    cfg.network.ws_rpc_port = p;
                }
                i += 1;
            }
            "--no-mdns" => cfg.network.mdns_enabled = false,
            _ => {}
        }
        i += 1;
    }

    let (resolved_dir, is_portable) = retrono_server::resolve_data_dir(explicit_dir, force_portable);
    cfg.data_dir = resolved_dir;
    cfg.is_portable = is_portable;
    if is_portable {
        cfg.mode_label = "Headless (Portable)".into();
    }

    match retrono_server::start_headless(cfg) {
        Ok(srv) => {
            println!("retrono-server started (portable={is_portable}):");
            if let Some(a) = srv.orat_addr {
                println!("  ORAT remote control: {a}");
            }
            if let Some(a) = srv.slimproto_addr {
                println!("  SlimProto control:   {a}");
            }
            if let Some(a) = srv.slimproto_http_addr {
                println!("  SlimProto HTTP:      {a}");
            }
            if let Some(a) = srv.ws_rpc_addr {
                println!("  WebSocket JSON-RPC:  ws://{a}");
            }
            let _ = tokio::signal::ctrl_c().await;
            srv.shutdown();
        }
        Err(err) => {
            eprintln!("retrono-server failed to start: {err}");
            std::process::exit(1);
        }
    }
}
