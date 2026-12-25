use retrono_core::{DeviceInfo, OutputMode};
use retrono_transport::{OratEndpointConfig, OratEndpointServer};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
struct BridgeArgs {
    name: String,
    id: Option<String>,
    bind: IpAddr,
    port: u16,
    audio_port: u16,
    clock_priority: u8,
    enable_mdns: bool,
    device: Option<String>,
    mode: OutputMode,
    list_devices: bool,
    show_help: bool,
}

impl Default for BridgeArgs {
    fn default() -> Self {
        Self {
            name: "Retrono Bridge".to_string(),
            id: None,
            bind: "0.0.0.0".parse().unwrap(),
            port: 9410,
            audio_port: 9411,
            clock_priority: 50,
            enable_mdns: true,
            device: None,
            mode: OutputMode::Exclusive,
            list_devices: false,
            show_help: false,
        }
    }
}

impl BridgeArgs {
    fn parse_from<I, S>(iter: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut cfg = Self::default();
        let mut args = iter.into_iter().map(|s| s.as_ref().to_string());
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--name" => {
                    cfg.name = args
                        .next()
                        .ok_or_else(|| "missing value for --name".to_string())?;
                }
                "--id" => {
                    cfg.id = Some(
                        args.next()
                            .ok_or_else(|| "missing value for --id".to_string())?,
                    );
                }
                "--bind" => {
                    let raw = args
                        .next()
                        .ok_or_else(|| "missing value for --bind".to_string())?;
                    cfg.bind = raw
                        .parse()
                        .map_err(|_| format!("invalid IP address for --bind: {raw}"))?;
                }
                "--port" => {
                    let raw = args
                        .next()
                        .ok_or_else(|| "missing value for --port".to_string())?;
                    cfg.port = raw
                        .parse()
                        .map_err(|_| format!("invalid port number for --port: {raw}"))?;
                }
                "--audio-port" => {
                    let raw = args
                        .next()
                        .ok_or_else(|| "missing value for --audio-port".to_string())?;
                    cfg.audio_port = raw
                        .parse()
                        .map_err(|_| format!("invalid port number for --audio-port: {raw}"))?;
                }
                "--clock-priority" => {
                    let raw = args
                        .next()
                        .ok_or_else(|| "missing value for --clock-priority".to_string())?;
                    cfg.clock_priority = raw
                        .parse()
                        .map_err(|_| format!("invalid priority (0-255) for --clock-priority: {raw}"))?;
                }
                "--device" | "-d" => {
                    let raw = args
                        .next()
                        .ok_or_else(|| "missing value for --device".to_string())?;
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Err("--device value cannot be empty".to_string());
                    }
                    cfg.device = Some(trimmed.to_string());
                }
                "--mode" => {
                    let raw = args
                        .next()
                        .ok_or_else(|| "missing value for --mode".to_string())?;
                    cfg.mode = match raw.to_ascii_lowercase().as_str() {
                        "exclusive" | "excl" => OutputMode::Exclusive,
                        "shared" => OutputMode::Shared,
                        _ => {
                            return Err(format!(
                                "invalid value for --mode: {raw} (expected 'exclusive' or 'shared')"
                            ));
                        }
                    };
                }
                "--list-devices" | "-l" => cfg.list_devices = true,
                "--no-mdns" => cfg.enable_mdns = false,
                "--help" | "-h" => cfg.show_help = true,
                other => return Err(format!("unknown argument: {other}")),
            }
        }
        Ok(cfg)
    }
}

fn format_device_list(devices: &[DeviceInfo]) -> String {
    if devices.is_empty() {
        return "No audio output devices found.\n".to_string();
    }
    let mut out = String::from("Available audio output devices:\n");
    for d in devices {
        let def = if d.is_default { " [default]" } else { "" };
        let excl = if d.supports_exclusive {
            "exclusive"
        } else {
            "shared"
        };
        out.push_str(&format!(
            "  {}  |  {}  |  {} ({}){}\n",
            d.id, d.name, d.backend, excl, def
        ));
    }
    out
}

