use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut remote: Option<String> = None;
    let mut data_dir: Option<PathBuf> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--remote" if i + 1 < args.len() => {
                remote = Some(args[i + 1].clone());
                i += 1;
            }
            "--data-dir" if i + 1 < args.len() => {
                data_dir = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }

    let core = if let Some(addr) = remote {
        match retrono_server::connect_remote(&addr) {
            Ok(handle) => handle,
            Err(err) => {
                eprintln!("failed to connect to remote Retrono core ({addr}): {err}");
                std::process::exit(1);
            }
        }
    } else if let Some(dir) = data_dir {
        retrono_server::start_embedded_in(dir)
    } else {
        retrono_server::start_embedded()
    };

    retrono_ui::run(core);
}
