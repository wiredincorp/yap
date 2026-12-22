//! Embeds the yap icon as resource 1, which GPUI loads for the window and
//! Windows shows for the executable, and the version Windows shows for it.

fn main() {
    println!("cargo:rerun-if-changed=yap-gpui.rc");
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = env!("CARGO_PKG_VERSION");
        let part =
            |name: &str| std::env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap_or_default();
        let numbers = format!("{},{},{},0", part("MAJOR"), part("MINOR"), part("PATCH"));
        embed_resource::compile(
            "yap-gpui.rc",
            [
                format!("YAP_NUMBERS={numbers}"),
                format!("YAP_VERSION=\"{version}\""),
            ],
        )
        .manifest_optional()
        .expect("compile the yap resources");
    }
}
