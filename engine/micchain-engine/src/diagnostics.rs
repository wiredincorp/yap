//! "Copy diagnostics": a plain-text description of the audio setup for a bug
//! report. It holds devices, formats, the buffer plan, counters and the
//! plugin list. It holds no audio and no plugin state, and it is only handed
//! to the client that asked; nothing is sent anywhere. The user's profile
//! folder is shortened to `%USERPROFILE%` so the text can be pasted publicly.

use std::fmt::Write as _;

use micchain_core::devices::{AudioDevice, DataFlow};
use micchain_core::dsp::InputChannels;
use micchain_core::passthrough::{PassthroughStats, StreamInfo};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::core::HSTRING;

use crate::audio::AudioState;
use crate::compat::CompatRecord;

/// Everything the report is made from.
pub struct Snapshot<'a> {
    pub engine_version: &'a str,
    /// "Windows 11 Pro 24H2 (build 26100.2605)", when it could be read.
    pub windows: Option<String>,
    pub devices: Result<&'a [AudioDevice], String>,
    pub state: &'a AudioState,
    pub stats: Option<&'a PassthroughStats>,
    pub plugins: &'a [CompatRecord],
    /// The user's profile folder, replaced by `%USERPROFILE%` in the text.
    pub profile: Option<String>,
}