fn print_usage() {
    println!(
        "Usage: retrono-bridge [OPTIONS]\n\
         \n\
         Options:\n\
           --name <name>              Friendly zone name (default: Retrono Bridge)\n\
           --id <id>                  Unique endpoint identifier\n\
           --bind <ip>                Interface IP to bind (default: 0.0.0.0)\n\
           --port <port>              ORAT TCP control port (default: 9410)\n\
           --audio-port <port>        ORAT UDP audio port (default: 9411)\n\
           --clock-priority <0-255>   Group clock priority (default: 50)\n\
           -d, --device <id>          Target output device id (e.g. hw:1,0)\n\
           --mode <exclusive|shared>  Default output mode (default: exclusive)\n\
           -l, --list-devices         List available output devices and exit\n\
           --no-mdns                  Disable mDNS advertisement\n\
           -h, --help                 Show this help message and exit"
    );
}

#[tokio::main]
async fn main() {
    let args = match BridgeArgs::parse_from(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("retrono-bridge: {err}\nRun with --help for usage.");
            std::process::exit(2);
        }
    };

    if args.show_help {
        print_usage();
        return;
    }

    if args.list_devices {
        let backend = retrono_audio::output::default_backend();
        match backend.list_devices() {
            Ok(devices) => print!("{}", format_device_list(&devices)),
            Err(err) => {
                eprintln!("retrono-bridge: failed to list devices: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    if let Some(ref requested) = args.device {
        if let Ok(devices) = retrono_audio::output::default_backend().list_devices() {
            if !devices.iter().any(|d| d.id == *requested) {
                eprintln!(
                    "retrono-bridge: note: device '{requested}' is not in enumerated list (will still attempt to open, e.g. custom PCM alias)"
                );
            }
        }
    }

    let name = args.name.clone();
    let mode_label = match args.mode {
        OutputMode::Exclusive => "exclusive",
        OutputMode::Shared => "shared",
    };
    let dev_label = args.device.clone().unwrap_or_else(|| "auto".into());
    let enable_mdns = args.enable_mdns;
    let cfg = OratEndpointConfig {
        id: args
            .id
            .unwrap_or_else(|| name.to_ascii_lowercase().replace(' ', "-")),
        name: name.clone(),
        control_bind: SocketAddr::new(args.bind, args.port),
        audio_bind: SocketAddr::new(args.bind, args.audio_port),
        clock_priority: args.clock_priority,
        enable_mdns,
        jitter_target_ms: 80,
        max_jitter_packets: 512,
        device_id: args.device,
        output_mode: args.mode,
    };

    match OratEndpointServer::start(cfg, Arc::new(retrono_audio::output::default_backend)).await {
        Ok(srv) => {
            println!(
                "retrono-bridge '{name}' listening on control={} audio={} mdns={enable_mdns} device={dev_label} mode={mode_label}",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_defaults_and_flags() {
        let def = BridgeArgs::parse_from(Vec::<&str>::new()).unwrap();
        assert_eq!(def.name, "Retrono Bridge");
        assert_eq!(def.device, None);
        assert_eq!(def.mode, OutputMode::Exclusive);
        assert!(!def.list_devices);

        let parsed = BridgeArgs::parse_from([
            "--name",
            "Pi DAC",
            "-d",
            "hw:1,0",
            "--mode",
            "shared",
            "--clock-priority",
            "90",
            "--no-mdns",
        ])
        .unwrap();
        assert_eq!(parsed.name, "Pi DAC");
        assert_eq!(parsed.device.as_deref(), Some("hw:1,0"));
        assert_eq!(parsed.mode, OutputMode::Shared);
        assert_eq!(parsed.clock_priority, 90);
        assert!(!parsed.enable_mdns);

        let list = BridgeArgs::parse_from(["--list-devices"]).unwrap();
        assert!(list.list_devices);
    }

    #[test]
    fn parse_rejects_invalid_values() {
        assert!(BridgeArgs::parse_from(["--mode", "invalid"]).is_err());
        assert!(BridgeArgs::parse_from(["--device"]).is_err());
        assert!(BridgeArgs::parse_from(["--device", "   "]).is_err());
        assert!(BridgeArgs::parse_from(["--bogus"]).is_err());
    }

    #[test]
    fn format_device_list_renders_entries() {
        let out = format_device_list(&[DeviceInfo {
            id: "hw:1,0".into(),
            name: "USB Audio DAC (hw:1,0)".into(),
            is_default: false,
            backend: "ALSA".into(),
            supports_exclusive: true,
            supports_control_panel: false,
        }]);
        assert!(out.contains("hw:1,0"));
        assert!(out.contains("USB Audio DAC"));
        assert!(out.contains("ALSA (exclusive)"));
        assert!(format_device_list(&[]).contains("No audio output devices found."));
    }
}
