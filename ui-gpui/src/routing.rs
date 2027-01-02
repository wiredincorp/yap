//! Warns about setups that make people in a call hear themselves, or hear what
//! they should not, and puts them right. The engine tells where every app plays
//! and records; what follows from that is worked out here. Whether a screen is
//! being shared is not known, so those warnings say what can happen.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Div, FontWeight, IntoElement, Render, Stateful, Task, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point,
    prelude::*, size,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{SettingsTab, YapApp};
use crate::cables::{self, Cable};
use crate::goxlr;
use crate::icons::icon;
use crate::ipc::AudioDeviceInfo;
use crate::scale::px;
use crate::theme::Palette;
use crate::ui::{accent_button, button, quiet, text};

/// Set to false: no warnings.
const WANTED: &str = "RoutingWarnings";
/// Warnings the user does not want again.
const IGNORED: &str = "RoutingIgnored";
/// How long something must be wrong before it is said: apps open and close
/// devices as they start.
const SETTLED: Duration = Duration::from_secs(4);
/// How long a fix has to show.
const FIXED: Duration = Duration::from_secs(8);

/// Apps for calls, by how their executables start.
const CALL_APPS: [(&str, &str); 10] = [
    ("discord", "Discord"),
    ("ms-teams", "Teams"),
    ("teams", "Teams"),
    ("zoom", "Zoom"),
    ("slack", "Slack"),
    ("skype", "Skype"),
    ("webex", "Webex"),
    ("ciscocollabhost", "Webex"),
    ("whatsapp", "WhatsApp"),
    ("telegram", "Telegram"),
];

fn call_app(exe: &str) -> Option<&'static str> {
    let exe = exe.to_lowercase();
    CALL_APPS
        .iter()
        .find(|(start, _)| exe.starts_with(start))
        .map(|(_, name)| *name)
}

/// An app with sound open, as the engine tells of it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppRoute {
    exe: String,
    name: String,
    outputs: Vec<String>,
    inputs: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RoutingState {
    default_output: Option<String>,
    call_output: Option<String>,
    apps: Vec<AppRoute>,
}

/// An app yap captures, with its levels.
struct Shared {
    exe: String,
    name: String,
    others: f32,
    you: f32,
}

/// All that the warnings follow from.
struct Setup<'a> {
    routing: &'a RoutingState,
    devices: &'a [AudioDeviceInfo],
    input: Option<&'a AudioDeviceInfo>,
    /// The cable other apps hear yap through.
    cable: Option<&'a Cable>,
    shared: &'a [Shared],
    /// The user hears yap's own output at all, and their voice in it.
    listening: bool,
    voice: bool,
    /// Where Windows plays to for the headphone effects, and the headphones.
    effects: Option<(&'a str, &'a str)>,
}

#[derive(Debug, Clone, PartialEq)]
enum Fix {
    /// Stops sharing these apps.
    Unshare(Vec<String>),
    /// Takes these apps out of what the user hears through yap.
    Quiet(Vec<String>),
    /// Takes these apps out of the mic. They stay in the mixer.
    OutOfMic(Vec<String>),
    /// Has apps play to a device.
    MoveApps(Vec<String>, String),
    /// Has Windows play to another device where it plays to `from`.
    MoveWindows {
        from: String,
        to: String,
        calls: String,
    },
    StopListening,
    PickInput,
    UseInput(String),
}

