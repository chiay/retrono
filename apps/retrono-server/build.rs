fn main() {
    println!("cargo:rerun-if-changed=../../packaging/assets/retrono-server.ico");

    #[cfg(target_os = "windows")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon_with_id("../../packaging/assets/retrono-server.ico", "1")
            .set("ProductName", "Retrono Server")
            .set(
                "FileDescription",
                "Retrono Server — Headless Music Library & Audio Core",
            )
            .set("OriginalFilename", "retrono-server.exe")
            .set("LegalCopyright", "Apache-2.0 — Retrono Open-Source Project")
            .compile()
            .expect("failed to embed Windows resources for retrono-server");
    }
}
