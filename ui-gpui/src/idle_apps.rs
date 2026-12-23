//! Which apps have a strip in the mixer: those that make sound, and a little
//! longer. One that is not shared has both levels at zero; raising one shares
//! it. Nobody hears an app before that.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::app::{Drag, EditTarget, YapApp};
use crate::ipc::AppInfo;
use crate::menu::MenuKind;
use crate::values::ValueId;

const PREFIX: &str = "app:";
/// How long an app keeps its strip after it was last heard.
const LINGER: Duration = Duration::from_secs(12);
/// A peak below this is silence.
const SILENCE: f32 = 5e-4;

/// The strip of an app that is not shared.
pub fn idle_strip(exe: &str) -> String {
    format!("{PREFIX}{exe}")
}

/// The app whose strip this is, when it is one that is not shared.
pub fn idle_app(strip: &str) -> Option<&str> {
    strip.strip_prefix(PREFIX)
}

/// Whether an app is a part of Windows, such as its search box: hidden until asked for.
fn part_of_windows(app: &AppInfo) -> bool {
    let folder = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let folder = format!("{}\\", folder.to_lowercase());
    app.path
        .as_ref()
        .is_some_and(|path| path.to_lowercase().starts_with(&folder))
}

impl YapApp {
    /// What the user chose for an app: always in the mixer, or never.
    pub fn app_choice(&self, exe: &str) -> Option<bool> {
        self.prefs.get("MixerApps")?.get(exe)?.as_bool()
    }

    pub fn show_app(&mut self, exe: &str, choice: Option<bool>) {
        let mut apps = self
            .prefs
            .get("MixerApps")
            .and_then(|apps| apps.as_object().cloned())
            .unwrap_or_default();
        match choice {
            Some(shown) => apps.insert(exe.to_owned(), json!(shown)),
            None => apps.remove(exe),
        };
        self.prefs.set("MixerApps", json!(apps));
    }

    pub fn shows_quiet_apps(&self) -> bool {
        self.prefs.get("MixerQuiet").and_then(|on| on.as_bool()) == Some(true)
    }

    /// Notes which apps are heard. The engine listens to them only while the
    /// mixer shows; before that it knows Windows' meters, which can be wrong.
    pub fn hear_apps(&mut self) {
        let now = Instant::now();
        let loud = |app: &AppInfo| {
            let channel = app.group.as_deref().unwrap_or("apps");
            app.audible && (app.enabled || self.mixer_since.is_some())
                || app.enabled
                    && channel != "apps"
                    && self
                        .strip_meters
                        .get(channel)
                        .is_some_and(|(peak, _)| *peak > SILENCE)
        };
        let heard: Vec<String> = self
            .apps
            .iter()
            .filter(|app| {
                loud(app)
                    || self.strip_busy(&idle_strip(&app.exe))
                    || app.enabled && app.group.as_ref().is_some_and(|id| self.strip_busy(id))
            })
            .map(|app| app.exe.clone())
            .collect();
        self.heard.extend(heard.into_iter().map(|exe| (exe, now)));
        self.heard.retain(|_, at| at.elapsed() < LINGER);
    }

    /// Whether an app made a sound just now.
    pub fn is_heard(&self, app: &AppInfo) -> bool {
        self.heard.contains_key(&app.exe)
    }

    /// Whether something is being done to a strip, which must not go then.
    pub fn strip_busy(&self, strip: &str) -> bool {
        let is = |value: &ValueId| matches!(value, ValueId::Fader(id, _) if id == strip);
        self.menu
            .as_ref()
            .is_some_and(|menu| matches!(&menu.kind, MenuKind::Channel(id) if id == strip))
            || self.edit.as_ref().is_some_and(|edit| match &edit.target {
                EditTarget::Value(value) => is(value),
                EditTarget::ChannelName(id) => id == strip,
                _ => false,
            })
            || match &self.drag {
                Some(Drag::Slider { id, .. }) => is(id),
                Some(Drag::Strip(drag)) => drag.id() == strip,
                _ => false,
            }
    }

    /// Whether an app belongs in the mixer now.
    pub fn has_strip(&self, app: &AppInfo) -> bool {
        let now = self.shows_quiet_apps() || self.is_heard(app);
        match self.app_choice(&app.exe) {
            // Others hear a shared one, so it can't hide.
            _ if app.enabled && now => true,
            Some(shown) => shown && app.running,
            None => app.running && now && !part_of_windows(app),
        }
    }

    /// Open or shared apps without a strip.
    pub fn other_apps(&self) -> impl Iterator<Item = &AppInfo> {
        self.apps
            .iter()
            .filter(|app| (app.running || app.enabled) && !self.has_strip(app))
    }

