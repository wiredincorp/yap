//! Virtual cables: what yap plays into one side comes out of the other, which
//! other apps record as their microphone.
//!
//! A cable's own playback clock says little about when the audio reaches the
//! other side. On the Steam cable it is about 17 ms late when yap starts
//! playing before anything records the cable, and about 8 ms early when an
//! app was already recording. The delay to a cable is therefore estimated
//! from the cable's period, or measured from its recording side (see
//! [`crate::cable_meter`]).
//!
//! Which endpoints form a cable is decided here and in the app's `cables.rs`;
//! keep the two in step. Setting a cable up is in [`crate::cable_setup`].

use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

use crate::com::{endpoint_id, friendly_name};

/// How the delay to a virtual cable is worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CableDelay {
    /// The cable is counted as one of its periods: what it adds when yap
    /// starts playing before an app records it, the usual order.
    #[default]
    Estimate,
    /// yap records the cable's recording side and finds its own output there.
    /// Only updates while there is sound; the estimate stands in until then.
    Measure,
}

/// Whether a Windows device name belongs to a plain loopback cable. Mixers
/// such as VoiceMeeter are left out: they pass sound only while their own app
/// runs and is routed.
pub fn is_cable_device(device: &str) -> bool {
    let device = device.to_lowercase();
    if device.contains("steam streaming microphone") {
        return true;
    }
    if device.contains("voicemeeter") {
        return false;
    }
    (device.contains("vb-audio") && device.contains("cable"))
        || device.contains("virtual audio cable")
        || device.contains("virtual cable")
        // yap's own driver (driver/), which is not released yet.
        || device.contains("yap virtual")
}

/// Whether the cable hands sound across as it is, so its two sides need the
/// same format. Steam's also moves sound only every 10 ms.
pub fn copies_raw(device: &str) -> bool {
    device
        .to_ascii_lowercase()
        .contains("steam streaming microphone")
}

/// Splits "Speakers (Steam Streaming Microphone)" into its endpoint label and
/// device name. A name without a device in brackets has an empty device.
pub fn split_name(name: &str) -> (&str, &str) {
    let name = name.trim();
    let Some(inner) = name.strip_suffix(')') else {
        return (name, "");
    };
    let mut depth = 1;
    for (at, c) in inner.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' => {
                depth -= 1;
                if depth == 0 {
                    return (inner[..at].trim_end(), inner[at + 1..].trim());
                }
            }
            _ => {}
        }
    }
    (name, "")
}

/// The recording endpoint of the cable whose playback endpoint is named
/// `playback`, among `recordings` as `(id, name)`.
pub fn recording_side<'a>(playback: &str, recordings: &'a [(String, String)]) -> Option<&'a str> {
    let (label, device) = split_name(playback);
    if device.is_empty() || !is_cable_device(device) {
        return None;
    }
    let same_device: Vec<_> = recordings
        .iter()
        .filter(|(_, name)| split_name(name).1.eq_ignore_ascii_case(device))
        .collect();
    match same_device.as_slice() {
        [(id, _)] => Some(id),
        // Several lines on one device ("Line 1", "Line 2"): the labels match.
        many => many
            .iter()
            .find(|(_, name)| split_name(name).0.eq_ignore_ascii_case(label))
            .map(|(id, _)| id.as_str()),
    }
}

/// The recording endpoint of the cable `playback` belongs to, if it is one.
/// COM must be initialized on the calling thread.
pub(crate) fn find_recording_side(playback: &str) -> Option<String> {
    // SAFETY: COM calls on a thread with COM initialized; every object is
    // used and released on this thread.
    let recordings: Vec<(String, String)> = unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let collection = enumerator
            .EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
            .ok()?;
        (0..collection.GetCount().ok()?)
            .filter_map(|index| {
                let device = collection.Item(index).ok()?;
                Some((endpoint_id(&device)?, friendly_name(&device)?))
            })
            .collect()
    };
    recording_side(playback, &recordings).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoints(names: &[(&str, &str)]) -> Vec<(String, String)> {
        names
            .iter()
            .map(|(id, name)| ((*id).to_owned(), (*name).to_owned()))
            .collect()
    }

    #[test]
    fn names_split_at_the_outer_brackets() {
        assert_eq!(
            split_name("Speakers (Steam Streaming Microphone)"),
            ("Speakers", "Steam Streaming Microphone")
        );
        assert_eq!(
            split_name("CABLE Input (VB-Audio Virtual Cable (x64))"),
            ("CABLE Input", "VB-Audio Virtual Cable (x64)")
        );
        assert_eq!(split_name("Speakers"), ("Speakers", ""));
    }

    #[test]
    fn cables_pair_by_device_and_then_by_line() {
        let recordings = endpoints(&[
            ("mic", "Microphone (Steam Streaming Microphone)"),
            ("evo", "Mic | Line 1 (Audient EVO8)"),
            ("vac1", "Line 1 (Virtual Audio Cable)"),
            ("vac2", "Line 2 (Virtual Audio Cable)"),
        ]);
        let side = |name| recording_side(name, &recordings);
        assert_eq!(side("Speakers (Steam Streaming Microphone)"), Some("mic"));
        assert_eq!(side("Line 2 (Virtual Audio Cable)"), Some("vac2"));
        assert_eq!(side("Main Output 1/2 (Audient EVO8)"), None);
        // Steam's other device stays silent on its recording side.
        assert_eq!(side("Speakers (Steam Streaming Speakers)"), None);
        assert_eq!(side("VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)"), None);
        // VB-CABLE has had two playback sides and one recording side since 2024.
        let recordings = endpoints(&[
            ("vb", "CABLE Output (VB-Audio Virtual Cable)"),
            ("yap", "yap Virtual Mic (yap Virtual Audio)"),
        ]);
        let side = |name| recording_side(name, &recordings);
        assert_eq!(side("CABLE Input (VB-Audio Virtual Cable)"), Some("vb"));
        assert_eq!(side("CABLE In 16 Ch (VB-Audio Virtual Cable)"), Some("vb"));
        assert_eq!(side("yap Send (yap Virtual Audio)"), Some("yap"));
    }
}
