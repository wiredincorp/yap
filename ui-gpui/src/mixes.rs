//! The user's own mixes: each is a strip in the mixer with a level for the
//! mic and every channel, and plays into devices of its own, such as a second
//! cable for a recorder. Also taking shared apps off the speakers.

use std::collections::HashMap;

use gpui::{Context, MouseButton, div, prelude::*};
use serde_json::json;

use crate::app::{EditTarget, YapApp};
use crate::cables;
use crate::goxlr;
use crate::icons::icon;
use crate::ipc::{AudioDeviceInfo, MixInfo};
use crate::menu::{Action, Item, MenuKind, item};
use crate::mixer::{quiet_button, strip_name, strip_top};
use crate::scale::px;
use crate::strips::keep_strip;
use crate::theme::Palette;
use crate::ui::{id, lit_button, quiet, text};
use crate::values::ValueId;

/// As many as the engine has room for.
pub const MAX_MIXES: usize = 4;
const MAX_OUTPUTS: usize = 4;
/// A level in a mix with its name.
const LEVEL: f32 = 48.0;
/// All of a mix but its levels, without its line of status.
const FRAME: f32 = 148.0;
const STATUS: f32 = 24.0;

fn same(a: &str, b: Option<&str>) -> bool {
    b.is_some_and(|b| a.eq_ignore_ascii_case(b))
}

impl YapApp {
    pub fn mix(&self, id: &str) -> Option<&MixInfo> {
        self.channels.mixes.iter().find(|mix| mix.id == id)
    }

    /// Makes a mix that starts out as what others hear.
    pub fn add_mix(&mut self, name: &str, cx: &mut Context<Self>) {
        self.ask_engine(
            "mixes.add",
            json!({ "name": name }),
            cx,
            |this, value, _| {
                let levels: HashMap<&str, f32> = this
                    .channels
                    .channels
                    .iter()
                    .map(|c| (c.id.as_str(), c.stream.clamp(0.0, 1.0)))
                    .collect();
                this.engine.request(
                    "channels.changed",
                    "mixes.set",
                    json!({
                        "id": value["id"],
                        "mic": this.channels.mic.stream.clamp(0.0, 1.0),
                        "levels": levels,
                    }),
                );
            },
        );
    }

    /// What already plays on a device, which a mix or a hidden app would be
    /// heard along with.
    fn taken_by(&self, device: &AudioDeviceInfo, mix: Option<&str>) -> Option<String> {
        let settings = &self.audio.settings;
        let is = |id: Option<&str>| same(&device.id, id);
        let output = settings
            .render_device_id
            .as_deref()
            .or_else(|| self.default_device("render").map(|d| d.id.as_str()));
        if is(output) {
            return Some("Your mic goes here".into());
        }
        if is(settings.monitor_device_id.as_deref()) {
            return Some("You hear this one".into());
        }
        if settings.headphones.enabled
            && self
                .headphone_route()
                .is_ok_and(|r| r.carrier.id == device.id || r.headphones.id == device.id)
        {
            return Some("Used by the headphone effects".into());
        }
        self.channels
            .mixes
            .iter()
            .filter(|m| Some(m.id.as_str()) != mix)
            .find(|m| m.outputs.iter().any(|o| is(Some(&o.device_id))))
            .map(|m| format!("{} plays here", m.name))
    }

    /// Where a mix can play. Cables come first: other apps can pick those.
    pub fn mix_output_items(&self, id: &str) -> Vec<Item> {
        let Some(mix) = self.mix(id) else {
            return Vec::new();
        };
        let mut devices: Vec<&AudioDeviceInfo> =
            self.devices.iter().filter(|d| d.flow == "render").collect();
        devices.sort_by_key(|d| !cables::is_cable_endpoint(d));
        let outputs = |without: &str| -> Vec<serde_json::Value> {
            mix.outputs
                .iter()
                .filter(|o| !same(without, Some(&o.device_id)))
                .map(|o| json!({ "deviceId": o.device_id, "deviceName": o.device_name }))
                .collect()
        };
        let mut items: Vec<Item> = devices
            .iter()
            .map(|device| {
                let on = mix
                    .outputs
                    .iter()
                    .any(|o| same(&device.id, Some(&o.device_id)));
                let taken = (!on).then(|| self.taken_by(device, Some(id))).flatten();
                let mut chosen = outputs(&device.id);
                if !on {
                    chosen.push(json!({ "deviceId": device.id, "deviceName": device.name }));
                }
                let full = chosen.len() > MAX_OUTPUTS;
                let (label, name) = cables::split_name(&device.name);
                let action = Action::Mix(json!({ "id": id, "outputs": chosen }));
                item("", label, action)
                    .detail(taken.clone().unwrap_or_else(|| name.to_owned()))
                    .checked(on)
                    .taken(taken.is_some() || full)
            })
            .collect();
        // One that was unplugged can still be taken off.
        for output in &mix.outputs {
            if !devices.iter().any(|d| same(&d.id, Some(&output.device_id))) {
                let action =
                    Action::Mix(json!({ "id": id, "outputs": outputs(&output.device_id) }));
                let name = output.device_name.clone().unwrap_or("An output".into());
                items.push(item("", name, action).detail("Not connected").checked(true));
            }
        }
        items
    }

