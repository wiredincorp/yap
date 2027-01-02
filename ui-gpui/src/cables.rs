//! The virtual microphone: a virtual audio cable yap plays into, which other
//! apps pick as their microphone. Pure logic, from the engine's device list.

use crate::goxlr;
use crate::ipc::AudioDeviceInfo;

#[derive(Debug, Clone, PartialEq)]
pub struct Cable {
    pub name: String,
    /// The playback side yap sends to.
    pub playback_id: String,
    /// The recording side other apps listen to.
    pub recording_id: String,
    pub recording_name: String,
}

/// Whether a device is a plain loopback cable. VoiceMeeter is not: it passes
/// sound only while its own app runs.
fn is_cable(device: &str) -> bool {
    let device = device.to_lowercase();
    if device.contains("voicemeeter") {
        return false;
    }
    device.contains("steam streaming microphone")
        || (device.contains("vb-audio") && device.contains("cable"))
        || device.contains("virtual audio cable")
        || device.contains("virtual cable")
        // yap's own driver, which is not released yet.
        || device.contains("yap virtual")
}

/// Splits "Speakers (Steam Streaming Microphone)" into label and device.
pub fn split_name(name: &str) -> (&str, &str) {
    let name = name.trim();
    if name.ends_with(')') {
        let mut depth = 0;
        for (index, c) in name.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' => {
                    depth -= 1;
                    if depth == 0 {
                        return (
                            name[..index].trim_end(),
                            name[index + 1..name.len() - 1].trim(),
                        );
                    }
                }
                _ => {}
            }
        }
    }
    (name, "")
}

pub fn is_cable_endpoint(device: &AudioDeviceInfo) -> bool {
    is_cable(split_name(&device.name).1)
}

/// Whether sound played here is not heard: a virtual cable, or an audio
/// interface's own loop-back output.
pub fn is_silent(device: &AudioDeviceInfo) -> bool {
    let label = split_name(&device.name).0.to_lowercase();
    is_cable_endpoint(device) || label.contains("loop-back") || label.contains("loopback")
}

/// The way what Windows plays takes through the headphone effects.
#[derive(Debug, Clone)]
pub struct Route {
    /// Where Windows plays to instead, unheard, for yap to pick up.
    pub carrier: AudioDeviceInfo,
    pub headphones: AudioDeviceInfo,
}

/// Why there is no route: every cable there is carries the microphone.
pub const NO_CARRIER: &str = "Needs a virtual cable that your mic doesn’t use";

/// Works the route out from what was chosen before, as far as that can work.
/// `microphone`: the output other apps hear as the user's voice, which music
/// must stay out of.
pub fn headphone_route(
    devices: &[AudioDeviceInfo],
    carrier: Option<&str>,
    headphones: Option<&str>,
    microphone: Option<&str>,
) -> Result<Route, &'static str> {
    let same =
        |d: &AudioDeviceInfo, id: Option<&str>| id.is_some_and(|id| d.id.eq_ignore_ascii_case(id));
    let outputs = || {
        devices
            .iter()
            .filter(|d| d.flow == "render" && !same(d, microphone))
    };
    let heard = || outputs().filter(|d| !is_silent(d));
    let headphones = heard()
        .find(|d| same(d, headphones))
        .or_else(|| heard().find(|d| d.is_default))
        .or_else(|| heard().next().map(|d| goxlr::for_everything(devices, d)))
        .ok_or("Connect your headphones")?;
    let carrier = outputs()
        .filter(|d| d.id != headphones.id)
        .find(|d| same(d, carrier))
        .or_else(|| outputs().find(|d| is_cable_endpoint(d)))
        .or_else(|| outputs().find(|d| is_silent(d)))
        .ok_or(NO_CARRIER)?;
    Ok(Route {
        carrier: carrier.clone(),
        headphones: headphones.clone(),
    })
}