    /// The channel of a shared app, once the engine has told of it.
    fn channel_of(&self, exe: &str) -> Option<&str> {
        let app = self.apps.iter().find(|a| a.exe == exe && a.enabled)?;
        let id = app.group.as_deref().unwrap_or("apps");
        self.channel(id).map(|_| id)
    }

    /// Whether the mouse holds a level in this app's own strip.
    fn holds(&self, exe: &str) -> bool {
        matches!(&self.drag, Some(Drag::Slider { id: ValueId::Fader(strip, _), .. })
            if idle_app(strip) == Some(exe))
    }

    /// Whether this channel's app is still held in the strip it had before.
    pub fn held_idle(&self, channel: &str) -> bool {
        let mut apps = self.apps_in(channel);
        apps.next().is_some_and(|app| self.holds(&app.exe)) && apps.next().is_none()
    }

    /// The apps with a strip that is not a channel's.
    pub fn idle_apps(&self) -> Vec<AppInfo> {
        self.apps
            .iter()
            .filter(|app| {
                self.holds(&app.exe)
                    || self.channel_of(&app.exe).is_none()
                        && (self.raising.contains_key(&app.exe)
                            || !app.enabled
                                && (self.has_strip(app) || self.strip_busy(&idle_strip(&app.exe))))
            })
            .cloned()
            .collect()
    }

    /// Moves apps between their own strip and their channel's.
    pub fn follow_apps(&mut self) {
        let changed: Vec<(String, String, bool)> = self
            .apps
            .iter()
            .filter(|app| !self.holds(&app.exe))
            .filter_map(|app| {
                let idle = idle_strip(&app.exe);
                match self.channel_of(&app.exe) {
                    Some("apps") => None,
                    Some(channel) => Some((idle, channel.to_owned(), true)),
                    None => Some((app.group.clone()?, idle, false)),
                }
            })
            .collect();
        for (from, to, shared) in changed {
            self.rename_strip(&from, &to);
            if shared && let Some(exe) = idle_app(&from) {
                self.raising.remove(exe);
            }
        }
    }

    /// Sets a level in the strip of an app that is not shared, which shares it.
    pub fn raise_app(&mut self, strip: &str, monitor: bool, value: f32) {
        let Some(exe) = idle_app(strip).map(str::to_owned) else {
            return;
        };
        let known = self.raising.contains_key(&exe);
        if !known && value <= 0.0 {
            return;
        }
        let levels = self.raising.entry(exe.clone()).or_default();
        *(if monitor {
            &mut levels.1
        } else {
            &mut levels.0
        }) = value;
        let levels = *levels;
        if let Some(channel) = self.channel_of(&exe).map(str::to_owned) {
            self.set_value(&ValueId::Fader(channel, monitor), value);
        } else if !known {
            self.request_share(&exe, Some(levels));
        }
    }

    /// Shares an app the way it was last shared.
    pub fn share_app(&mut self, exe: &str) {
        self.request_share(exe, None);
    }

    fn request_share(&mut self, exe: &str, levels: Option<(f32, f32)>) {
        let mut patch = json!({ "exe": exe, "enabled": true });
        if let Some(app) = self.apps.iter().find(|a| a.exe == exe) {
            patch["name"] = json!(app.name);
        }
        if let Some((stream, monitor)) = levels {
            patch["stream"] = json!(stream);
            patch["monitor"] = json!(monitor);
        }
        self.engine.request("apps.shared", "apps.set", patch);
    }

    /// Gives a newly shared app the levels it got while the engine was busy.
    pub fn settle_raised(&mut self) {
        for (exe, (stream, monitor)) in self.raising.clone() {
            let Some(channel) = self.channel_of(&exe).map(str::to_owned) else {
                continue;
            };
            for (monitor, value) in [(false, stream), (true, monitor)] {
                let id = ValueId::Fader(channel.clone(), monitor);
                if (self.value(&id) - value).abs() > 1e-4 {
                    self.set_value(&id, value);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_name_their_app() {
        assert_eq!(idle_app(&idle_strip("music.exe")), Some("music.exe"));
        assert_eq!(idle_app("group-2"), None);
        assert_eq!(idle_app("mic"), None);
    }

    #[test]
    fn knows_the_parts_of_windows() {
        let app = |path: &str| AppInfo {
            path: Some(path.into()),
            ..AppInfo::default()
        };
        let folder = std::env::var("WINDIR").unwrap();
        assert!(part_of_windows(&app(&format!("{folder}\\System32\\a.exe"))));
        assert!(!part_of_windows(&app(&format!("{folder}Apps\\a.exe"))));
        assert!(!part_of_windows(&AppInfo::default()));
    }
}
