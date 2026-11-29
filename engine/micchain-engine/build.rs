//! Compiles the small C shim that calls a plugin's `process` inside a
//! structured exception handler (`src/host/guard.c`). Rust has no `__try`.
//! Also embeds the engine's application manifest (`yap-engine.manifest`).

fn main() {
    println!("cargo:rerun-if-changed=src/host/guard.c");
    cc::Build::new()
        .file("src/host/guard.c")
        .warnings(true)
        .compile("yap_plugin_guard");

    println!("cargo:rerun-if-changed=yap-engine.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("yap-engine.manifest");
        println!("cargo:rustc-link-arg-bin=yap-engine=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=yap-engine=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
