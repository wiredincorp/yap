//! Where other apps play and record right now, and the changes that untangle
//! them. The app decides what is wrong with it; this only reads and acts.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use micchain_core::apps::{self, AudioSession};
use micchain_core::windows_output::{self, RenderRole};
use serde::Serialize;

use crate::app_output::{ChildMover, Mover};
use crate::sounds::AppAudio;

/// An app with sound open: the devices it plays to and records from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRoute {
    pub exe: String,
    pub name: String,
    /// Outputs it plays to now, by endpoint ID.
    pub outputs: Vec<String>,
    /// Inputs it records now, by endpoint ID.
    pub inputs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingState {
    /// Windows' default output.
    pub default_output: Option<String>,
    /// Its default output for calls.
    pub call_output: Option<String>,
    pub apps: Vec<AppRoute>,
}

/// Names by executable path: reading one opens the file, and this is asked often.
static NAMES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn name_of(path: &str) -> String {
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    names
        .get_or_insert_default()
        .entry(path.to_owned())
        .or_insert_with(|| crate::sounds::display_name(path))
        .clone()
}

/// One entry per executable, with every device its processes use.
fn collect(
    playing: &[AudioSession],
    recording: &[AudioSession],
    image: impl Fn(u32) -> Option<(String, String)>,
) -> Vec<AppRoute> {
    let mut found: Vec<AppRoute> = Vec::new();
    for (sessions, plays) in [(playing, true), (recording, false)] {
        for session in sessions.iter().filter(|s| s.active) {
            let Some((exe, name)) = image(session.pid) else {
                continue;
            };
            let at = found.iter().position(|a| a.exe == exe).unwrap_or_else(|| {
                found.push(AppRoute {
                    exe,
                    name,
                    ..AppRoute::default()
                });
                found.len() - 1
            });
            let devices = if plays {
                &mut found[at].outputs
            } else {
                &mut found[at].inputs
            };
            for device in &session.devices {
                if !devices.contains(device) {
                    devices.push(device.clone());
                }
            }
        }
    }
    found
}

/// Blocks on Windows' audio service for a few milliseconds.
pub fn state() -> Result<RoutingState, String> {
    let defaults = windows_output::render_defaults()?;
    let apps = collect(&apps::sessions()?, &apps::recorders()?, |pid| {
        let path = apps::process_image(pid)?;
        let exe = Path::new(&path).file_name()?.to_string_lossy();
        let exe = exe.to_lowercase();
        (!crate::sounds::own(&exe)).then(|| (exe, name_of(&path)))
    });
    Ok(RoutingState {
        default_output: defaults.everything,
        call_output: defaults.communications,
        apps,
    })
}

/// Has Windows play to `to` wherever it plays to `from` by default, and calls
/// to `calls`.
pub fn move_windows(from: &str, to: &str, calls: &str) -> Result<(), String> {
    let defaults = windows_output::render_defaults()?;
    let is = |id: Option<String>| id.is_some_and(|id| id.eq_ignore_ascii_case(from));
    if is(defaults.everything) {
        windows_output::set_render_default(to, RenderRole::Everything)?;
    }
    if is(defaults.communications) {
        windows_output::set_render_default(calls, RenderRole::Communications)?;
    }
    Ok(())
}

/// Has one app play to `device`, whatever the Windows default is.
pub fn move_app(apps: &AppAudio, exe: &str, device: &str) -> Result<(), String> {
    let engine = std::env::current_exe().map_err(|error| error.to_string())?;
    ChildMover { engine }
        .move_app(&apps.processes_of(exe), Some(device))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_listed_once_with_all_it_uses() {
        let session = |pid, active, device: &str| AudioSession {
            pid,
            active,
            audible: false,
            devices: vec![device.into()],
            idle_devices: Vec::new(),
        };
        let image = |pid: u32| match pid {
            1 | 2 => Some(("call.exe".to_owned(), "Call".to_owned())),
            3 => Some(("music.exe".to_owned(), "Music".to_owned())),
            _ => None,
        };
        let found = collect(
            &[
                session(1, true, "speakers"),
                session(2, true, "speakers"),
                session(3, false, "speakers"),
                session(9, true, "speakers"),
            ],
            &[session(2, true, "cable")],
            image,
        );
        assert_eq!(
            found,
            [AppRoute {
                exe: "call.exe".into(),
                name: "Call".into(),
                outputs: vec!["speakers".into()],
                inputs: vec!["cable".into()],
            }]
        );
    }

    /// Runs against the real audio stack, and only reads.
    #[test]
    fn reads_this_machine() {
        if let Ok(state) = state() {
            assert!(state.apps.iter().all(|a| !a.exe.is_empty()));
        }
    }
}
