#[tokio::main]
async fn main() {
    let _transport = retrono_transport::TransportManager::new();
    println!("retrono-bridge started (ORAT endpoint arrives in M6)");
    let _ = tokio::signal::ctrl_c().await;
}
