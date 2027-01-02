//! Asks about a microphone that was not there before, once: use it, or keep
//! the current one. Nothing switches by itself.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::YapApp;
use crate::cables;
use crate::goxlr;
use crate::icons::icon;
use crate::ipc::AudioDeviceInfo;
use crate::scale::px;
use crate::store::Prefs;
use crate::theme::Palette;
use crate::ui::{button, text};

/// Every input that was ever listed, so each is asked about once.
const SEEN: &str = "InputsSeen";
const MOST_SEEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Seen {
    id: String,
    name: String,
}

impl Seen {
    fn new(device: &AudioDeviceInfo) -> Self {
        Self {
            id: device.id.clone(),
            name: plain(&device.name),
        }
    }

    /// Windows gives a device a new ID in another USB port, so the name
    /// counts too.
    fn is(&self, device: &AudioDeviceInfo) -> bool {
        self.id.eq_ignore_ascii_case(&device.id) || self.name == plain(&device.name)
    }
}

/// A device without the number Windows adds to one it has met before: "2- Blue
/// Yeti" is "Blue Yeti".
fn unnumbered(device: &str) -> &str {
    match device.split_once("- ") {
        Some((number, rest))
            if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) =>
        {
            rest
        }
        _ => device,
    }
}

/// The name to compare by.
fn plain(name: &str) -> String {
    let (label, device) = cables::split_name(name);
    format!("{label} ({})", unnumbered(device)).to_lowercase()
}

/// How to name `device`, where `other` is named too: by its line when both
/// belong to the same interface.
fn short_name<'a>(device: &'a AudioDeviceInfo, other: &AudioDeviceInfo) -> &'a str {
    let (label, hardware) = cables::split_name(&device.name);
    if hardware.is_empty() || hardware == cables::split_name(&other.name).1 {
        label
    } else {
        unnumbered(hardware)
    }
}

/// Whether someone could speak into it: not a cable, nor what the speakers
/// play, nor a mix a GoXLR makes.
fn is_microphone(device: &AudioDeviceInfo) -> bool {
    let name = device.name.to_lowercase();
    device.flow == "capture"
        && !cables::is_silent(device)
        && !name.contains("stereo mix")
        && !goxlr::is_mix(device)
}

/// The microphones in `devices` that are not in `seen`, which then has them.
/// The first list there ever is holds nothing new.
fn note(seen: &mut Option<Vec<Seen>>, devices: &[AudioDeviceInfo]) -> Vec<AudioDeviceInfo> {
    let inputs: Vec<&AudioDeviceInfo> = devices.iter().filter(|d| is_microphone(d)).collect();
    if inputs.is_empty() {
        return Vec::new();
    }
    let first = seen.is_none();
    let seen = seen.get_or_insert_default();
    let mut new = Vec::new();
    for device in inputs {
        if !seen.iter().any(|known| known.is(device)) {
            new.push(device.clone());
        }
        if !seen.contains(&Seen::new(device)) {
            seen.push(Seen::new(device));
        }
    }
    let extra = seen.len().saturating_sub(MOST_SEEN);
    seen.drain(..extra);
    if first { Vec::new() } else { new }
}

/// One question per device: an audio interface arrives with several inputs,
/// of which the default or else the first is offered.
fn one_per_device(new: Vec<AudioDeviceInfo>) -> Vec<AudioDeviceInfo> {
    let mut asked: Vec<AudioDeviceInfo> = Vec::new();
    for device in new {
        let name = plain(&device.name);
        let hardware = cables::split_name(&name).1.to_owned();
        let same = asked.iter_mut().find(|other| {
            let other = plain(&other.name);
            !hardware.is_empty() && cables::split_name(&other).1 == hardware
        });
        match same {
            Some(other) if device.is_default => *other = device,
            Some(_) => {}
            None => asked.push(device),
        }
    }
    asked
}

/// Microphones to ask about, oldest first.
#[derive(Default)]
pub struct NewInputs {
    asking: Vec<AudioDeviceInfo>,
}