impl Fix {
    fn label(&self) -> &'static str {
        match self {
            Self::Unshare(_) => "Stop sharing it",
            Self::Quiet(_) => "Take it out",
            Self::OutOfMic(_) => "Take it out of my mic",
            Self::MoveApps(..) | Self::MoveWindows { .. } => "Fix it",
            Self::StopListening => "Turn it off",
            Self::PickInput => "Choose a mic",
            Self::UseInput(_) => "Use my mic",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Issue {
    /// What is wrong, for telling whether it was answered before.
    key: String,
    title: String,
    detail: String,
    fix: Option<Fix>,
    /// What to do by hand when the fix changed nothing.
    by_hand: Option<String>,
    /// It may be on purpose or never matter, so it can be turned off for good.
    advice: bool,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// "Speakers", or what the device is called where that says more.
fn short(name: &str) -> &str {
    let (label, device) = cables::split_name(name);
    if device.is_empty() { label } else { device }
}

/// The processes of one app for calls, taken together.
struct Call {
    name: &'static str,
    exes: Vec<String>,
    outputs: Vec<String>,
    inputs: Vec<String>,
}

fn calls(routing: &RoutingState) -> Vec<Call> {
    let mut calls: Vec<Call> = Vec::new();
    for app in &routing.apps {
        let Some(name) = call_app(&app.exe) else {
            continue;
        };
        let at = calls.iter().position(|c| c.name == name);
        let at = at.unwrap_or_else(|| {
            calls.push(Call {
                name,
                exes: Vec::new(),
                outputs: Vec::new(),
                inputs: Vec::new(),
            });
            calls.len() - 1
        });
        calls[at].exes.push(app.exe.clone());
        calls[at].outputs.extend(app.outputs.iter().cloned());
        calls[at].inputs.extend(app.inputs.iter().cloned());
    }
    calls
}

/// What is wrong, the worst first.
fn issues(setup: &Setup) -> Vec<Issue> {
    let mut found = Vec::new();
    let named = |id: &str| setup.devices.iter().find(|d| same(&d.id, id));
    // Where sound can go that the user should hear.
    let heard = || {
        let good = |d: &&AudioDeviceInfo| d.flow == "render" && !cables::is_silent(d);
        let first = setup
            .effects
            .and_then(|(_, headphones)| named(headphones))
            .filter(good);
        first
            .or_else(|| setup.devices.iter().filter(good).find(|d| d.is_default))
            .or_else(|| {
                let any = setup.devices.iter().find(good)?;
                Some(goxlr::for_everything(setup.devices, any))
            })
    };
    // Calls have a channel of their own on a GoXLR.
    let for_calls = |to| goxlr::for_calls(setup.devices, to);

    if let Some(input) = setup.input {
        let own = setup
            .cable
            .is_some_and(|cable| same(&cable.recording_id, &input.id));
        let name = input.name.to_lowercase();
        let loops = name.contains("stereo mix")
            || (cables::is_silent(input) && !cables::is_cable_endpoint(input));
        if own || loops {
            found.push(Issue {
                key: format!("input {}", input.id),
                title: "Your mic is not a microphone".into(),
                detail: if own {
                    format!(
                        "yap listens to {}, which is where it plays. That goes round in circles.",
                        short(&input.name)
                    )
                } else {
                    format!(
                        "{} records what your PC plays, so people in a call can hear themselves.",
                        cables::split_name(&input.name).0
                    )
                },
                fix: Some(Fix::PickInput),
                by_hand: None,
                advice: false,
            });
        } else if goxlr::is_mix(input) {
            let mic = goxlr::mic(setup.devices, input);
            found.push(Issue {
                key: format!("input {}", input.id),
                title: "Your mic is a mix".into(),
                detail: format!(
                    "{} is a mix your GoXLR makes, so people in a call can hear themselves and what you play. Your voice alone is on Chat Mic.",
                    cables::split_name(&input.name).0
                ),
                fix: Some(mic.map_or(Fix::PickInput, |mic| Fix::UseInput(mic.id.clone()))),
                by_hand: None,
                // Some send their mic through the sampler.
                advice: true,
            });
        }
    }

    if let Some(cable) = setup.cable {
        let is_cable =
            |id: &Option<String>| id.as_ref().is_some_and(|id| same(id, &cable.playback_id));
        let everything = is_cable(&setup.routing.default_output);
        if everything || is_cable(&setup.routing.call_output) {
            found.push(Issue {
                key: "windows".into(),
                title: if everything {
                    "Your PC plays into your mic".into()
                } else {
                    "Windows sends calls into your mic".into()
                },
                detail: format!(
                    "Windows' output is {}, your virtual mic. People in a call hear themselves and everything you play.",
                    cable.name
                ),
                fix: heard().map(|to| Fix::MoveWindows {
                    from: cable.playback_id.clone(),
                    to: to.id.clone(),
                    calls: for_calls(to).id.clone(),
                }),
                by_hand: Some(
                    "Choose your headphones as the output in Windows' sound settings.".into(),
                ),
                advice: false,
            });
        } else {
            for app in &setup.routing.apps {
                // One that plays elsewhere too only listens there: an app that
                // records what a device plays shows as playing to it.
                let into_mic = |id: &String| same(id, &cable.playback_id);
                if app.outputs.is_empty() || !app.outputs.iter().all(into_mic) {
                    continue;
                }
                let call = call_app(&app.exe);
                let name = call.unwrap_or(&app.name);
                found.push(Issue {
                    key: format!("into mic {}", app.exe),
                    title: format!("{name} plays into your mic"),
                    detail: if call.is_some() {
                        format!(
                            "Its output is {}, your virtual mic, so people in the call hear themselves.",
                            cable.name
                        )
                    } else {
                        format!(
                            "Its output is {}, your virtual mic. Others hear it and you can't turn it down here.",
                            cable.name
                        )
                    },
                    fix: heard()
                        .map(|to| if call.is_some() { for_calls(to) } else { to })
                        .map(|to| Fix::MoveApps(vec![app.exe.clone()], to.id.clone())),
                    by_hand: Some(format!("Choose your headphones as the output in {name}.")),
                    advice: call.is_none(),
                });
            }
        }
    }

    for call in calls(setup.routing) {
        // It records only during a call, or while it tests the microphone.
        if call.inputs.is_empty() {
            continue;
        }
        let name = call.name;
        let levels = |of: fn(&Shared) -> f32| -> Vec<String> {
            setup
                .shared
                .iter()
                .filter(|app| call_app(&app.exe) == Some(name) && of(app) > 0.0)
                .map(|app| app.exe.clone())
                .collect()
        };
        let others = levels(|app| app.others);
        if !others.is_empty() {
            found.push(Issue {
                key: format!("shared {name}"),
                title: format!("People in {name} hear themselves"),
                detail: format!("{name} is in your mic: its Others level in the mixer is up."),
                fix: Some(Fix::Unshare(others)),
                by_hand: None,
                advice: false,
            });
        }

        // Windows gives a shared screen everything that plays but the call
        // itself. What yap plays counts, also where it repeats the call.
        let you = levels(|app| app.you);
        if setup.listening && !you.is_empty() {
            found.push(Issue {
                key: format!("heard {name}"),
                title: "Sharing your screen can echo".into(),
                detail: format!(
                    "yap plays {name} to you as well. When you share your whole screen with sound, people can hear themselves."
                ),
                fix: Some(Fix::Quiet(you)),
                by_hand: None,
                advice: false,
            });
        }
        if let Some((carrier, headphones)) = setup.effects
            && call.outputs.iter().any(|id| same(id, carrier))
            // Playing elsewhere as well, it only listens to the effects.
            && call.outputs.iter().all(|id| {
                same(id, carrier) || setup.cable.is_some_and(|c| same(id, &c.playback_id))
            })
        {
            let output = named(headphones).map(for_calls);
            found.push(Issue {
                key: format!("effects {name}"),
                title: "Sharing your screen can echo".into(),
                detail: format!(
                    "{name} goes through your headphone effects, so yap plays it. When you share your whole screen with sound, people can hear themselves. The fix sends {name} straight to your headphones."
                ),
                fix: Some(Fix::MoveApps(
                    call.exes.clone(),
                    output.map_or(headphones, |d| &d.id).to_owned(),
                )),
                by_hand: Some(format!(
                    "In {name}'s voice settings, choose {} as the output.",
                    output.map_or("your headphones", |d| {
                        // All of a GoXLR's channels have its name.
                        if goxlr::is_goxlr(d) {
                            &d.name
                        } else {
                            short(&d.name)
                        }
                    })
                )),
                advice: true,
            });
        }
        if setup.listening && setup.voice {
            found.push(Issue {
                key: format!("yourself {name}"),
                title: "Sharing your screen can repeat your voice".into(),
                detail: format!(
                    "Hear yourself is on. When you share your whole screen with sound in {name}, people can hear you twice. Turn it off, or share a single window."
                ),
                fix: Some(Fix::StopListening),
                by_hand: None,
                advice: true,
            });
        }

        // A call that listens to the virtual mic's output next to where it
        // plays takes in all that plays, for a shared screen. That has the
        // apps themselves, and the mic yap's copy of them.
        let into_mic = |id: &String| setup.cable.is_some_and(|c| same(id, &c.playback_id));
        let shares_screen = call.outputs.iter().any(into_mic) && !call.outputs.iter().all(into_mic);
        let twice: Vec<&Shared> = setup
            .shared
            .iter()
            .filter(|app| shares_screen && call_app(&app.exe).is_none() && app.others > 0.0)
            .collect();
        if let Some(first) = twice.first() {
            let what = match twice.len() {
                1 => first.name.clone(),
                _ => "your apps".to_owned(),
            };
            found.push(Issue {
                key: format!("twice {name}"),
                title: format!("People can hear {what} twice"),
                detail: format!(
                    "You share your screen with sound in {name}, and your mic carries {what} too. People get it both ways."
                ),
                fix: Some(Fix::OutOfMic(twice.iter().map(|a| a.exe.clone()).collect())),
                by_hand: None,
                advice: true,
            });
        }

        let Some(cable) = setup.cable else { continue };
        if !call.inputs.iter().any(|id| same(id, &cable.recording_id)) {
            let used = call.inputs.iter().find_map(|id| named(id));
            found.push(Issue {
                key: format!("input of {name}"),
                title: format!("{name} doesn't use yap"),
                detail: format!(
                    "It records {}. To be heard through yap, choose {} as the input in {name}'s voice settings.",
                    used.map_or("another input", |d| d.name.as_str()),
                    cable.recording_name
                ),
                fix: None,
                by_hand: None,
                advice: true,
            });
        }
    }
    found
}

/// The warnings, and what became of them.
#[derive(Default)]
pub struct Warnings {
    /// What is wrong now, and since when.
    issues: Vec<(Issue, Instant)>,
    /// Answered "Not now", until yap starts again.
    later: HashSet<String>,
    /// When each was last fixed.
    fixed: HashMap<String, Instant>,
    /// The popup it shows in. Warnings show nowhere else, so none shows twice.
    popup: Option<Popup>,
    /// yap's window closes, and the popup with it.
    closed: bool,
}

enum Popup {
    Opening,
    /// With the title and text it shows.
    Open(WindowHandle<WarningPopup>, String),
}

/// A warning in a small window of its own, over the others. Windows' own
/// notifications can be off, and can't put anything right.
pub struct WarningPopup(WeakEntity<YapApp>);

impl Render for WarningPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(16.0));
        let card = self.0.update(cx, |app, cx| {
            let issue = app.current_warning()?;
            let p = app.palette();
            Some(app.warning_card(issue, cx, p).size_full().bg(p.dialog_bg))
        });
        div().size_full().children(card.ok().flatten())
    }
}

