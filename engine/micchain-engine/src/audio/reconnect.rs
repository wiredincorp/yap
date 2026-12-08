//! Finds a saved device again after Windows has given it a new endpoint ID.
//!
//! An interface that is unplugged and plugged into another port, or whose
//! driver is reinstalled, can come back as a new endpoint with the same
//! friendly name. Windows sometimes adds a "2- " in front of the device part
//! of the name ("Analogue 1 + 2 (2- Focusrite USB Audio)") while the old
//! endpoint's entry lingers. The saved ID is tried first, then the saved name,
//! and only then the Windows default.

use micchain_core::devices::{AudioDevice, DataFlow};
use serde::Serialize;

/// How a saved endpoint was found among the active ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// The saved ID is active. `name` is its current friendly name.
    Exact { name: String },
    /// The saved ID is gone, but exactly one active endpoint has its name.
    Renamed { id: String, name: String },
    /// The saved ID is gone and several active endpoints have its name, so
    /// none is picked.
    Ambiguous { count: usize },
    /// Neither the ID nor the name is active.
    Missing,
}

/// Looks for `saved_id`, then `saved_name`, among the active endpoints of `flow`.
pub fn resolve(
    devices: &[AudioDevice],
    flow: DataFlow,
    saved_id: &str,
    saved_name: Option<&str>,
) -> Resolution {
    let mut of_flow = devices.iter().filter(|device| device.flow == flow);
    if let Some(device) = of_flow.clone().find(|device| device.id == saved_id) {
        return Resolution::Exact {
            name: device.name.clone(),
        };
    }
    let Some(saved_name) = saved_name.filter(|name| !name.trim().is_empty()) else {
        return Resolution::Missing;
    };
    // The exact name first: a "2-" copy beside the original is a different device.
    let exact: Vec<_> = of_flow
        .clone()
        .filter(|device| device.name == saved_name)
        .collect();
    let candidates = if exact.is_empty() {
        let wanted = normalize(saved_name);
        of_flow
            .by_ref()
            .filter(|device| normalize(&device.name) == wanted)
            .collect()
    } else {
        exact
    };
    match candidates.as_slice() {
        [] => Resolution::Missing,
        [device] => Resolution::Renamed {
            id: device.id.clone(),
            name: device.name.clone(),
        },
        several => Resolution::Ambiguous {
            count: several.len(),
        },
    }
}

/// The name without the "2- " Windows puts in front of the device part when
/// an endpoint is re-created, and without differences in case or spacing.
fn normalize(name: &str) -> String {
    let name = name.trim();
    let name = match name.find('(') {
        Some(open) => {
            let (endpoint, device) = name.split_at(open + 1);
            let digits = device.chars().take_while(char::is_ascii_digit).count();
            let device = match device[digits..].strip_prefix("- ") {
                Some(rest) if digits > 0 => rest,
                _ => device,
            };
            format!("{endpoint}{device}")
        }
        None => name.to_owned(),
    };
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// A saved device that is not the one in use, shown so a silent switch to
/// another microphone does not go unnoticed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFallback {
    /// `capture`, `render` or `monitor`.
    pub role: &'static str,
    /// The saved device's name, when it is known.
    pub saved_name: Option<String>,
    /// Several active devices have the saved name.
    pub ambiguous: bool,
    /// What the user reads.
    pub message: String,
}

