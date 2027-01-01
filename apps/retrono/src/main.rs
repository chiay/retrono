use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut remote: Option<String> = None;
    let mut auth_token: Option<String> = std::env::var("RETRONO_AUTH_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut data_dir: Option<PathBuf> = None;
    let mut portable = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--remote" if i + 1 < args.len() => {
                remote = Some(args[i + 1].clone());
                i += 1;
            }
            "--auth-token" if i + 1 < args.len() => {
                let tok = args[i + 1].trim().to_string();
                auth_token = (!tok.is_empty()).then_some(tok);
                i += 1;
            }
            "--data-dir" if i + 1 < args.len() => {
                data_dir = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            "--portable" => portable = true,
            _ => {}
        }
        i += 1;
    }

    let core = if let Some(addr) = remote {
        match retrono_server::connect_remote_with_auth(&addr, auth_token) {
            Ok(handle) => handle,
            Err(err) => {
                eprintln!("failed to connect to remote Retrono core ({addr}): {err}");
                std::process::exit(1);
            }
        }
    } else {
        let (resolved_dir, is_portable) = retrono_server::resolve_data_dir(data_dir, portable);
        retrono_server::start_embedded_with_options(resolved_dir, is_portable)
    };

    let shutdown_handle = core.clone();
    retrono_ui::run(core);
    shutdown_handle.shutdown_and_flush();
}
