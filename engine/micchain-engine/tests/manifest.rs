//! The engine docks plugin editors in yap's window as layered child windows,
//! which Windows allows only in a process whose manifest declares Windows 8
//! or later (`yap-engine.manifest`, embedded by `build.rs`). Without it the
//! editor silently falls back to an ordinary child hidden under WinUI.

#[cfg(target_env = "msvc")]
#[test]
fn the_engine_embeds_a_windows_8_or_later_manifest() {
    let binary = std::fs::read(env!("CARGO_BIN_EXE_yap-engine")).expect("read yap-engine.exe");
    let declares = |id: &str| binary.windows(id.len()).any(|bytes| bytes == id.as_bytes());
    for (os, id) in [
        ("Windows 8", "{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}"),
        (
            "Windows 10 and 11",
            "{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}",
        ),
    ] {
        assert!(
            declares(id),
            "yap-engine.exe does not declare {os} support ({id})"
        );
    }
}
