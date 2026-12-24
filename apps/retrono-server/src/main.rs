#[tokio::main]
async fn main() {
    let _core = retrono_server::start_embedded();
    println!("retrono-server started (headless ORAT/SlimProto arrives in M6)");
    let _ = tokio::signal::ctrl_c().await;
}
