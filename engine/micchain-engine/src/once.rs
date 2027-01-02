//! Every app is heard once.
//!
//! yap records an app by process loopback, and the app goes on playing on its
//! own device. A mix that plays on that same device would therefore repeat it,
//! about a tenth of a second later: music heard twice in the headphones, or by
//! everyone in a call. Two recordings can also hold the same sound, because an
//! app's recording has the apps it started in it.
//!
//! So yap's copy is **held back** from each mix whose listeners get the sound
//! already. The level the user set stays as it is and counts again as soon as
//! the app plays elsewhere. What is held is worked out here, from where the
//! apps play; `channels` applies it, as a mix level of 0. The audio thread
//! only ever sees that level.

use std::collections::{HashMap, HashSet};

use micchain_core::devices::{AudioDevice, DataFlow};
use micchain_core::goxlr;
use serde::Serialize;

use crate::audio::AudioState;
use crate::channels::{ChannelSettings, Channels};
use crate::sounds::AppAudio;

/// Why a channel's sound is kept out of a mix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// The app plays on the device the mix plays on.
    Direct,
    /// It is in the recording of the app that started it.
    Inside,
    /// yap runs inside this app, whose recording has all that yap plays in it.
    Loop,
}

/// The mixes a channel is kept out of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    /// What the user hears.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<Reason>,
    /// What others hear.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<Reason>,
    /// The user's own mixes, by ID.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mixes: Vec<String>,
}

impl Held {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A shared app: where it plays and what else its recording has in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub exe: String,
    /// The channel it plays through.
    pub channel: String,
    /// The devices it plays to, or will: see [`destination`].
    pub devices: Vec<String>,
    /// The shared apps whose recordings have this one's sound in them.
    pub inside: Vec<String>,
    /// Its recording has yap in it.
    pub has_yap: bool,
}

/// The devices yap's mixes are heard on, by endpoint ID.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Heard {
    pub you: Vec<String>,
    pub others: Vec<String>,
}

fn among(devices: &[String], id: &str) -> bool {
    devices.iter().any(|device| device.eq_ignore_ascii_case(id))
}

/// Where the user and others hear yap. The monitor counts while it is off
/// too: an app must not play twice for a moment when it is turned on.
pub fn heard(state: &AudioState, default: Option<&str>) -> Heard {
    let settings = &state.settings;
    let mut you: Vec<String> = Vec::new();
    // Where it belongs and where it still is, while it moves.
    let wanted = settings.monitor_device_id.as_deref().or(default);
    you.extend(wanted.map(str::to_owned));
    you.extend(state.monitor_device.clone());
    // What plays into the headphone effects comes out of the headphones.
    if let Some(effects) = &state.headphones.streams {
        let ends = [&effects.capture.device_id, &effects.render.device_id];
        if ends.iter().any(|id| among(&you, id)) {
            you.extend(ends.map(Clone::clone));
        }
    }
    let mut others: Vec<String> = settings.render_device_id.iter().cloned().collect();
    others.extend(state.streams.iter().map(|s| s.render.device_id.clone()));
    Heard { you, others }
}

/// Adds what is heard where `you` hears: the channels of a GoXLR all come out
/// of its headphones.
fn with_shared_headphones(mut you: Vec<String>, devices: &[AudioDevice]) -> Vec<String> {
    let outputs = || devices.iter().filter(|d| d.flow == DataFlow::Render);
    let heard: Vec<&AudioDevice> = outputs().filter(|d| among(&you, &d.id)).collect();
    let beside = outputs()
        .filter(|d| !among(&you, &d.id))
        .filter(|d| {
            heard
                .iter()
                .any(|h| goxlr::same_headphones(&h.name, &d.name))
        })
        .map(|d| d.id.clone())
        .collect::<Vec<_>>();
    you.extend(beside);
    you
}

/// Looks where the shared apps play and holds back what would be heard twice.
/// Blocks on Windows for a few milliseconds.
pub fn look(channels: &Channels, apps: &AppAudio, state: &AudioState, devices: &[AudioDevice]) {
    let default = micchain_core::windows_output::render_defaults()
        .ok()
        .and_then(|defaults| defaults.everything);
    let default = default.as_deref();
    let found = apps
        .places(default)
        .inspect_err(|error| crate::warn!("where apps play: {error}"));
    channels.set_places(found.ok().map(|places| {
        let mut heard = heard(state, default);
        heard.you = with_shared_headphones(heard.you, devices);
        (places, heard)
    }));
}

/// Where an app plays, or will. One that is silent now is expected where it
/// last had sound open; without any, or when that was Windows' default output
/// at the time, on the default of today.
pub fn destination(
    playing: Vec<String>,
    open: Vec<String>,
    default: Option<&str>,
    defaults: &HashSet<String>,
) -> Vec<String> {
    if !playing.is_empty() {
        return playing;
    }
    if open.iter().all(|id| defaults.contains(id)) {
        return default.map(str::to_owned).into_iter().collect();
    }
    open
}