    /// Outputs nobody listens to, the likeliest first. All channels of a GoXLR
    /// come out of its headphones, also those that are not the default.
    fn quiet_outputs(&self) -> Vec<&AudioDeviceInfo> {
        let mut devices: Vec<&AudioDeviceInfo> = self
            .devices
            .iter()
            .filter(|d| d.flow == "render" && !d.is_default && !goxlr::is_goxlr(d))
            .filter(|d| self.taken_by(d, None).is_none())
            .collect();
        devices.sort_by_key(|d| !cables::is_silent(d));
        devices
    }

    pub fn quiet_output_items(&self) -> Vec<Item> {
        self.quiet_outputs()
            .into_iter()
            .map(|device| {
                let (label, name) = cables::split_name(&device.name);
                let action = Action::QuietOutput(device.id.clone(), device.name.clone());
                item("", label, action)
                    .detail(name)
                    .checked(same(&device.id, self.app_output.device_id.as_deref()))
            })
            .collect()
    }

    /// Hiding the shared apps of one strip from the speakers.
    pub fn speaker_items(&self, channel: &str) -> Vec<Item> {
        const SECTION: &str = "Hide from your speakers";
        let output = &self.app_output;
        let mut items: Vec<Item> = self
            .apps_in(channel)
            .map(|app| {
                let hidden = app.off_speakers && output.enabled;
                let detail = match (hidden, app.speakers_off) {
                    (false, _) => "You and others hear it",
                    (true, true) => "Only others hear it",
                    (true, false) => app
                        .output_error
                        .as_deref()
                        .or(output.problem.as_deref())
                        .unwrap_or("Moves when it plays"),
                };
                item(
                    SECTION,
                    app.name.clone(),
                    Action::HideApp(app.exe.clone(), !hidden),
                )
                .detail(detail)
                .icon("icons/app.svg")
                .image(self.app_icon(app.path.as_deref()))
                .checked(hidden)
            })
            .collect();
        if items.is_empty() {
            return items;
        }
        if output.enabled && output.device_id.is_some() {
            let name = output.device_name.as_deref().unwrap_or("an unused output");
            items.push(
                item(
                    SECTION,
                    "Hidden apps play to",
                    Action::Open(MenuKind::QuietOutput),
                )
                .detail(name)
                .icon("icons/cable.svg"),
            );
        }
        items
    }

    pub fn hide_app(&mut self, exe: &str, on: bool) {
        if on && !self.app_output.available {
            return self.say("Windows no longer lets yap move apps between outputs.");
        }
        if on && (!self.app_output.enabled || self.app_output.device_id.is_none()) {
            let Some(device) = self.quiet_outputs().first().map(|d| (*d).clone()) else {
                return self.say(
                    "This needs an output you don't listen to, such as a spare virtual cable.",
                );
            };
            let (label, _) = cables::split_name(&device.name);
            self.say(format!(
                "Hidden apps play to {label}, which you don't hear."
            ));
            self.engine.request(
                "apps",
                "apps.setOutput",
                json!({ "enabled": true, "deviceId": device.id, "deviceName": device.name }),
            );
        }
        if let Some(app) = self.apps.iter_mut().find(|a| a.exe == exe) {
            app.off_speakers = on;
        }
        self.engine
            .request("apps", "apps.set", json!({ "exe": exe, "offSpeakers": on }));
    }

    /// What there is to say about a mix, and whether it is a problem.
    fn mix_status(&self, mix: &MixInfo) -> (String, bool) {
        if let Some(problem) = mix.outputs.iter().find_map(|o| o.error.clone()) {
            return (problem, true);
        }
        // What other apps pick to hear it, once it plays into a cable.
        let heard_as = mix.outputs.iter().find_map(|o| {
            let recording = o.recording_id.as_deref()?;
            let device = self.devices.iter().find(|d| same(&d.id, Some(recording)))?;
            Some(cables::split_name(&device.name).0.to_owned())
        });
        match heard_as {
            Some(name) => (format!("Apps pick “{name}”"), false),
            None if mix.outputs.is_empty() => ("Choose where it plays".to_owned(), true),
            None => (String::new(), false),
        }
    }