pub fn report(snapshot: &Snapshot) -> String {
    let mut out = String::new();
    let state = snapshot.state;
    let settings = &state.settings;
    let _ = writeln!(out, "yap diagnostics");
    let _ = writeln!(
        out,
        "Engine {} · {}",
        snapshot.engine_version,
        snapshot
            .windows
            .as_deref()
            .unwrap_or("Windows version unknown")
    );
    let _ = writeln!(
        out,
        "No audio is included, and nothing was sent anywhere: this text exists only where you paste it."
    );

    let _ = writeln!(out, "\nAudio");
    let status = serde_json::to_value(state.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let _ = writeln!(out, "  Status: {status}");
    if let Some(error) = &state.error {
        let _ = writeln!(out, "  Error: {error}");
    }
    if let Some(error) = &state.monitor_error {
        let _ = writeln!(out, "  Monitor error: {error}");
    }
    for fallback in &state.device_fallbacks {
        let _ = writeln!(out, "  Fallback ({}): {}", fallback.role, fallback.message);
    }
    let engine = settings.engine();
    let _ = writeln!(
        out,
        "  Options: {} preset · low latency {} · ASIO {} · exclusive input {} · exclusive output {} · margin {} ms · cable delay {}",
        format!("{:?}", settings.preset()).to_lowercase(),
        yes(engine.low_latency),
        yes(engine.asio),
        yes(engine.exclusive_capture),
        yes(engine.exclusive_render),
        engine.margin_ms,
        format!("{:?}", engine.cable_delay).to_lowercase(),
    );
    let _ = writeln!(
        out,
        "  Saved input: {} · {}",
        saved(
            settings.capture_device_name.as_deref(),
            settings.capture_device_id.as_deref()
        ),
        match settings.input_channels() {
            InputChannels::Single(channel) => format!("mono from input {}", channel + 1),
            InputChannels::Mix => "mono, inputs 1 and 2 mixed".to_owned(),
            InputChannels::Stereo => "stereo".to_owned(),
        }
    );
    let _ = writeln!(
        out,
        "  Saved output: {}",
        saved(
            settings.render_device_name.as_deref(),
            settings.render_device_id.as_deref()
        )
    );
    let _ = writeln!(
        out,
        "  Monitor: {}{}",
        if settings.monitor_enabled {
            "on, "
        } else {
            "off, "
        },
        saved(
            settings.monitor_device_name.as_deref(),
            settings.monitor_device_id.as_deref()
        )
    );
    let _ = writeln!(
        out,
        "  Gain {} dB · muted {}",
        settings.gain_db,
        yes(settings.muted)
    );
    let lock = &state.gain_lock;
    if settings.gain_lock || lock.device_id.is_some() {
        let held = lock
            .level
            .or(settings.gain_lock_level.as_ref().map(|held| held.level))
            .map_or_else(
                || "level not read yet".to_owned(),
                |level| format!("holding {:.0}%", level * 100.0),
            );
        let _ = writeln!(
            out,
            "  Gain lock: {} · {held} · put back {} times",
            if lock.device_id.is_some() {
                "on"
            } else {
                "on, not running"
            },
            lock.restores
        );
        if let Some(error) = &lock.error {
            let _ = writeln!(out, "  Gain lock error: {error}");
        }
    }
    let headphones = &settings.headphones;
    // The headphone path never follows a default device.
    let chosen = |name: Option<&str>, id: Option<&str>| {
        id.map_or_else(|| "not chosen".to_owned(), |_| saved(name, id))
    };
    let _ = writeln!(
        out,
        "  Headphones: {}{} -> {} · {} effects · gain {} dB",
        if headphones.enabled { "on, " } else { "off, " },
        chosen(
            headphones.source_device_name.as_deref(),
            headphones.source_device_id.as_deref()
        ),
        chosen(
            headphones.output_device_name.as_deref(),
            headphones.output_device_id.as_deref()
        ),
        headphones.chain.effects.len(),
        headphones.gain_db,
    );
    if let Some(error) = &state.headphones.error {
        let _ = writeln!(out, "  Headphones error: {error}");
    }

    if let Some(streams) = &state.streams {
        let rate = streams.sample_rate;
        let _ = writeln!(out, "\nBuffer plan");
        let _ = writeln!(
            out,
            "  Path: {} Hz, start-up buffer {} frames ({})",
            rate,
            streams.target_buffer_frames,
            ms(streams.target_buffer_frames, rate)
        );
        stream_line(&mut out, "Input", &streams.capture);
        stream_line(&mut out, "Output", &streams.render);
    }

    if let Some(stats) = snapshot.stats {
        let _ = writeln!(out, "\nCounters since audio started");
        let _ = writeln!(
            out,
            "  Underruns {} ({} frames) · capture glitches {} · dropped frames {}",
            stats.underruns, stats.underrun_frames, stats.capture_glitches, stats.dropped_frames
        );
        let _ = writeln!(
            out,
            "  Captured {} frames · played {} · buffered now {} · output buffer {}",
            stats.capture_frames,
            stats.render_frames,
            stats.buffered_frames,
            stats.render_padding_frames
        );
        let _ = writeln!(
            out,
            "  Latency {:.1} ms ({}) · input part {:.1} ms · output part {:.1} ms · chain updates {}",
            stats.latency_ms,
            if stats.latency_measured {
                "measured"
            } else {
                "estimated"
            },
            stats.input_ms,
            stats.output_ms,
            stats.chain_updates
        );
    }

    let _ = writeln!(out, "\nDevices (* default, c communications default)");
    match &snapshot.devices {
        Err(error) => {
            let _ = writeln!(out, "  Could not list devices: {error}");
        }
        Ok(devices) => {
            for flow in [DataFlow::Capture, DataFlow::Render] {
                for device in devices.iter().filter(|d| d.flow == flow) {
                    device_line(&mut out, device);
                }
            }
        }
    }

    let _ = writeln!(
        out,
        "\nEffects chain{}",
        if settings.chain.bypassed {
            " (bypassed)"
        } else {
            ""
        }
    );
    if settings.chain.effects.is_empty() {
        let _ = writeln!(out, "  (empty)");
    }
    for (index, effect) in settings.chain.effects.iter().enumerate() {
        let kind = serde_json::to_value(effect.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let off = if effect.enabled { "" } else { " (off)" };
        match &effect.plugin {
            Some(plugin) => {
                let status = state.plugins.iter().find(|p| p.id == plugin.id);
                let detail = match status {
                    Some(s) if s.quarantined => {
                        format!("quarantined: {}", s.error.as_deref().unwrap_or(""))
                    }
                    Some(s) if !s.loaded => {
                        format!("not loaded: {}", s.error.as_deref().unwrap_or(""))
                    }
                    Some(s) => format!("loaded, {} samples latency", s.latency_samples),
                    None => "not loaded".to_owned(),
                };
                let _ = writeln!(
                    out,
                    "  {}. {} ({}){off} · {detail} · {}",
                    index + 1,
                    plugin.name,
                    plugin.vendor,
                    plugin.path
                );
            }
            None => {
                let noise = effect.kind == micchain_core::chain::EffectKind::NoiseSuppression;
                let inline = if noise && effect.high_quality {
                    " · high quality (DeepFilterNet), about 55 ms delay"
                } else if noise && effect.inline {
                    " · inline, about 20 ms delay"
                } else {
                    ""
                };
                let _ = writeln!(out, "  {}. {kind}{off}{inline}", index + 1);
            }
        }
    }
    if let Some(reason) = &state.plugins_suspended {
        let _ = writeln!(out, "  Plugins paused: {reason}");
    }

    let _ = writeln!(out, "\nPlugins as first loaded");
    if snapshot.plugins.is_empty() {
        let _ = writeln!(out, "  (none yet)");
    }
    for record in snapshot.plugins {
        let _ = writeln!(
            out,
            "  {} ({}) · {} · engine {}",
            record.name,
            record.vendor,
            record.summary(),
            record.engine_version
        );
    }

    match snapshot.profile.as_deref().filter(|p| p.len() > 3) {
        Some(profile) => out.replace(profile, "%USERPROFILE%"),
        None => out,
    }
}

fn yes(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

fn saved(name: Option<&str>, id: Option<&str>) -> String {
    match (name, id) {
        (_, None) => "Windows default".to_owned(),
        (Some(name), Some(id)) => format!("{name} [{id}]"),
        (None, Some(id)) => format!("[{id}]"),
    }
}

fn ms(frames: u32, rate: u32) -> String {
    if rate == 0 {
        return "? ms".to_owned();
    }
    format!("{:.1} ms", f64::from(frames) * 1000.0 / f64::from(rate))
}

fn stream_line(out: &mut String, what: &str, stream: &StreamInfo) {
    let mut notes = Vec::new();
    notes.push(
        if stream.exclusive {
            "exclusive"
        } else {
            "shared"
        }
        .to_owned(),
    );
    notes.push(
        if stream.native_format {
            "native format"
        } else {
            "converted by Windows"
        }
        .to_owned(),
    );
    if let Some(driver) = &stream.asio_driver {
        notes.push(format!("ASIO {driver}"));
    }
    if let Some(buffer) = &stream.asio_buffer {
        notes.push(format!(
            "ASIO buffer {:?} {} (driver {}/{}/{}, step {})",
            buffer.choice,
            buffer.frames,
            buffer.min,
            buffer.preferred,
            buffer.max,
            buffer.granularity
        ));
    }
    if let Some(reason) = &stream.asio_fallback {
        notes.push(format!("ASIO not used: {reason}"));
    }
    if let Some(reason) = &stream.exclusive_fallback {
        notes.push(format!("not exclusive: {reason}"));
    }
    if stream.cable_recording.is_some() {
        notes.push("virtual cable".to_owned());
    }
    let _ = writeln!(
        out,
        "  {what}: {} [{}] · {} Hz, {} ch · period {} frames ({}) · buffer {} frames · Windows latency {:.1} ms · {}",
        stream.device_name,
        stream.device_id,
        stream.sample_rate,
        stream.channels,
        stream.period_frames,
        ms(stream.period_frames, stream.sample_rate),
        stream.buffer_frames,
        stream.stream_latency_ms,
        notes.join(" · ")
    );
}

fn device_line(out: &mut String, device: &AudioDevice) {
    let flow = match device.flow {
        DataFlow::Capture => "in ",
        DataFlow::Render => "out",
    };
    let marks = format!(
        "{}{}",
        if device.is_default { "*" } else { " " },
        if device.is_default_communications {
            "c"
        } else {
            " "
        }
    );
    let format = device.mix_format.as_ref().map_or_else(
        || "format unknown (in exclusive use?)".to_owned(),
        |f| {
            format!(
                "{} Hz, {} ch, {}-bit{}",
                f.sample_rate,
                f.channels,
                f.bits_per_sample,
                if f.float { " float" } else { "" }
            )
        },
    );
    let period = device.shared_period.as_ref().map_or_else(String::new, |p| {
        format!(
            " · shared period min {} / default {} frames",
            p.min_frames, p.default_frames
        )
    });
    let _ = writeln!(
        out,
        "  {flow} {marks} {} [{}] · {format}{period}",
        device.name, device.id
    );
}

/// The Windows edition, release and build, from the registry.
pub fn windows_version() -> Option<String> {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let product = registry_string(key, "ProductName")?;
    let release = registry_string(key, "DisplayVersion").unwrap_or_default();
    let build = registry_string(key, "CurrentBuild").unwrap_or_default();
    let revision = registry_dword(key, "UBR");
    // Windows 11 still says "Windows 10" in ProductName.
    let product = match build.parse::<u32>() {
        Ok(number) if number >= 22_000 => product.replace("Windows 10", "Windows 11"),
        _ => product,
    };
    Some(match revision {
        Some(revision) => format!("{product} {release} (build {build}.{revision})"),
        None => format!("{product} {release} (build {build})"),
    })
}

fn registry_string(key: &str, value: &str) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: the buffer and its size in bytes are passed together.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if result.is_err() {
        return None;
    }
    let length = (size as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..length]);
    Some(text.trim_end_matches('\0').to_owned())
}

fn registry_dword(key: &str, value: &str) -> Option<u32> {
    let mut data = 0u32;
    let mut size = 4u32;
    // SAFETY: a DWORD and its size are passed together.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut size),
        )
    };
    result.is_ok().then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioStatus;
    use crate::audio::reconnect::DeviceFallback;
    use crate::settings::AudioSettings;
    use micchain_core::devices::MixFormat;

    fn state() -> AudioState {
        AudioState {
            status: AudioStatus::Running,
            error: None,
            settings: AudioSettings {
                capture_device_id: Some("{focusrite}".into()),
                capture_device_name: Some("Analogue 1 + 2 (Focusrite USB Audio)".into()),
                capture_channel: Some(0),
                ..AudioSettings::default()
            },
            streams: None,
            monitor_error: None,
            monitor_device: None,
            plugins: Vec::new(),
            plugins_suspended: None,
            plugin_latency_samples: 0,
            effect_latency_samples: 0,
            device_fallbacks: vec![DeviceFallback::new(
                "capture",
                Some("Analogue 1 + 2 (Focusrite USB Audio)"),
                None,
            )],
            headphones: crate::audio::HeadphoneState {
                status: AudioStatus::Stopped,
                error: None,
                streams: None,
            },
            gain_lock: crate::audio::GainLockState::default(),
        }
    }

    #[test]
    fn the_report_lists_devices_settings_and_fallbacks_without_the_profile_path() {
        let devices = [AudioDevice {
            id: "{evo}".into(),
            name: "Mic | Line 1/2 (Audient EVO8)".into(),
            flow: DataFlow::Capture,
            is_default: true,
            is_default_communications: false,
            mix_format: Some(MixFormat {
                sample_rate: 96_000,
                channels: 2,
                bits_per_sample: 32,
                float: true,
            }),
            shared_period: None,
        }];
        let record = CompatRecord {
            path: r"C:\Users\someone\VST3\Thing.vst3".into(),
            class_id: "AB".into(),
            name: "Thing".into(),
            vendor: "Maker".into(),
            module: "1|2".into(),
            first_loaded: 0,
            engine_version: "1.0.0".into(),
            load_ms: 12,
            probe_ms: None,
            layout: "mono".into(),
            latency_samples: Some(0),
            latency_rate: Some(48_000),
            editor: None,
        };
        let mut state = state();
        state.settings.chain = serde_json::from_value(serde_json::json!({
            "bypassed": false,
            "effects": [
                { "kind": "highPass" },
                { "kind": "plugin", "plugin": {
                    "id": "p1", "path": r"C:\Users\someone\VST3\Thing.vst3",
                    "classId": "AB", "name": "Thing", "vendor": "Maker"
                } }
            ]
        }))
        .unwrap();
        let text = report(&Snapshot {
            engine_version: "1.2.3",
            windows: Some("Windows 11 Pro 24H2 (build 26100.1)".into()),
            devices: Ok(&devices),
            state: &state,
            stats: None,
            plugins: &[record],
            profile: Some(r"C:\Users\someone".into()),
        });
        assert!(text.contains("Engine 1.2.3 · Windows 11 Pro"), "{text}");
        assert!(
            text.contains(
                "in  *  Mic | Line 1/2 (Audient EVO8) [{evo}] · 96000 Hz, 2 ch, 32-bit float"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "Saved input: Analogue 1 + 2 (Focusrite USB Audio) [{focusrite}] · mono from input 1"
            ),
            "{text}"
        );
        assert!(text.contains("Fallback (capture):"), "{text}");
        assert!(!text.contains("Gain lock"), "off: not mentioned\n{text}");
        assert!(text.contains("  1. highPass\n"), "{text}");
        assert!(
            text.contains(r"2. Thing (Maker) · not loaded · %USERPROFILE%\VST3\Thing.vst3"),
            "{text}"
        );
        assert!(
            text.contains(
                "Thing (Maker) · loaded in 12 ms · no latency · mono · editor not opened yet"
            ),
            "{text}"
        );
        assert!(!text.contains("someone"), "{text}");
        assert!(text.contains("No audio is included"));
    }

    #[test]
    fn the_report_says_what_the_gain_lock_holds() {
        let mut state = state();
        state.settings.gain_lock = true;
        state.gain_lock = crate::audio::GainLockState {
            device_id: Some("{focusrite}".into()),
            level: Some(0.72),
            restores: 3,
            last_restored_from: Some(0.4),
            error: Some("could not set the input's level".into()),
        };
        let text = report(&Snapshot {
            engine_version: "1.2.3",
            windows: None,
            devices: Ok(&[]),
            state: &state,
            stats: None,
            plugins: &[],
            profile: None,
        });
        assert!(
            text.contains("Gain lock: on · holding 72% · put back 3 times"),
            "{text}"
        );
        assert!(
            text.contains("Gain lock error: could not set the input's level"),
            "{text}"
        );
    }

    #[test]
    fn the_windows_version_is_read() {
        let version = windows_version().expect("the registry has a product name");
        assert!(version.starts_with("Windows"), "{version}");
    }
}
