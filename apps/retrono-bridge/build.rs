fn main() {
    println!("cargo:rerun-if-changed=../../packaging/assets/retrono-bridge.ico");

    #[cfg(target_os = "windows")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon_with_id("../../packaging/assets/retrono-bridge.ico", "1")
            .set("ProductName", "Retrono Bridge")
            .set(
                "FileDescription",
                "Retrono Bridge — Headless Network Audio Endpoint",
            )
            .set("OriginalFilename", "retrono-bridge.exe")
            .set("LegalCopyright", "Apache-2.0 — Retrono Open-Source Project")
            .compile()
            .expect("failed to embed Windows resources for retrono-bridge");
    }
}