    fn mix_frame(&self, mix: &MixInfo) -> f32 {
        let status = !self.mix_status(mix).0.is_empty();
        FRAME + if status { STATUS } else { 0.0 }
    }

    /// How high a mix is with all its levels in sight.
    pub fn mix_height(&self, mix: &MixInfo) -> f32 {
        // The mic is one more.
        self.mix_frame(mix) + LEVEL * (self.shown_channels().count() + 1) as f32
    }

    /// The strip of one of the user's own mixes. In one that is `tall`,
    /// whole levels fill the room, so none is cut off.
    pub fn render_mix(
        &mut self,
        mix: &MixInfo,
        tall: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let typing = self.typing(&EditTarget::MixName(Some(mix.id.clone())));
        let anchor = format!("mix {}", mix.id);
        let outputs = format!("mix outputs {}", mix.id);
        let muted = mix.muted;
        let names: Vec<(String, String)> = std::iter::once(("mic".to_owned(), "Mic".to_owned()))
            .chain(
                self.shown_channels()
                    .map(|c| (c.id.clone(), c.name.clone())),
            )
            .collect();
        let mut levels = div()
            .id(id(format!("{anchor} levels")))
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let room = (tall - self.mix_frame(mix)).max(LEVEL);
        let fit = ((room / LEVEL + 0.01) as usize).max(1);
        let height = if names.len() > fit {
            room / fit as f32
        } else {
            LEVEL
        };
        for (channel, name) in names {
            let value = ValueId::MixLevel(mix.id.clone(), channel);
            levels = levels.child(
                div()
                    .flex_none()
                    .h(px(height))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(text(name, 12.0, p.text_secondary).min_w_0().truncate())
                            .child(self.value_chip(&value, 11.5, cx, p)),
                    )
                    .child(self.slider(value, cx, p)),
            );
        }
        let (status, problem) = self.mix_status(mix);
        let ink = if problem { p.amber } else { p.text_tertiary };
        let place = match &mix.outputs[..] {
            [] => "No output".to_owned(),
            [output] => output
                .device_name
                .as_deref()
                .map_or("Output", |name| cables::split_name(name).0)
                .to_owned(),
            many => format!("{} outputs", many.len()),
        };
        let (output_id, output_anchor) = (mix.id.clone(), outputs.clone());
        let mute = Action::Mix(json!({ "id": mix.id, "muted": !muted }));
        let face = icon(
            "icons/sliders.svg",
            px(22.0),
            if muted { p.text_tertiary } else { p.accent },
        );
        let menu = self.strip_menu(&mix.id, MenuKind::Mix(mix.id.clone()), cx, p);
        let name = match typing {
            Some(line) => Self::typed_line(line, 13.0, p)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            None => strip_name(mix.name.clone(), muted, p),
        };
        let mute_key = format!("mute mix {}", mix.id);
        let mute_button = if muted {
            lit_button(id(mute_key), true, p)
                .h(px(24.0))
                .text_size(px(11.5))
                .child("Muted")
        } else {
            let group = format!("strip {}", mix.id);
            quiet_button(mute_key, group, p.text_tertiary, p).child("Mute")
        };
        self.strip_ground(&mix.id, cx, p)
            .p_3()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .h(px(50.0))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(strip_top(face.into_any_element(), Some(menu)))
                    .child(name),
            )
            .child(
                quiet(id(outputs.clone()), p)
                    .relative()
                    .h(px(26.0))
                    .max_w_full()
                    .flex_none()
                    .px_2()
                    .gap(px(6.0))
                    .child(self.track(outputs))
                    .on_mouse_down(MouseButton::Left, keep_strip)
                    .child(icon("icons/cable.svg", px(13.0), p.text_secondary))
                    .child(text(place, 12.0, p.text_primary).min_w_0().truncate())
                    .child(icon("icons/chevron-down.svg", px(11.0), p.text_secondary))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let kind = MenuKind::MixOutputs(output_id.clone());
                        this.open_menu(kind, &output_anchor, window);
                        cx.notify();
                    })),
            )
            .when(!status.is_empty(), |el| {
                el.child(text(status, 11.0, ink).flex_none())
            })
            .child(levels)
            .child(
                mute_button
                    .w(px(56.0))
                    .on_mouse_down(MouseButton::Left, keep_strip)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.run(mute.clone(), window, cx)),
                    ),
            )
    }
}
