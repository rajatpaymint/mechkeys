fn main() {
    // Windows: embed the app icon and the manifest (modern controls, DPI awareness).
    println!("cargo:rerun-if-changed=assets/windows");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        if let Err(e) = embed_resource::compile("assets/windows/mechkeys.rc", embed_resource::NONE).manifest_optional() {
            // Allows `cargo check --target x86_64-pc-windows-msvc` from macOS without rc.exe.
            println!("cargo:warning=Windows resources not embedded: {e}");
        }
    }
}
