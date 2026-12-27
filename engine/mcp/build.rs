//! Embeds `yap-mcp.manifest`.

fn main() {
    println!("cargo:rerun-if-changed=yap-mcp.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("yap-mcp.manifest");
        // Everything linked here calls TaskDialogIndirect, tests too.
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    }
}