impl NewInputs {
    pub fn is_asking(&self) -> bool {
        !self.asking.is_empty()
    }

    /// Takes a new list of devices, with the input in use.
    pub fn update(&mut self, prefs: &mut Prefs, devices: &[AudioDeviceInfo], used: Option<&str>) {
        let mut seen: Option<Vec<Seen>> = prefs
            .get(SEEN)
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let before = seen.clone();
        let new = note(&mut seen, devices);
        if seen != before {
            prefs.set(SEEN, seen.map_or(Value::Null, |seen| json!(seen)));
        }
        self.asking.extend(one_per_device(new));
        // One that was unplugged again, or is in use already, needs no answer.
        self.asking.retain(|asked| {
            devices.iter().any(|d| d.id == asked.id)
                && !used.is_some_and(|used| used.eq_ignore_ascii_case(&asked.id))
        });
    }
}

impl YapApp {
    /// The input yap uses, or the one it follows Windows to.
    pub fn used_input(&self) -> Option<&AudioDeviceInfo> {
        let chosen = self.audio.settings.capture_device_id.as_deref();
        self.devices
            .iter()
            .filter(|d| d.flow == "capture")
            .find(|d| match chosen {
                Some(id) => d.id.eq_ignore_ascii_case(id),
                None => d.is_default,
            })
    }

    pub fn look_for_new_inputs(&mut self) {
        let used = self.used_input().map(|device| device.id.clone());
        self.new_inputs
            .update(&mut self.prefs, &self.devices, used.as_deref());
    }

    fn answer_new_input(&mut self, switch: bool) {
        if self.new_inputs.asking.is_empty() {
            return;
        }
        let device = self.new_inputs.asking.remove(0);
        if switch {
            self.configure(json!({ "captureDeviceId": device.id }));
        }
    }

    pub fn render_new_input(&self, cx: &mut Context<Self>, p: Palette) -> Option<AnyElement> {
        let device = self.new_inputs.asking.first()?;
        let used = self.used_input();
        // Picked from a menu in the meantime.
        if self.guide.is_some()
            || self.menu.is_some()
            || used.is_some_and(|used| used.id == device.id)
        {
            return None;
        }
        let (label, hardware) = cables::split_name(&device.name);
        let name = if hardware.is_empty() {
            label.to_owned()
        } else {
            format!("{}, {label}", unnumbered(hardware))
        };
        let keep = match used {
            Some(used) => format!("Keep {}", short_name(used, device)),
            None => "Not now".to_owned(),
        };
        Some(
            div()
                .id("new-input")
                .absolute()
                .left_3()
                .bottom(px(72.0))
                // Beside the plugin window, which would cover it.
                .w(px(300.0))
                .p_4()
                .rounded(px(12.0))
                .bg(p.dialog_bg)
                .shadow_lg()
                .occlude()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(icon("icons/mic.svg", px(18.0), p.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    text("New microphone", 13.0, p.text_primary)
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                                .child(text(name, 12.0, p.text_secondary).truncate()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .id("new-input-use")
                                .h(px(34.0))
                                .px_4()
                                .flex_none()
                                .rounded(px(8.0))
                                .bg(p.accent)
                                .hover(move |s| s.bg(p.accent.opacity(0.88)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .child(
                                    text("Switch to it", 12.5, p.on_accent)
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.answer_new_input(true);
                                    cx.notify();
                                })),
                        )
                        .child(
                            button("new-input-keep", p)
                                .flex_1()
                                .min_w_0()
                                .child(div().min_w_0().truncate().child(keep))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.answer_new_input(false);
                                    cx.notify();
                                })),
                        ),
                )
                .when(self.new_inputs.asking.len() > 1, |el| {
                    let more = self.new_inputs.asking.len() - 1;
                    el.child(text(
                        format!("{more} more after this"),
                        11.0,
                        p.text_tertiary,
                    ))
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(id: &str, name: &str) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.into(),
            name: name.into(),
            flow: "capture".into(),
            is_default: false,
        }
    }