impl Warnings {
    fn update(&mut self, issues: Vec<Issue>, now: Instant) {
        let before = std::mem::take(&mut self.issues);
        self.issues = issues
            .into_iter()
            .map(|issue| {
                let known = before.iter().find(|(old, _)| old.key == issue.key);
                let since = known.map_or(now, |(_, since)| *since);
                (issue, since)
            })
            .collect();
        // What came right and goes wrong again can be fixed the same way again.
        self.fixed.retain(|key, at| {
            *at + FIXED > now || self.issues.iter().any(|(issue, _)| issue.key == *key)
        });
    }

    /// The one to show: not answered, and there for a while. After a fix that
    /// changed nothing it says what to do by hand.
    fn current(&self, now: Instant) -> Option<Issue> {
        self.issues.iter().find_map(|(issue, since)| {
            if self.later.contains(&issue.key) || now < *since + SETTLED {
                return None;
            }
            match self.fixed.get(&issue.key) {
                Some(at) if now < *at + FIXED => None,
                Some(_) => issue.by_hand.clone().map(|detail| Issue {
                    detail,
                    fix: None,
                    ..issue.clone()
                }),
                None => Some(issue.clone()),
            }
        })
    }
}

impl YapApp {
    pub fn warns_about_routing(&self) -> bool {
        self.prefs.get(WANTED).and_then(Value::as_bool) != Some(false)
    }