/// What to hold back, by channel. `settings` are the levels the user set.
pub fn decide(
    places: &[Place],
    heard: &Heard,
    settings: &ChannelSettings,
) -> HashMap<String, Held> {
    let mut held: HashMap<String, Held> = HashMap::new();
    let plays_on = |place: &Place, devices: &[String]| {
        let mut on = place.devices.iter();
        on.any(|id| among(devices, id))
    };
    for place in places {
        let entry = held.entry(place.channel.clone()).or_default();
        if place.has_yap {
            *entry = Held {
                monitor: Some(Reason::Loop),
                stream: Some(Reason::Loop),
                mixes: settings.mixes.iter().map(|mix| mix.id.clone()).collect(),
            };
            continue;
        }
        if plays_on(place, &heard.you) {
            entry.monitor.get_or_insert(Reason::Direct);
        }
        if plays_on(place, &heard.others) {
            entry.stream.get_or_insert(Reason::Direct);
        }
        for mix in &settings.mixes {
            let outputs: Vec<String> = mix.outputs.iter().map(|o| o.device_id.clone()).collect();
            if plays_on(place, &outputs) && !entry.mixes.contains(&mix.id) {
                entry.mixes.push(mix.id.clone());
            }
        }
    }
    // Then what is left twice because one recording has another in it. The
    // larger one stays: it may have more in it than the smaller.
    let level = |channel: &str, of: &dyn Fn(&crate::channels::Strip) -> f32| {
        let group = settings.groups.iter().find(|group| group.id == channel);
        let on = group.filter(|group| !group.strip.muted && group.strip.level > 0.0);
        on.map_or(0.0, |group| of(&group.strip))
    };
    let kind = crate::channels::Kind::Apps;
    for place in places {
        let around: Vec<String> = places
            .iter()
            .filter(|outer| place.inside.contains(&outer.exe) && outer.channel != place.channel)
            .map(|outer| outer.channel.clone())
            .collect();
        let carried = |held: &HashMap<String, Held>,
                       free: &dyn Fn(&Held) -> bool,
                       of: &dyn Fn(&crate::channels::Strip) -> f32| {
            around
                .iter()
                .any(|id| level(id, of) > 0.0 && held.get(id).is_none_or(free))
        };
        let monitor = carried(&held, &|h| h.monitor.is_none(), &|s| s.mix(kind).monitor);
        let stream = carried(&held, &|h| h.stream.is_none(), &|s| s.mix(kind).stream);
        let mixes: Vec<String> = settings
            .mixes
            .iter()
            .filter(|mix| {
                around.iter().any(|id| {
                    mix.levels.get(id).is_some_and(|send| *send > 0.0)
                        && level(id, &|_| 1.0) > 0.0
                        && held.get(id).is_none_or(|h| !h.mixes.contains(&mix.id))
                })
            })
            .map(|mix| mix.id.clone())
            .collect();
        let entry = held.entry(place.channel.clone()).or_default();
        if monitor {
            entry.monitor.get_or_insert(Reason::Inside);
        }
        if stream {
            entry.stream.get_or_insert(Reason::Inside);
        }
        for mix in mixes {
            if !entry.mixes.contains(&mix) {
                entry.mixes.push(mix);
            }
        }
    }
    held.retain(|_, held| !held.is_empty());
    held
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::{AppGroup, MixDevice, Strip, UserMix};

    const PHONES: &str = "{phones}";
    const CABLE: &str = "{cable}";
    const SPEAKERS: &str = "{speakers}";

    fn place(exe: &str, devices: &[&str], inside: &[&str]) -> Place {
        let list = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        Place {
            exe: exe.into(),
            channel: exe.into(),
            devices: list(devices),
            inside: list(inside),
            has_yap: false,
        }
    }

    fn heard() -> Heard {
        Heard {
            you: vec![PHONES.into()],
            others: vec![CABLE.into()],
        }
    }

    /// Each app at these levels for others and for the user.
    fn levels(apps: &[(&str, f32, f32)]) -> ChannelSettings {
        let mut settings = ChannelSettings::default();
        for (id, stream, monitor) in apps {
            settings.groups.push(AppGroup {
                id: (*id).into(),
                name: (*id).into(),
                strip: Strip {
                    stream: Some(*stream),
                    monitor: Some(*monitor),
                    ..Strip::default()
                },
            });
        }
        settings
    }

    #[test]
    fn music_in_the_headphones_is_not_repeated_there() {
        let settings = levels(&[("music", 1.0, 1.0)]);
        // IDs differ in case between Windows' interfaces.
        let music = [place("music", &["{PHONES}"], &[])];
        let held = decide(&music, &heard(), &settings);
        assert_eq!(held["music"].monitor, Some(Reason::Direct));
        assert_eq!(held["music"].stream, None, "others still hear it");
    }

    #[test]
    fn an_app_elsewhere_is_heard_through_yap() {
        let settings = levels(&[("music", 1.0, 1.0)]);
        let music = [place("music", &[SPEAKERS], &[])];
        assert!(decide(&music, &heard(), &settings).is_empty());
    }

    #[test]
    fn an_app_on_another_goxlr_channel_is_not_repeated() {
        let device = |id: &str, name: &str| AudioDevice {
            id: id.into(),
            name: name.into(),
            flow: DataFlow::Render,
            is_default: false,
            is_default_communications: false,
            mix_format: None,
            shared_period: None,
        };
        let devices = [
            device("{system}", "System (TC-HELICON GoXLR)"),
            device("{music}", "Music (TC-HELICON GoXLR)"),
            device(SPEAKERS, "Speakers (Realtek(R) Audio)"),
        ];
        let settings = levels(&[("music", 1.0, 1.0)]);
        let held = |you: &str, plays: &str| {
            let heard = Heard {
                you: with_shared_headphones(vec![you.into()], &devices),
                others: vec![CABLE.into()],
            };
            decide(&[place("music", &[plays], &[])], &heard, &settings)
        };
        assert_eq!(
            held("{System}", "{music}")["music"].monitor,
            Some(Reason::Direct)
        );
        assert!(held("{system}", SPEAKERS).is_empty());
        assert!(held(SPEAKERS, "{music}").is_empty());
    }

    #[test]
    fn an_app_that_plays_into_the_virtual_mic_is_not_added_to_it() {
        let settings = levels(&[("game", 1.0, 1.0)]);
        let held = decide(&[place("game", &[CABLE], &[])], &heard(), &settings);
        assert_eq!(held["game"].stream, Some(Reason::Direct));
        assert_eq!(held["game"].monitor, None);
    }

    #[test]
    fn a_mix_on_the_apps_own_device_goes_without_it() {
        let mut settings = levels(&[("music", 1.0, 0.0)]);
        for (id, device) in [("one", SPEAKERS), ("two", "{other}")] {
            settings.mixes.push(UserMix {
                id: id.into(),
                levels: [("music".to_owned(), 1.0)].into(),
                outputs: vec![MixDevice {
                    device_id: device.into(),
                    device_name: None,
                }],
                ..UserMix::default()
            });
        }
        let held = decide(&[place("music", &[SPEAKERS], &[])], &heard(), &settings);
        assert_eq!(held["music"].mixes, ["one"]);
    }

    #[test]
    fn an_app_inside_another_is_heard_through_one_of_them() {
        let apps = [
            place("call", &[SPEAKERS], &[]),
            place("media", &[SPEAKERS], &["call"]),
        ];
        let both = levels(&[("call", 1.0, 1.0), ("media", 1.0, 1.0)]);
        let held = decide(&apps, &heard(), &both);
        assert_eq!(held.len(), 1, "the larger recording stays");
        assert_eq!(held["media"].stream, Some(Reason::Inside));
        assert_eq!(held["media"].monitor, Some(Reason::Inside));
        // Only in the mixes where both are up.
        let one = levels(&[("call", 0.0, 1.0), ("media", 1.0, 1.0)]);
        let held = decide(&apps, &heard(), &one);
        assert_eq!(held["media"].stream, None);
        assert_eq!(held["media"].monitor, Some(Reason::Inside));
        // A muted one carries nothing.
        let mut muted = both;
        muted.groups[1].strip.muted = true;
        assert!(decide(&apps, &heard(), &muted).is_empty());
    }

    #[test]
    fn what_is_held_back_itself_carries_nothing() {
        // The outer app is kept out of the stream, so the inner one is needed.
        let settings = levels(&[("store", 1.0, 0.0), ("game", 1.0, 0.0)]);
        let apps = [
            place("store", &[CABLE], &[]),
            place("game", &[SPEAKERS], &["store"]),
        ];
        let held = decide(&apps, &heard(), &settings);
        assert_eq!(held["store"].stream, Some(Reason::Direct));
        assert!(!held.contains_key("game"));
    }

    #[test]
    fn an_app_that_yap_runs_in_is_left_out() {
        let mut terminal = place("terminal", &[SPEAKERS], &[]);
        terminal.has_yap = true;
        let settings = levels(&[("terminal", 1.0, 1.0)]);
        let held = decide(&[terminal], &heard(), &settings);
        assert_eq!(held["terminal"].stream, Some(Reason::Loop));
        assert_eq!(held["terminal"].monitor, Some(Reason::Loop));
    }

    #[test]
    fn a_silent_app_is_expected_where_it_will_play() {
        let list = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        let defaults: HashSet<String> = [SPEAKERS.to_owned(), PHONES.to_owned()].into();
        let go = |playing: &[&str], open: &[&str]| {
            destination(list(playing), list(open), Some(PHONES), &defaults)
        };
        assert_eq!(go(&[], &[]), [PHONES], "nothing open: the default");
        assert_eq!(go(&[], &[SPEAKERS]), [PHONES], "it follows the default");
        assert_eq!(go(&[], &["{own}"]), ["{own}"], "it was sent there");
        assert_eq!(go(&[SPEAKERS], &["{own}"]), [SPEAKERS], "it plays there");
    }
}
