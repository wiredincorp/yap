//! The TC-Helicon GoXLR and GoXLR Mini: one mixer that Windows sees as many
//! devices.
//!
//! Apps play to its System, Game, Chat, Music or Sample channel. Each has a
//! fader of its own, and all of them come out of the same headphones. Of what
//! it offers for recording, only Chat Mic is a microphone: the others are
//! mixes of everything that plays.
//!
//! What is what is decided here and in the engine's `goxlr.rs`; keep the two
//! in step.

use crate::cables::split_name;
use crate::ipc::AudioDeviceInfo;

pub fn is_goxlr(device: &AudioDeviceInfo) -> bool {
    split_name(&device.name).1.to_lowercase().contains("goxlr")
}

/// Whether it records what the GoXLR plays and not just the mic. Told by the
/// names it has, so that a mic the user renamed stays a mic.
pub fn is_mix(device: &AudioDeviceInfo) -> bool {
    let label = split_name(&device.name).0.to_lowercase();
    device.flow == "capture"
        && is_goxlr(device)
        && (label.contains("stream mix") || label == "vod" || label == "sample")
}

/// The device called `label` on the same GoXLR as `device`.
fn beside<'a>(
    devices: &'a [AudioDeviceInfo],
    device: &AudioDeviceInfo,
    label: &str,
) -> Option<&'a AudioDeviceInfo> {
    let hardware = split_name(&device.name).1;
    devices.iter().filter(|d| d.flow == device.flow).find(|d| {
        let (other, other_hardware) = split_name(&d.name);
        is_goxlr(d)
            && other.eq_ignore_ascii_case(label)
            && other_hardware.eq_ignore_ascii_case(hardware)
    })
}

/// The mic of the GoXLR that `mix` belongs to.
pub fn mic<'a>(
    devices: &'a [AudioDeviceInfo],
    mix: &AudioDeviceInfo,
) -> Option<&'a AudioDeviceInfo> {
    beside(devices, mix, "Chat Mic")
}

/// Where a call goes that is to be heard where `output` is: on a GoXLR to
/// Chat, so that it keeps its own fader.
pub fn for_calls<'a>(
    devices: &'a [AudioDeviceInfo],
    output: &'a AudioDeviceInfo,
) -> &'a AudioDeviceInfo {
    beside(devices, output, "Chat").unwrap_or(output)
}

/// Where everything else goes when `output` is only the first one there is:
/// on a GoXLR to System, which is what its manual tells people to use.
pub fn for_everything<'a>(
    devices: &'a [AudioDeviceInfo],
    output: &'a AudioDeviceInfo,
) -> &'a AudioDeviceInfo {
    beside(devices, output, "System").unwrap_or(output)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn device(flow: &str, name: &str) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: format!("{flow}:{name}"),
            name: name.into(),
            flow: flow.into(),
            is_default: false,
        }
    }

    /// What Windows lists for a full-size GoXLR, in an order that helps no one.
    pub fn devices() -> Vec<AudioDeviceInfo> {
        let named = |flow, label: &str| device(flow, &format!("{label} (TC-HELICON GoXLR)"));
        let outputs = ["Chat", "Game", "Music", "Sample", "System"];
        let inputs = ["Broadcast Stream Mix", "Chat Mic", "Sample", "VOD"];
        let outputs = outputs.map(|label| named("render", label));
        let inputs = inputs.map(|label| named("capture", label));
        outputs.into_iter().chain(inputs).collect()
    }

    #[test]
    fn only_the_chat_mic_is_a_mic() {
        let mixes: Vec<String> = devices()
            .into_iter()
            .filter(is_mix)
            .map(|d| split_name(&d.name).0.to_owned())
            .collect();
        assert_eq!(mixes, ["Broadcast Stream Mix", "Sample", "VOD"]);
        assert!(is_mix(&device(
            "capture",
            "Stream Mix 2 (2- TC-Helicon GoXLR Mini)"
        )));
        // Renamed by the user, or of another maker.
        assert!(!is_mix(&device("capture", "My voice (TC-HELICON GoXLR)")));
        assert!(!is_mix(&device("capture", "Sample (EVO8)")));
    }

    #[test]
    fn calls_and_the_rest_have_their_own_channels() {
        let mut devices = devices();
        // A second one, which is listed first.
        devices.insert(0, device("render", "Chat (2- TC-HELICON GoXLR)"));
        let music = device("render", "Music (TC-HELICON GoXLR)");
        assert_eq!(for_calls(&devices, &music).name, "Chat (TC-HELICON GoXLR)");
        assert_eq!(
            for_everything(&devices, &music).name,
            "System (TC-HELICON GoXLR)"
        );
        // Any other device stays as it is.
        let speakers = device("render", "Speakers (Realtek(R) Audio)");
        assert_eq!(for_calls(&devices, &speakers).name, speakers.name);
    }
}