pub fn find(devices: &[AudioDeviceInfo]) -> Vec<Cable> {
    let sides = |flow: &str| -> Vec<&AudioDeviceInfo> {
        devices
            .iter()
            .filter(|d| d.flow == flow && is_cable_endpoint(d))
            .collect()
    };
    let (playback, recording) = (sides("render"), sides("capture"));
    let mut cables = Vec::new();
    for side in &playback {
        let (label, device) = split_name(&side.name);
        let same = |d: &&&AudioDeviceInfo| split_name(&d.name).1.eq_ignore_ascii_case(device);
        // VB-CABLE has a second playback side for 16 channels, into the same
        // recording side: the plain one is the one to use.
        let wide = |d: &AudioDeviceInfo| split_name(&d.name).0.to_lowercase().contains("16 ch");
        if wide(side) && playback.iter().filter(same).any(|d| !wide(d)) {
            continue;
        }
        let sides = playback.iter().filter(same).filter(|d| !wide(d)).count();
        let single = recording.iter().filter(same).count() == 1;
        let alone = single && sides <= 1;
        // Several lines on one device ("Line 1", "Line 2") pair by label.
        let other = recording
            .iter()
            .filter(same)
            .find(|d| alone || split_name(&d.name).0.eq_ignore_ascii_case(label));
        if let Some(other) = other {
            cables.push(Cable {
                name: if alone {
                    device.to_owned()
                } else {
                    format!("{device} · {label}")
                },
                playback_id: side.id.clone(),
                recording_id: other.id.clone(),
                recording_name: other.name.clone(),
            });
        }
    }
    cables
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(flow: &str, name: &str) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: format!("{flow}:{name}"),
            name: name.into(),
            flow: flow.into(),
            is_default: false,
        }
    }

    #[test]
    fn finds_a_way_through_the_headphone_effects() {
        let mut main = device("render", "Main Output 1/2 (2- Audient EVO8)");
        main.is_default = true;
        let back = device("render", "Loop-back 1/2 (2- Audient EVO8)");
        let steam = device("render", "Speakers (Steam Streaming Microphone)");
        let line = device("render", "Line 3/4 (2- Audient EVO8)");
        let all = [back.clone(), main.clone(), steam.clone(), line.clone()];
        let route = |carrier: Option<&str>, to: Option<&str>, mic: Option<&str>| {
            headphone_route(&all, carrier, to, mic).map(|r| (r.carrier.name, r.headphones.name))
        };
        let good = Ok((back.name.clone(), main.name.clone()));
        // The mic has the cable, so the interface's loop-back is what is left.
        assert_eq!(route(None, None, Some(&steam.id)), good);
        // Headphones cannot be an output nobody hears.
        assert_eq!(route(None, Some(&back.id), Some(&steam.id)), good);
        // What was chosen stays when it works.
        assert_eq!(
            route(Some(&back.id), Some(&line.id), Some(&steam.id)),
            Ok((back.name.clone(), line.name))
        );
        assert_eq!(route(Some(&main.id), Some(&main.id), Some(&steam.id)), good);
        assert_eq!(
            route(None, None, None),
            Ok((steam.name.clone(), main.name.clone()))
        );
        // Never the cable the microphone uses.
        assert!(headphone_route(&[main, steam.clone()], None, None, Some(&steam.id)).is_err());
        assert!(headphone_route(&[steam], None, None, None).is_err());
    }

    #[test]
    fn pairs_both_sides_of_each_cable() {
        let cables = find(&[
            device("render", "Speakers (Steam Streaming Microphone)"),
            device("capture", "Microphone (Steam Streaming Microphone)"),
            device("render", "Speakers (Realtek(R) Audio)"),
            device("render", "Speakers (VB-Audio VoiceMeeter VAIO)"),
            device("render", "Line 1 (Virtual Audio Cable)"),
            device("render", "Line 2 (Virtual Audio Cable)"),
            device("capture", "Line 2 (Virtual Audio Cable)"),
        ]);
        let names: Vec<&str> = cables.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            ["Steam Streaming Microphone", "Virtual Audio Cable · Line 2"]
        );
        assert_eq!(
            cables[0].recording_name,
            "Microphone (Steam Streaming Microphone)"
        );
        // As VB-CABLE installs since 2024, and as yap's own driver will.
        let cables = find(&[
            device("render", "CABLE In 16 Ch (VB-Audio Virtual Cable)"),
            device("render", "CABLE Input (VB-Audio Virtual Cable)"),
            device("capture", "CABLE Output (VB-Audio Virtual Cable)"),
            device("render", "yap Send (yap Virtual Audio)"),
            device("capture", "yap Virtual Mic (yap Virtual Audio)"),
        ]);
        let found: Vec<_> = cables
            .iter()
            .map(|c| (c.name.as_str(), c.playback_id.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "VB-Audio Virtual Cable",
                    "render:CABLE Input (VB-Audio Virtual Cable)"
                ),
                ("yap Virtual Audio", "render:yap Send (yap Virtual Audio)"),
            ]
        );
        assert_eq!(
            split_name("Speakers (Realtek(R) Audio)"),
            ("Speakers", "Realtek(R) Audio")
        );
    }
}
