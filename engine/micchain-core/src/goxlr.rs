//! The TC-Helicon GoXLR and GoXLR Mini: one mixer that Windows sees as many
//! devices.
//!
//! Apps play to its System, Game, Chat, Music or Sample channel. Each has a
//! fader of its own, and all of them come out of the same headphones. Of what
//! it offers for recording, only Chat Mic is a microphone: the others are
//! mixes of everything that plays.
//!
//! What is what is decided here and in the app's `goxlr.rs`; keep the two in
//! step.

use crate::cable::split_name;

/// Whether a Windows device name, such as "Chat (TC-HELICON GoXLR Mini)",
/// belongs to a GoXLR.
pub fn is_goxlr(name: &str) -> bool {
    split_name(name).1.to_lowercase().contains("goxlr")
}

/// Whether what plays to one of these playback devices comes out of the same
/// headphones as what plays to the other.
pub fn same_headphones(one: &str, other: &str) -> bool {
    is_goxlr(one) && split_name(one).1.eq_ignore_ascii_case(split_name(other).1)
}

/// Whether calls have a channel of their own, given the names of the devices
/// that Windows plays everything and calls to. On a GoXLR they usually do:
/// its manual makes Chat the default for calls, so that the call has its own
/// fader.
pub fn calls_apart(everything: Option<&str>, calls: Option<&str>) -> bool {
    calls.is_some_and(|calls| {
        is_goxlr(calls) && everything.is_none_or(|other| !other.eq_ignore_ascii_case(calls))
    })
}

/// The 0-based input of the GoXLR's ASIO driver that a recording device
/// starts at, in the order the channels have on USB. `None` for a name that
/// is not one of its own, as after the user renamed the device.
pub fn first_input(name: &str) -> Option<usize> {
    let (label, device) = split_name(name);
    let mini = device.to_lowercase().contains("mini");
    match label.to_lowercase().as_str() {
        "broadcast stream mix" => Some(0),
        "chat mic" => Some(2),
        "sample" if !mini => Some(4),
        "vod" => Some(if mini { 4 } else { 23 }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM: &str = "System (TC-HELICON GoXLR)";
    const CHAT: &str = "Chat (TC-HELICON GoXLR)";

    #[test]
    fn a_goxlr_is_known_by_its_device_name() {
        assert!(is_goxlr(SYSTEM));
        assert!(is_goxlr("Chat Mic (2- TC-Helicon GoXLR Mini)"));
        assert!(!is_goxlr("Speakers (Realtek(R) Audio)"));
        assert!(!is_goxlr("GoXLR notes (EVO8)"));
    }

    #[test]
    fn all_its_channels_share_the_headphones() {
        assert!(same_headphones(SYSTEM, "Music (TC-HELICON GoXLR)"));
        assert!(!same_headphones(SYSTEM, "Music (TC-HELICON GoXLR Mini)"));
        // Another interface's outputs can go to different speakers.
        assert!(!same_headphones("Main Output (EVO8)", "Line 3/4 (EVO8)"));
    }

    #[test]
    fn calls_on_a_channel_of_their_own_are_told_apart() {
        assert!(calls_apart(Some(SYSTEM), Some(CHAT)));
        assert!(calls_apart(None, Some(CHAT)));
        assert!(!calls_apart(Some(SYSTEM), Some(SYSTEM)));
        assert!(!calls_apart(Some(SYSTEM), None));
        assert!(!calls_apart(
            Some(SYSTEM),
            Some("Headset Earphone (Arctis 7)")
        ));
    }

    #[test]
    fn a_recording_device_has_its_place_in_the_driver() {
        assert_eq!(
            first_input("Broadcast Stream Mix (TC-HELICON GoXLR)"),
            Some(0)
        );
        assert_eq!(first_input("Chat Mic (TC-HELICON GoXLR Mini)"), Some(2));
        assert_eq!(first_input("Sample (TC-HELICON GoXLR)"), Some(4));
        assert_eq!(first_input("VOD (TC-HELICON GoXLR)"), Some(23));
        assert_eq!(first_input("VOD (TC-HELICON GoXLR Mini)"), Some(4));
        assert_eq!(first_input("My voice (TC-HELICON GoXLR)"), None);
    }
}