    pub fn warn_about_routing(&mut self, on: bool) {
        self.prefs.set(WANTED, json!(on));
        if on {
            // Also the ones turned off one by one.
            self.prefs.set(IGNORED, Value::Null);
            self.warnings.later.clear();
        } else {
            self.warnings.issues.clear();
        }
    }

    fn ignored(&self) -> Vec<String> {
        self.prefs
            .get(IGNORED)
            .and_then(|keys| serde_json::from_value(keys.clone()).ok())
            .unwrap_or_default()
    }

    /// Takes what the engine tells of the apps' devices.
    pub fn check_routing(&mut self, routing: &RoutingState) {
        if !self.warns_about_routing() {
            return;
        }
        let settings = &self.audio.settings;
        let running = self.is_running();
        let level = |app: &crate::ipc::AppInfo, of: fn(&crate::ipc::ChannelInfo) -> f32| {
            let channel = self.channel(app.group.as_deref().unwrap_or("apps"));
            channel.filter(|c| !c.muted).map_or(0.0, of)
        };
        let shared: Vec<Shared> = self
            .apps
            .iter()
            .filter(|app| app.enabled && running)
            .map(|app| Shared {
                exe: app.exe.clone(),
                name: app.name.clone(),
                // What the engine holds back is not heard through yap.
                others: level(app, |c| {
                    if c.held.stream.is_some() {
                        0.0
                    } else {
                        c.stream
                    }
                }),
                you: level(app, |c| {
                    if c.held.monitor.is_some() {
                        0.0
                    } else {
                        c.monitor
                    }
                }),
            })
            .collect();
        let cable = self.cable_in_use().filter(|_| running);
        let headphones = &settings.headphones;
        let route = self.headphone_route().ok().filter(|_| headphones.enabled);
        let ignored = self.ignored();
        let mut found = issues(&Setup {
            routing,
            devices: &self.devices,
            input: self.used_input().filter(|_| running),
            cable: cable.as_ref(),
            shared: &shared,
            listening: running && settings.monitor_enabled,
            voice: self.channels.mic.monitor > 0.0,
            effects: route
                .as_ref()
                .map(|r| (r.carrier.id.as_str(), r.headphones.id.as_str())),
        });
        found.retain(|issue| !ignored.contains(&issue.key));
        let now = Instant::now();
        self.warnings.update(found, now);
    }