impl DeviceFallback {
    pub fn new(role: &'static str, saved_name: Option<&str>, ambiguous: Option<usize>) -> Self {
        let what = match role {
            "capture" => "input",
            "render" => "output",
            _ => "monitor",
        };
        let device = saved_name.map_or_else(
            || format!("The selected {what} device"),
            |name| format!("\"{name}\""),
        );
        let message = match ambiguous {
            Some(count) => format!(
                "{device} came back as {count} devices with the same name, so yap is using the Windows default {what} instead. Choose one in Audio settings."
            ),
            None => format!(
                "{device} is not connected, so yap is using the Windows default {what}. It switches back when the device returns."
            ),
        };
        Self {
            role,
            saved_name: saved_name.map(str::to_owned),
            ambiguous: ambiguous.is_some(),
            message,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, flow: DataFlow) -> AudioDevice {
        AudioDevice {
            id: id.into(),
            name: name.into(),
            flow,
            is_default: false,
            is_default_communications: false,
            mix_format: None,
            shared_period: None,
        }
    }

    fn machine() -> Vec<AudioDevice> {
        vec![
            device(
                "{evo-in}",
                "Mic | Line 1/2 (Audient EVO8)",
                DataFlow::Capture,
            ),
            device(
                "{focus-new}",
                "Analogue 1 + 2 (Focusrite USB Audio)",
                DataFlow::Capture,
            ),
            device(
                "{focus-out}",
                "Analogue 1 + 2 (Focusrite USB Audio)",
                DataFlow::Render,
            ),
            device(
                "{steam}",
                "Microphone (Steam Streaming Microphone)",
                DataFlow::Capture,
            ),
        ]
    }

    #[test]
    fn the_saved_id_wins_when_it_is_active() {
        let mut devices = machine();
        // A namesake does not matter while the saved ID itself is there.
        devices.push(device(
            "{evo-twin}",
            "Mic | Line 1/2 (Audient EVO8)",
            DataFlow::Capture,
        ));
        assert_eq!(
            resolve(&devices, DataFlow::Capture, "{evo-in}", Some("old name")),
            Resolution::Exact {
                name: "Mic | Line 1/2 (Audient EVO8)".into()
            }
        );
    }

    #[test]
    fn a_new_id_with_the_saved_name_is_reconnected() {
        let found = resolve(
            &machine(),
            DataFlow::Capture,
            "{focus-old}",
            Some("Analogue 1 + 2 (Focusrite USB Audio)"),
        );
        assert_eq!(
            found,
            Resolution::Renamed {
                id: "{focus-new}".into(),
                name: "Analogue 1 + 2 (Focusrite USB Audio)".into()
            }
        );
    }

    #[test]
    fn the_numbered_copy_windows_makes_is_matched_too() {
        let mut devices = machine();
        devices[1].name = "Analogue 1 + 2 (2- Focusrite USB Audio)".into();
        assert!(matches!(
            resolve(
                &devices,
                DataFlow::Capture,
                "{focus-old}",
                Some("Analogue 1 + 2 (Focusrite USB Audio)")
            ),
            Resolution::Renamed { id, .. } if id == "{focus-new}"
        ));
        // A name that merely ends in digits is left as it is.
        assert_eq!(normalize("Line (12 Inputs)"), "line (12 inputs)");
        assert_eq!(normalize("Mic (10- Foo  Bar)"), "mic (foo bar)");
    }

    #[test]
    fn an_exact_name_beats_a_numbered_copy() {
        let mut devices = machine();
        devices.push(device(
            "{focus-copy}",
            "Analogue 1 + 2 (2- Focusrite USB Audio)",
            DataFlow::Capture,
        ));
        assert!(matches!(
            resolve(
                &devices,
                DataFlow::Capture,
                "{focus-old}",
                Some("Analogue 1 + 2 (Focusrite USB Audio)")
            ),
            Resolution::Renamed { id, .. } if id == "{focus-new}"
        ));
    }

    #[test]
    fn several_devices_with_the_name_are_not_guessed_between() {
        let mut devices = machine();
        devices.push(device(
            "{focus-second}",
            "Analogue 1 + 2 (Focusrite USB Audio)",
            DataFlow::Capture,
        ));
        assert_eq!(
            resolve(
                &devices,
                DataFlow::Capture,
                "{focus-old}",
                Some("Analogue 1 + 2 (Focusrite USB Audio)")
            ),
            Resolution::Ambiguous { count: 2 }
        );
    }

    #[test]
    fn nothing_matching_is_missing() {
        let devices = machine();
        assert_eq!(
            resolve(
                &devices,
                DataFlow::Capture,
                "{gone}",
                Some("Yeti Stereo Microphone")
            ),
            Resolution::Missing
        );
        // Settings from before names were saved only have the ID.
        assert_eq!(
            resolve(&devices, DataFlow::Capture, "{gone}", None),
            Resolution::Missing
        );
        assert_eq!(
            resolve(&devices, DataFlow::Capture, "{gone}", Some("  ")),
            Resolution::Missing
        );
    }

    #[test]
    fn the_other_direction_is_never_matched() {
        // The Focusrite's playback side has the same name as its input.
        let devices: Vec<_> = machine()
            .into_iter()
            .filter(|d| d.id != "{focus-new}")
            .collect();
        assert_eq!(
            resolve(
                &devices,
                DataFlow::Capture,
                "{focus-out}",
                Some("Analogue 1 + 2 (Focusrite USB Audio)")
            ),
            Resolution::Missing
        );
    }

    #[test]
    fn the_notice_names_the_missing_device() {
        let notice = DeviceFallback::new(
            "capture",
            Some("Analogue 1 + 2 (Focusrite USB Audio)"),
            None,
        );
        assert!(notice.message.contains("Focusrite"));
        assert!(notice.message.contains("default input"));
        let notice = DeviceFallback::new("render", None, Some(2));
        assert!(notice.ambiguous);
        assert!(notice.message.contains("2 devices"));
    }
}