    fn ids(devices: &[AudioDeviceInfo]) -> Vec<&str> {
        devices.iter().map(|d| d.id.as_str()).collect()
    }

    #[test]
    fn each_new_microphone_is_asked_about_once() {
        let mut seen = None;
        let evo = input("1", "Mic 1 (EVO8)");
        // What is there the first time is not new, and no inputs say nothing.
        assert!(note(&mut seen, &[]).is_empty());
        assert!(seen.is_none());
        assert!(note(&mut seen, std::slice::from_ref(&evo)).is_empty());

        let yeti = input("2", "Microphone (Blue Yeti)");
        assert_eq!(ids(&note(&mut seen, &[evo.clone(), yeti.clone()])), ["2"]);
        assert!(note(&mut seen, &[evo.clone(), yeti]).is_empty());
        // Unplugged, and back in another port.
        assert!(note(&mut seen, std::slice::from_ref(&evo)).is_empty());
        let moved = input("3", "Microphone (2- Blue Yeti)");
        assert!(note(&mut seen, &[evo, moved]).is_empty());
    }

    #[test]
    fn a_goxlr_is_asked_about_by_its_mic() {
        let others = || vec![input("1", "Microphone (Blue Yeti)")];
        let mut seen = None;
        note(&mut seen, &others());
        let mut plugged_in = others();
        plugged_in.extend(goxlr::tests::devices());
        let asked = one_per_device(note(&mut seen, &plugged_in));
        assert_eq!(ids(&asked), ["capture:Chat Mic (TC-HELICON GoXLR)"]);
    }

    #[test]
    fn names_tell_the_two_inputs_apart() {
        let yeti = input("1", "Microphone (2- Blue Yeti)");
        let first = input("2", "Mic 1 (2- EVO8)");
        let second = input("3", "Mic 2 (2- EVO8)");
        assert_eq!(short_name(&yeti, &first), "Blue Yeti");
        assert_eq!(short_name(&first, &yeti), "EVO8");
        assert_eq!(short_name(&first, &second), "Mic 1");
    }

    #[test]
    fn cables_and_loopbacks_are_no_microphones() {
        let mut seen = Some(Vec::new());
        let mut speakers = input("1", "Speakers (Realtek Audio)");
        speakers.flow = "render".into();
        let others = [
            speakers,
            input("2", "CABLE Output (VB-Audio Virtual Cable)"),
            input("3", "Microphone (Steam Streaming Microphone)"),
            input("4", "Loop-back (EVO8)"),
            input("5", "Stereo Mix (Realtek Audio)"),
        ];
        assert!(note(&mut seen, &others).is_empty());
    }

    #[test]
    fn an_interface_with_several_inputs_is_one_question() {
        let mut second = input("2", "Line 3/4 (EVO8)");
        let first = input("1", "Mic 1/2 (EVO8)");
        let other = input("3", "Headset (Jabra)");
        let new = vec![first.clone(), second.clone(), other.clone()];
        assert_eq!(ids(&one_per_device(new)), ["1", "3"]);
        second.is_default = true;
        assert_eq!(ids(&one_per_device(vec![first, second, other])), ["2", "3"]);
    }

    #[test]
    fn a_question_ends_when_the_device_goes_or_is_used() {
        let mut prefs = Prefs::load(false);
        prefs.set(SEEN, json!([]));
        let devices = [input("1", "Mic (A)"), input("2", "Mic (B)")];
        let mut inputs = NewInputs::default();
        inputs.update(&mut prefs, &devices, Some("1"));
        assert_eq!(ids(&inputs.asking), ["2"]);
        inputs.update(&mut prefs, &devices[..1], Some("1"));
        assert!(inputs.asking.is_empty());
        // Asked about once, also when it comes back.
        inputs.update(&mut prefs, &devices, Some("1"));
        assert!(inputs.asking.is_empty());
    }
}