    /// Opens the popup when there is a warning, and closes it when it is
    /// answered or things came right.
    pub fn follow_popup(&mut self, cx: &mut Context<Self>) {
        let issue = self.current_warning().filter(|_| !self.warnings.closed);
        let says = issue.map(|issue| issue.title + &issue.detail);
        match (&mut self.warnings.popup, says) {
            (None, Some(says)) => {
                self.warnings.popup = Some(Popup::Opening);
                cx.spawn(async move |app, cx| {
                    let popup = cx.update(|cx| open_popup(app.clone(), cx)).await;
                    let _ = app.update(cx, |app, cx| {
                        let still_needed = !app.warnings.closed && app.current_warning().is_some();
                        match (popup, still_needed) {
                            (Some(popup), true) => {
                                app.warnings.popup = Some(Popup::Open(popup, says));
                            }
                            (Some(popup), false) => {
                                app.warnings.popup = None;
                                cx.defer(move |cx| {
                                    let _ = popup.update(cx, |_, window, _| window.remove_window());
                                });
                            }
                            (None, _) => {
                                app.warnings.popup = None;
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            (Some(Popup::Open(popup, _)), None) => {
                let popup = *popup;
                self.warnings.popup = None;
                cx.defer(move |cx| {
                    let _ = popup.update(cx, |_, window, _| window.remove_window());
                });
            }
            (Some(Popup::Open(popup, shown)), Some(says)) if *shown != says => {
                let popup = *popup;
                *shown = says;
                cx.defer(move |cx| {
                    let _ = popup.update(cx, |_, _, cx| cx.notify());
                });
            }
            _ => {}
        }
    }

    pub fn close_popup(&mut self, cx: &mut Context<Self>) {
        self.warnings.closed = true;
        self.follow_popup(cx);
    }

    fn fix_routing(&mut self, issue: &Issue) {
        self.warnings
            .fixed
            .insert(issue.key.clone(), Instant::now());
        let engine = &self.engine;
        match issue.fix.clone() {
            Some(Fix::Unshare(apps)) => {
                for exe in apps {
                    let patch = json!({ "exe": exe, "enabled": false });
                    engine.request("apps.shared", "apps.set", patch);
                }
            }
            Some(fix @ (Fix::Quiet(_) | Fix::OutOfMic(_))) => {
                let (mix, apps) = match fix {
                    Fix::OutOfMic(apps) => ("stream", apps),
                    Fix::Quiet(apps) => ("monitor", apps),
                    _ => return,
                };
                for exe in apps {
                    let app = self.apps.iter().find(|a| a.exe == exe && a.enabled);
                    if let Some(app) = app {
                        let channel = app.group.as_deref().unwrap_or("apps");
                        let patch = json!({ "id": channel, mix: 0.0 });
                        engine.request("channels.changed", "channels.set", patch);
                    }
                }
            }
            Some(Fix::MoveApps(apps, to)) => {
                for exe in apps {
                    let params = json!({ "exe": exe, "to": to });
                    engine.request("routing.fixed", "routing.moveApp", params);
                }
            }
            Some(Fix::MoveWindows { from, to, calls }) => {
                if self.audio.settings.render_device_id.is_none() {
                    // yap must not follow Windows away from its virtual mic.
                    self.configure(json!({ "renderDeviceId": from }));
                }
                let params = json!({ "from": from, "to": to, "calls": calls });
                self.engine
                    .request("routing.fixed", "routing.moveWindows", params);
            }
            Some(Fix::StopListening) => {
                if self.audio.settings.monitor_enabled {
                    self.toggle_monitor();
                }
            }
            Some(Fix::PickInput) => self.show_settings(SettingsTab::Audio),
            Some(Fix::UseInput(id)) => self.configure(json!({ "captureDeviceId": id })),
            None => {}
        }
    }

    fn current_warning(&self) -> Option<Issue> {
        if self.guide.is_some() || self.new_inputs.is_asking() {
            return None;
        }
        self.warnings.current(Instant::now())
    }

    fn warning_card(&self, issue: Issue, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let (fix, later, never) = (issue.clone(), issue.key.clone(), issue.key.clone());
        let label = issue.fix.as_ref().map(Fix::label);
        div()
            .id("warning")
            .p_4()
            .flex()
            .flex_col()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(icon("icons/speaker.svg", px(18.0), p.amber).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                text(issue.title, 13.0, p.text_primary)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(text(issue.detail, 12.0, p.text_secondary).pt_1()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .children(label.map(|label| {
                        accent_button("warning-fix", p)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.fix_routing(&fix);
                                this.follow_popup(cx);
                                cx.notify();
                            }))
                    }))
                    .child(
                        button("warning-later", p)
                            .child(if label.is_some() { "Not now" } else { "OK" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.warnings.later.insert(later.clone());
                                this.follow_popup(cx);
                                cx.notify();
                            })),
                    )
                    .when(issue.advice, |el| {
                        el.child(
                            quiet("warning-never", p)
                                .px_2()
                                .child(text("Never", 12.5, p.text_secondary))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut ignored = this.ignored();
                                    ignored.push(never.clone());
                                    this.prefs.set(IGNORED, json!(ignored));
                                    this.warnings.later.insert(never.clone());
                                    this.follow_popup(cx);
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }
}

/// In the corner where Windows shows its own notifications.
fn open_popup(app: WeakEntity<YapApp>, cx: &mut App) -> Task<Option<WindowHandle<WarningPopup>>> {
    let Some(screen) = cx.primary_display().map(|d| d.visible_bounds()) else {
        return Task::ready(None);
    };
    let (wide, high, gap) = (px(340.0), px(206.0), px(14.0));
    let corner = screen.bottom_right();
    let place = Bounds::new(
        point(corner.x - wide - gap, corner.y - high - gap),
        size(wide, high),
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(place)),
        window_background: WindowBackgroundAppearance::Opaque,
        titlebar: None,
        kind: WindowKind::PopUp,
        // Typing goes on in the window in front.
        focus: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let opening = cx.open_window(options, |_, cx| cx.new(|_| WarningPopup(app)));
    cx.spawn(async move |_| opening.await.ok())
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

    const PHONES: &str = "render:Main Output (EVO8)";
    const CARRIER: &str = "render:Loop-back (EVO8)";
    const CABLE: &str = "render:Speakers (Steam Streaming Microphone)";
    const VIRTUAL: &str = "capture:Microphone (Steam Streaming Microphone)";
    const MIC: &str = "capture:Mic (EVO8)";

    fn devices() -> Vec<AudioDeviceInfo> {
        vec![
            device("render", "Main Output (EVO8)"),
            device("render", "Loop-back (EVO8)"),
            device("render", "Speakers (Steam Streaming Microphone)"),
            device("capture", "Mic (EVO8)"),
            device("capture", "Loop-back (EVO8)"),
            device("capture", "Microphone (Steam Streaming Microphone)"),
        ]
    }

    fn app(exe: &str, output: &str, input: &str) -> AppRoute {
        let list = |id: &str| {
            let ids = (!id.is_empty()).then(|| id.to_owned());
            ids.into_iter().collect()
        };
        AppRoute {
            exe: exe.into(),
            name: exe.trim_end_matches(".exe").into(),
            outputs: list(output),
            inputs: list(input),
        }
    }

    /// A good setup, changed by `change`, and the keys of what is wrong with it.
    fn wrong(
        apps: &[AppRoute],
        shared: &[Shared],
        default: &str,
        change: impl FnOnce(&mut Setup),
    ) -> Vec<(String, Option<Fix>)> {
        let devices = devices();
        let cable = cables::find(&devices).remove(0);
        let routing = RoutingState {
            default_output: Some(default.into()),
            call_output: Some(default.into()),
            apps: apps.to_vec(),
        };
        let mut setup = Setup {
            routing: &routing,
            devices: &devices,
            input: devices.iter().find(|d| d.id == MIC),
            cable: Some(&cable),
            shared,
            listening: false,
            voice: true,
            effects: None,
        };
        change(&mut setup);
        let found = issues(&setup);
        found.into_iter().map(|i| (i.key, i.fix)).collect()
    }

    fn call() -> [AppRoute; 2] {
        [
            app("discord.exe", PHONES, VIRTUAL),
            app("music.exe", PHONES, ""),
        ]
    }

    fn shared(exe: &str, others: f32, you: f32) -> Shared {
        Shared {
            exe: exe.into(),
            name: "Music".into(),
            others,
            you,
        }
    }

    #[test]
    fn a_good_setup_gets_no_warning() {
        let music = [
            shared("music.exe", 1.0, 1.0),
            shared("discord.exe", 0.0, 0.0),
        ];
        assert_eq!(wrong(&call(), &music, PHONES, |_| {}), []);
        // Hearing yourself is fine while there is no call.
        let alone = [app("discord.exe", PHONES, "")];
        assert_eq!(wrong(&alone, &[], PHONES, |s| s.listening = true), []);
    }

    #[test]
    fn a_shared_call_goes_back_to_it() {
        let call = [
            app("Discord.exe", "", VIRTUAL),
            app("discord_media.exe", PHONES, ""),
        ];
        let shared = [shared("discord_media.exe", 0.6, 0.5)];
        let fix = Fix::Unshare(vec!["discord_media.exe".into()]);
        assert_eq!(
            wrong(&call, &shared, PHONES, |_| {}),
            [("shared Discord".into(), Some(fix.clone()))]
        );
        // What the user hears of it matters once they listen to yap.
        let quiet = Fix::Quiet(vec!["discord_media.exe".into()]);
        assert_eq!(
            wrong(&call, &shared, PHONES, |s| {
                s.listening = true;
                s.voice = false;
            }),
            [
                ("shared Discord".into(), Some(fix)),
                ("heard Discord".into(), Some(quiet)),
            ]
        );
    }

    #[test]
    fn music_in_a_shared_screen_and_in_the_mic_is_heard_twice() {
        // The call plays to the headphones and listens to all devices.
        let mut sharing = app("discord.exe", PHONES, VIRTUAL);
        sharing.outputs.push(CABLE.into());
        let music = [
            shared("music.exe", 1.0, 0.0),
            shared("game.exe", 0.0, 1.0),
            shared("discord.exe", 0.0, 0.0),
        ];
        let sharing = [sharing];
        assert_eq!(
            wrong(&sharing, &music, PHONES, |_| {}),
            [(
                "twice Discord".into(),
                Some(Fix::OutOfMic(vec!["music.exe".into()]))
            )]
        );
        // Without music in the mic, or without the screen, all is well.
        assert_eq!(wrong(&sharing, &music[1..], PHONES, |_| {}), []);
        assert_eq!(wrong(&call(), &music, PHONES, |_| {}), []);
    }

    #[test]
    fn a_shared_screen_carries_what_yap_plays() {
        assert_eq!(
            wrong(&call(), &[], PHONES, |s| s.listening = true),
            [("yourself Discord".into(), Some(Fix::StopListening))]
        );
        let through = [app("discord.exe", CARRIER, VIRTUAL)];
        assert_eq!(
            wrong(&through, &[], CARRIER, |s| {
                s.effects = Some((CARRIER, PHONES));
            }),
            [(
                "effects Discord".into(),
                Some(Fix::MoveApps(vec!["discord.exe".into()], PHONES.into()))
            )]
        );
        // One that is past the effects already is fine.
        assert_eq!(
            wrong(&call(), &[], CARRIER, |s| {
                s.effects = Some((CARRIER, PHONES));
            }),
            []
        );
    }

    #[test]
    fn what_plays_into_the_virtual_mic_is_found() {
        assert_eq!(
            wrong(&[], &[], &CABLE.to_uppercase(), |_| {}),
            [(
                "windows".into(),
                Some(Fix::MoveWindows {
                    from: CABLE.into(),
                    to: PHONES.into(),
                    calls: PHONES.into(),
                })
            )]
        );
        let apps = [app("game.exe", CABLE, "")];
        assert_eq!(
            wrong(&apps, &[], PHONES, |_| {}),
            [(
                "into mic game.exe".into(),
                Some(Fix::MoveApps(vec!["game.exe".into()], PHONES.into()))
            )]
        );
    }

    #[test]
    fn an_app_that_only_listens_to_a_device_is_fine() {
        // Discord while a screen is shared with sound: it records what every
        // device plays, which Windows shows as playing to them.
        let mut call = app("discord_media.exe", PHONES, VIRTUAL);
        call.outputs.extend([CABLE.to_owned(), CARRIER.to_owned()]);
        assert_eq!(
            wrong(&[call], &[], CARRIER, |s| {
                s.effects = Some((CARRIER, PHONES));
            }),
            []
        );
    }

    #[test]
    fn inputs_that_are_no_microphone_are_found() {
        for id in ["capture:Loop-back (EVO8)", VIRTUAL] {
            assert_eq!(
                wrong(&[], &[], PHONES, |s| {
                    s.input = s.devices.iter().find(|d| d.id == id);
                }),
                [(format!("input {id}"), Some(Fix::PickInput))]
            );
        }
        let apps = [app("zoom.exe", PHONES, MIC)];
        assert_eq!(
            wrong(&apps, &[], PHONES, |_| {}),
            [("input of Zoom".into(), None)]
        );
    }

    /// What is wrong for a GoXLR owner whose mic goes through the cable.
    fn wrong_on_goxlr(
        apps: &[AppRoute],
        default: &str,
        change: impl FnOnce(&mut Setup),
    ) -> Vec<(String, Option<Fix>)> {
        let mut devices = goxlr::tests::devices();
        devices.extend(super::tests::devices().into_iter().filter(|d| {
            // Without the other interface.
            !d.name.contains("EVO8")
        }));
        let cable = cables::find(&devices).remove(0);
        let routing = RoutingState {
            default_output: Some(default.into()),
            call_output: Some(CHAT.into()),
            apps: apps.to_vec(),
        };
        let mut setup = Setup {
            routing: &routing,
            devices: &devices,
            input: devices.iter().find(|d| d.id == CHAT_MIC),
            cable: Some(&cable),
            shared: &[],
            listening: false,
            voice: true,
            effects: None,
        };
        change(&mut setup);
        let found = issues(&setup);
        found.into_iter().map(|i| (i.key, i.fix)).collect()
    }

    const SYSTEM: &str = "render:System (TC-HELICON GoXLR)";
    const CHAT: &str = "render:Chat (TC-HELICON GoXLR)";
    const CHAT_MIC: &str = "capture:Chat Mic (TC-HELICON GoXLR)";

    #[test]
    fn a_goxlr_set_up_by_its_manual_gets_no_warning() {
        let apps = [app("discord.exe", CHAT, VIRTUAL)];
        assert_eq!(wrong_on_goxlr(&apps, SYSTEM, |_| {}), []);
    }

    #[test]
    fn a_goxlr_mix_as_the_mic_is_found() {
        for label in ["Broadcast Stream Mix", "VOD", "Sample"] {
            let id = format!("capture:{label} (TC-HELICON GoXLR)");
            assert_eq!(
                wrong_on_goxlr(&[], SYSTEM, |s| {
                    s.input = s.devices.iter().find(|d| d.id == id);
                }),
                [(format!("input {id}"), Some(Fix::UseInput(CHAT_MIC.into())))]
            );
        }
    }

    #[test]
    fn a_call_on_a_goxlr_goes_to_its_own_channel() {
        let chat = |exe: &str| Some(Fix::MoveApps(vec![exe.into()], CHAT.into()));
        // Into the virtual mic, with a game next to it.
        let apps = [
            app("discord.exe", CABLE, VIRTUAL),
            app("game.exe", CABLE, ""),
        ];
        assert_eq!(
            wrong_on_goxlr(&apps, SYSTEM, |_| {}),
            [
                ("into mic discord.exe".into(), chat("discord.exe")),
                (
                    "into mic game.exe".into(),
                    Some(Fix::MoveApps(vec!["game.exe".into()], SYSTEM.into()))
                ),
            ]
        );
        // Windows as a whole.
        assert_eq!(
            wrong_on_goxlr(&[], CABLE, |_| {}),
            [(
                "windows".into(),
                Some(Fix::MoveWindows {
                    from: CABLE.into(),
                    to: SYSTEM.into(),
                    calls: CHAT.into(),
                })
            )]
        );
        // Through the headphone effects.
        let apps = [app("discord.exe", "render:carrier", VIRTUAL)];
        assert_eq!(
            wrong_on_goxlr(&apps, "render:carrier", |s| {
                s.effects = Some(("render:carrier", SYSTEM));
            }),
            [("effects Discord".into(), chat("discord.exe"))]
        );
    }

    #[test]
    fn a_warning_waits_and_then_tells_what_to_do_by_hand() {
        let issue = Issue {
            key: "a".into(),
            title: "A".into(),
            detail: "Fix me".into(),
            fix: Some(Fix::StopListening),
            by_hand: Some("Do it yourself".into()),
            advice: false,
        };
        let mut warnings = Warnings::default();
        let start = Instant::now();
        warnings.update(vec![issue.clone()], start);
        assert_eq!(warnings.current(start), None);
        let shown = start + SETTLED;
        warnings.update(vec![issue.clone()], shown);
        assert_eq!(warnings.current(shown), Some(issue.clone()));

        warnings.fixed.insert("a".into(), shown);
        assert_eq!(warnings.current(shown), None);
        let later = shown + FIXED;
        warnings.update(vec![issue.clone()], later);
        let by_hand = warnings.current(later).expect("still wrong");
        assert_eq!(by_hand.detail, "Do it yourself");
        assert_eq!(by_hand.fix, None);

        warnings.later.insert("a".into());
        assert_eq!(warnings.current(later), None);
        // Right in the meantime: the fix is offered again next time.
        warnings.later.clear();
        warnings.update(Vec::new(), later + FIXED);
        warnings.update(vec![issue.clone()], later + FIXED);
        assert_eq!(warnings.current(later + FIXED * 2), Some(issue));
    }
}
