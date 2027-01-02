//! Your microphone, your headphones and the virtual mic, each on a wheel that
//! rolls under the pointer and comes to rest on a device. It has the whole
//! window to itself. What a wheel rests on is used a moment later, so rolling
//! past a device does not switch to it.

use std::time::Instant;

use gpui::{
    AnyElement, Context, Div, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, ScrollEvent,
    Window, div, prelude::*,
};
use serde_json::json;

use crate::app::{Drag, YapApp};
use crate::cables;
use crate::goxlr;
use crate::icons::icon;
use crate::ipc::AudioDeviceInfo;
use crate::menu::MenuKind;
use crate::motion;
use crate::rows::Spring;
use crate::scale::{dp, px, title_height};
use crate::theme::{Palette, take_keyboard};
use crate::ui::{accent_button, id, quiet, text, title};

/// From one row to the next at the front of a wheel.
const ROW: f32 = 34.0;
/// How far the wheel turns from one row to the next, in radians.
const TURN: f32 = 0.36;
/// The most of a wheel there is to see.
const TALL: f32 = 206.0;
/// How long a wheel rests on a device before it is used, in seconds.
const SETTLE: f32 = 0.35;
/// How long a touchpad is quiet before the wheel falls into place.
const LIFTED: f32 = 0.12;
/// How long to wait for a device to be used before going back to the old one.
const GIVE_UP: f32 = 4.0;
/// How far the pointer moves before a press turns the wheel.
const SLOP: f32 = 4.0;
/// The widest a wheel gets, and the least a window needs for all three.
const COLUMN: f32 = 250.0;
const BESIDE: f32 = 660.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Mic,
    Headphones,
    Cable,
}

impl Part {
    const ALL: [Self; 3] = [Self::Mic, Self::Headphones, Self::Cable];

    fn label(self) -> &'static str {
        match self {
            Self::Mic => "Mic",
            Self::Headphones => "Headphones",
            Self::Cable => "Virtual mic",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Mic => "icons/mic.svg",
            Self::Headphones => "icons/headphones.svg",
            Self::Cable => "icons/cable.svg",
        }
    }

    /// Where its wheel is on screen.
    fn anchor(self) -> &'static str {
        match self {
            Self::Mic => "wheel mic",
            Self::Headphones => "wheel headphones",
            Self::Cable => "wheel cable",
        }
    }
}

/// A device on a wheel. Without an ID it is Windows' default, or none at all.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    id: Option<String>,
    name: String,
    detail: String,
}

/// Where a wheel is, counted in rows.
#[derive(Default)]
struct Wheel {
    ids: Vec<Option<String>>,
    at: Spring,
    /// The row it comes to rest on.
    to: usize,
    /// The row in use.
    current: usize,
    held: bool,
    /// Moved by a touchpad, and for how long that has been quiet.
    free: Option<f32>,
    /// The user moved it since it last chose.
    touched: bool,
    rested: f32,
    /// How long ago it asked for the device it rests on.
    asked: Option<f32>,
    /// Parts of a step of the mouse's wheel.
    notch: f32,
    before: f32,
}

impl Wheel {
    fn last(&self) -> usize {
        self.ids.len().saturating_sub(1)
    }

    fn touch(&mut self) {
        self.touched = true;
        self.asked = None;
        self.rested = 0.0;
    }

    /// On by whole rows.
    fn turn(&mut self, rows: i32) {
        self.touch();
        self.free = None;
        self.to = self
            .to
            .saturating_add_signed(rows as isize)
            .min(self.last());
    }

    fn roll_to(&mut self, row: usize) {
        self.touch();
        self.free = None;
        self.to = row.min(self.last());
    }

    /// Along with a finger. Past either end it gives way less.
    fn pull(&mut self, rows: f32) {
        self.touch();
        let last = self.last() as f32;
        let at = self.at.at;
        let past = (at <= 0.0 && rows < 0.0) || (at >= last && rows > 0.0);
        let by = if past { rows * 0.3 } else { rows };
        self.at.at = (at + by).clamp(-0.8, last + 0.8);
    }

    /// Lets go of it: it rolls on as fast as it was, to a row.
    fn release(&mut self) {
        self.held = false;
        self.to = self.nearest(self.at.at + self.at.speed * 0.16);
    }

    fn nearest(&self, at: f32) -> usize {
        at.round().clamp(0.0, self.last() as f32) as usize
    }

    /// One frame. Returns whether it goes on, and the row to use now.
    fn step(&mut self, ids: &[Option<String>], current: usize, dt: f32) -> (bool, Option<usize>) {
        if self.ids != ids {
            // A device came or went: what the user is on stays under them.
            let on = self.ids.get(self.to).filter(|_| self.touched);
            let kept = on.and_then(|on| ids.iter().position(|id| id == on));
            let fresh = self.ids.is_empty();
            self.ids = ids.to_vec();
            self.current = current;
            self.to = kept.unwrap_or(current);
            self.touched &= kept.is_some();
            self.asked = None;
            // It rolls into place when it is first seen.
            let from = if fresh { self.last().min(2) } else { 0 };
            self.at = Spring::new(self.to as f32 + from as f32);
        }
        if self.current != current {
            self.current = current;
            self.asked = None;
            if !self.touched {
                self.to = current;
            }
        }
        if self.held {
            let speed = (self.at.at - self.before) / dt;
            self.at.speed += (speed - self.at.speed) * (1.0 - (-dt / 0.04).exp());
            self.before = self.at.at;
            return (true, None);
        }
        if let Some(quiet) = &mut self.free {
            *quiet += dt;
            if *quiet < LIFTED {
                return (true, None);
            }
            self.free = None;
            self.to = self.nearest(self.at.at);
        }
        if self.at.advance(self.to as f32, 15.0, dt) {
            self.rested = 0.0;
            return (true, None);
        }
        if self.to == self.current {
            self.touched = false;
            self.asked = None;
            return (false, None);
        }
        if let Some(since) = &mut self.asked {
            *since += dt;
            if *since > GIVE_UP {
                self.asked = None;
                self.to = self.current;
            }
            return (true, None);
        }
        self.rested += dt;
        if self.rested < SETTLE {
            return (true, None);
        }
        (true, self.take())
    }

    /// The row to use, when it is another than before.
    fn take(&mut self) -> Option<usize> {
        let chosen = (self.touched && self.to != self.current).then_some(self.to);
        self.touched = false;
        self.rested = 0.0;
        self.asked = Some(0.0);
        chosen
    }

    /// Where it is drawn: it lingers on each row and hurries between them,
    /// which feels like notches.
    fn shown(&self) -> f32 {
        let row = self.at.at.floor();
        let between = self.at.at - row;
        let notched = between * between * (3.0 - 2.0 * between);
        row + between + (notched - between) * 0.6
    }
}

/// How far from the middle of a wheel a row is, and how much it faces the
/// viewer, 0 to 1. None when it is on the far side.
fn place(rows: f32) -> Option<(f32, f32)> {
    let angle = rows * TURN;
    let facing = angle.cos();
    (angle.abs() < std::f32::consts::FRAC_PI_2 && facing > 0.08)
        .then(|| (ROW / TURN.sin() * angle.sin(), facing))
}

/// Which row is at `y` from the middle, counted from the one there.
fn row_at(y: f32) -> f32 {
    (y * TURN.sin() / ROW).clamp(-1.0, 1.0).asin() / TURN
}

/// A press on a wheel.
pub struct WheelDrag {
    part: Part,
    start: f32,
    at: f32,
    moved: bool,
}

pub struct DevicePage {
    /// The one the keyboard turns, and the only one in a narrow window.
    part: Part,
    wheels: [Wheel; 3],
    opened: Instant,
}

impl DevicePage {
    fn wheel(&mut self, part: Part) -> &mut Wheel {
        &mut self.wheels[part as usize]
    }
}

impl YapApp {
    pub fn open_devices(&mut self, part: Part, window: &Window) {
        self.menu = None;
        self.edit = None;
        take_keyboard(window);
        self.device_page = Some(DevicePage {
            part,
            wheels: Default::default(),
            opened: Instant::now(),
        });
    }

    /// Back to the page before. What a wheel is on is used, unless the user
    /// backs out of it.
    pub fn close_devices(&mut self, keep: bool) {
        let Some(mut page) = self.device_page.take() else {
            return;
        };
        self.menu = None;
        self.page_at = Instant::now();
        self.page_dir = 0.0;
        for part in Part::ALL.into_iter().filter(|_| keep) {
            let wheel = page.wheel(part);
            if let Some(id) = wheel.take().and_then(|row| wheel.ids.get(row).cloned()) {
                self.use_device(part, id.as_deref());
            }
        }
    }

    /// What is on a wheel, and which of it is in use.
    fn device_entries(&self, part: Part) -> (Vec<Entry>, usize) {
        let settings = &self.audio.settings;
        let none = |name: &str, detail: String| Entry {
            id: None,
            name: name.into(),
            detail,
        };
        let default = |flow: &str| {
            let device = self.default_device(flow);
            none(
                "Windows default",
                device.map_or_else(String::new, |d| d.name.clone()),
            )
        };
        // A GoXLR's mixes are in the way of its mic. Picked on purpose, one stays.
        let mix = |d: &AudioDeviceInfo| {
            let used = settings.capture_device_id.as_deref();
            goxlr::is_mix(d) && !used.is_some_and(|id| id.eq_ignore_ascii_case(&d.id))
        };
        let devices = |flow: &'static str| {
            self.devices
                .iter()
                .filter(move |d| d.flow == flow && !cables::is_silent(d) && !mix(d))
                .map(|d| {
                    let (name, detail) = cables::split_name(&d.name);
                    Entry {
                        id: Some(d.id.clone()),
                        name: name.into(),
                        detail: detail.into(),
                    }
                })
        };
        let (mut entries, used) = match part {
            Part::Mic => {
                let mut entries = vec![default("capture")];
                entries.extend(devices("capture"));
                (entries, settings.capture_device_id.clone())
            }
            Part::Headphones if settings.headphones.enabled => {
                let route = self.headphone_route().ok();
                let used = route.map(|route| route.headphones.id);
                let used = used.or_else(|| settings.headphones.output_device_id.clone());
                (devices("render").collect(), used)
            }
            Part::Headphones => {
                let mut entries = vec![default("render")];
                entries.extend(devices("render"));
                (entries, settings.monitor_device_id.clone())
            }
            Part::Cable => {
                let mut used = None;
                let mut entries = vec![none("Off", "Other apps don’t hear yap".into())];
                for cable in self.cable_choices() {
                    if cable.on {
                        used = Some(cable.playback_id.clone());
                    }
                    entries.push(Entry {
                        id: Some(cable.playback_id),
                        name: cable.name,
                        detail: cable.detail,
                    });
                }
                (entries, used)
            }
        };
        tell_apart(&mut entries);
        let is_used = |entry: &Entry| match (&entry.id, &used) {
            (Some(id), Some(used)) => id.eq_ignore_ascii_case(used),
            (None, None) => true,
            _ => false,
        };
        let current = entries.iter().position(is_used).unwrap_or_else(|| {
            // The one chosen is not there, which is not the same as another.
            let away = Entry {
                id: used.clone(),
                name: "Not connected".into(),
                detail: String::new(),
            };
            entries.insert(0, away);
            0
        });
        (entries, current)
    }

    fn use_device(&mut self, part: Part, id: Option<&str>) {
        match (part, id) {
            (Part::Mic, id) => self.configure(json!({ "captureDeviceId": id })),
            (Part::Headphones, id) => {
                let effects = self.audio.settings.headphones.enabled;
                if !effects {
                    self.configure(json!({ "monitorDeviceId": id }));
                }
                // The effects follow, for when they are turned on.
                if let Some(id) = id {
                    self.pick_headphone_device(json!({ "outputDeviceId": id }));
                }
            }
            (Part::Cable, Some(id)) => self.use_cable(id),
            (Part::Cable, None) => self.stop_cable(),
        }
    }

    /// Uses a key on the page. Whether it was for it.
    pub fn on_device_key(&mut self, key: &str) -> bool {
        let Some(page) = &mut self.device_page else {
            return false;
        };
        let part = page.part as usize;
        let wheel = &mut page.wheels[part];
        match key {
            "up" => wheel.turn(-1),
            "down" => wheel.turn(1),
            "home" => wheel.roll_to(0),
            "end" => wheel.roll_to(usize::MAX),
            "left" => page.part = Part::ALL[part.saturating_sub(1)],
            "right" => page.part = Part::ALL[(part + 1).min(2)],
            "tab" => page.part = Part::ALL[(part + 1) % 3],
            "enter" => self.close_devices(true),
            _ => return false,
        }
        true
    }

    pub fn drag_wheel(&mut self, drag: &mut WheelDrag, position: Point<Pixels>) {
        let Some(page) = &mut self.device_page else {
            return;
        };
        let y = dp(position.y);
        let wheel = page.wheel(drag.part);
        if !drag.moved && (y - drag.start).abs() > SLOP {
            drag.moved = true;
            drag.at = y;
            wheel.held = true;
            wheel.free = None;
            wheel.at.speed = 0.0;
            wheel.before = wheel.at.at;
        }
        if drag.moved {
            wheel.pull((drag.at - y) / ROW);
            drag.at = y;
        }
    }

    /// Lets go of a wheel. A press that did not move it picks the row there.
    pub fn drop_wheel(&mut self, drag: &WheelDrag) {
        let bounds = self.anchors.borrow().get(drag.part.anchor()).copied();
        let (Some(page), Some(bounds)) = (&mut self.device_page, bounds) else {
            return;
        };
        let wheel = page.wheel(drag.part);
        if drag.moved {
            return wheel.release();
        }
        let y = drag.start - dp(bounds.center().y);
        wheel.roll_to(wheel.nearest(wheel.shown() + row_at(y)));
    }

    fn scroll_wheel(&mut self, part: Part, event: &ScrollEvent) {
        let Some(page) = &mut self.device_page else {
            return;
        };
        page.part = part;
        let wheel = page.wheel(part);
        if event.delta.precise() {
            wheel.pull(-dp(event.delta.pixel_delta(px(1.0)).y) / ROW);
            wheel.free = Some(0.0);
            return;
        }
        // A notch of a mouse is three lines, and one row here.
        wheel.notch -= dp(event.delta.pixel_delta(px(1.0)).y) / 3.0;
        let rows = wheel.notch.trunc();
        wheel.notch -= rows;
        if rows != 0.0 {
            wheel.turn(rows as i32);
        }
    }

    pub fn render_devices(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let Some(mut page) = self.device_page.take() else {
            return div().into_any_element();
        };
        let beside = self.width >= BESIDE;
        let parts: Vec<Part> = if beside {
            Part::ALL.into()
        } else {
            vec![page.part]
        };
        let mut chosen = Vec::new();
        let mut shown = Vec::new();
        for part in parts {
            let (entries, current) = self.device_entries(part);
            let ids: Vec<Option<String>> = entries.iter().map(|e| e.id.clone()).collect();
            let wheel = page.wheel(part);
            let (moving, row) = wheel.step(&ids, current, self.dt);
            self.animating |= moving;
            if let Some(id) = row.and_then(|row| ids.get(row).cloned()) {
                chosen.push((part, id));
            }
            shown.push((part, entries, wheel.shown()));
        }
        for (part, id) in chosen {
            self.use_device(part, id.as_deref());
        }
        let (active, opened) = (page.part, page.opened);
        self.device_page = Some(page);

        // What is around the wheels, and the switch between them.
        let around = if beside { 262.0 } else { 306.0 };
        let tall = (self.height - title_height() - around).clamp(3.0 * ROW, TALL);
        let wide = if beside {
            ((self.width - 72.0) / 3.0).min(COLUMN)
        } else {
            (self.width - 32.0).min(COLUMN + 40.0)
        };
        let mut columns = div().flex().justify_center().gap_3();
        for (index, (part, entries, at)) in shown.into_iter().enumerate() {
            // One after the other.
            let late = index as f32 * 0.035;
            let come = if motion::on() {
                (opened.elapsed().as_secs_f32() - late) / 0.24
            } else {
                1.0
            };
            self.animating |= come < 1.0;
            let come = motion::ease_out(come);
            let foot = self.render_device_foot(part, cx, p);
            let wheel = self.render_wheel(part, &entries, at, tall, part == active, cx, p);
            let nearest = (at.round().max(0.0) as usize).min(entries.len().saturating_sub(1));
            let detail = entries.get(nearest).map(|e| e.detail.clone());
            let ink = if part == active {
                p.accent
            } else {
                p.text_tertiary
            };
            columns = columns.child(
                div()
                    .relative()
                    .top(px(20.0 * (1.0 - come)))
                    .opacity(come)
                    .w(px(wide))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(icon(part.icon(), px(21.0), ink))
                    .child(title(part.label(), 13.5, p).mt(px(8.0)))
                    .child(
                        text(detail.unwrap_or_default(), 11.0, p.text_tertiary)
                            .h(px(18.0))
                            .max_w_full()
                            .truncate(),
                    )
                    .child(div().h(px(10.0)))
                    .child(wheel)
                    .child(div().pt(px(14.0)).min_h(px(96.0)).child(foot)),
            );
        }
        let switch = (!beside).then(|| {
            let labels = Part::ALL.map(Part::label);
            self.choices(
                "device-part",
                &labels,
                Some(active as usize),
                cx,
                p,
                |this, choice| {
                    if let Some(page) = &mut this.device_page {
                        page.part = Part::ALL[choice];
                    }
                },
            )
        });
        let done = accent_button("devices-done", p)
            .px_5()
            .font_weight(FontWeight::SEMIBOLD)
            .child("Done")
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_devices(true);
                cx.notify();
            }));
        self.scrolling("devices", |el| {
            el.child(
                div()
                    .w_full()
                    .min_h_full()
                    .py_2()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .children(switch)
                    .child(columns)
                    .child(done),
            )
        })
        .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_wheel(
        &self,
        part: Part,
        entries: &[Entry],
        at: f32,
        tall: f32,
        active: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let mut wheel = div()
            .id(id(part.anchor()))
            .relative()
            .w_full()
            .h(px(tall))
            .overflow_hidden()
            .cursor_pointer()
            .child(self.track(part.anchor()))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px((tall - ROW) / 2.0))
                    .w_full()
                    .h(px(ROW))
                    .rounded(px(10.0))
                    .bg(if active {
                        p.card_selected_bg
                    } else {
                        p.card_bg
                    }),
            );
        for (index, entry) in entries.iter().enumerate() {
            let away = index as f32 - at;
            let Some((y, facing)) = place(away) else {
                continue;
            };
            // Whole steps of half a pixel, so few sizes of each letter are drawn.
            let size = ((10.5 + 5.0 * facing) * 2.0).round() / 2.0;
            let room = ((tall / 2.0 - y.abs()) / 26.0).clamp(0.0, 1.0);
            let near = away.abs() < 0.5;
            let ink = if near {
                p.text_primary
            } else {
                p.text_secondary
            };
            wheel = wheel.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px((tall - ROW) / 2.0 + y))
                    .w_full()
                    .h(px(ROW))
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(facing.powf(1.4) * room)
                    .child(
                        text(entry.name.clone(), size, ink)
                            .min_w_0()
                            .truncate()
                            .when(near, |el| el.font_weight(FontWeight::SEMIBOLD)),
                    ),
            );
        }
        wheel
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    if let Some(page) = &mut this.device_page {
                        page.part = part;
                    }
                    let y = dp(event.position.y);
                    this.drag = Some(Drag::Wheel(WheelDrag {
                        part,
                        start: y,
                        at: y,
                        moved: false,
                    }));
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                this.scroll_wheel(part, event);
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// What else there is to a device, under its wheel.
    fn render_device_foot(&mut self, part: Part, cx: &mut Context<Self>, p: Palette) -> Div {
        let foot = div().flex().flex_col().items_center().gap_2();
        match part {
            Part::Headphones => self.render_headphone_setup(cx, p),
            Part::Mic if self.is_running() => {
                let level = self.in_meter.level.clamp(0.0, 1.0);
                foot.child(
                    div()
                        .mt(px(6.0))
                        .w(px(132.0))
                        .h(px(4.0))
                        .rounded_full()
                        .bg(p.rail)
                        .child(
                            div()
                                .h_full()
                                .w(px(132.0 * level))
                                .rounded_full()
                                .bg(p.accent),
                        ),
                )
                .child(text("Say something", 11.5, p.text_tertiary))
            }
            Part::Mic => foot.child(
                quiet("devices-start", p)
                    .h(px(28.0))
                    .px_3()
                    .child(text("Start audio", 12.5, p.accent))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_audio();
                        cx.notify();
                    })),
            ),
            Part::Cable => {
                let problem = self.cable_problem().map(str::to_owned);
                let ink = if problem.is_some() {
                    p.amber
                } else {
                    p.text_secondary
                };
                let says = problem.unwrap_or_else(|| match self.cable_in_use() {
                    Some(_) => "Pick it as the microphone in other apps.".into(),
                    None => "Other apps hear yap through a virtual mic.".into(),
                });
                let more = !self.cable_offers().is_empty();
                let label = if self.cable_choices().is_empty() {
                    "Get a virtual mic"
                } else {
                    "Get another"
                };
                foot.child(
                    text(says, 11.5, ink)
                        .max_w(px(230.0))
                        .text_center()
                        .line_height(px(15.0)),
                )
                .when(more, |el| {
                    el.child(
                        quiet("device-cables", p)
                            .relative()
                            .h(px(26.0))
                            .px_2()
                            .gap(px(5.0))
                            .child(self.track("device-cables"))
                            .child(text(label, 11.5, p.accent))
                            .child(icon("icons/chevron-down.svg", px(9.0), p.accent))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_menu(MenuKind::MoreCables, "device-cables", window);
                                cx.notify();
                            })),
                    )
                })
            }
        }
    }
}

/// Says which device the ones with the same name are on.
fn tell_apart(entries: &mut [Entry]) {
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    for entry in entries.iter_mut().filter(|e| !e.detail.is_empty()) {
        if names.iter().filter(|name| **name == entry.name).count() > 1 {
            entry.name = format!("{} · {}", entry.name, entry.detail);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 60.0;

    fn ids(count: usize) -> Vec<Option<String>> {
        (0..count).map(|n| Some(n.to_string())).collect()
    }

    /// Runs a wheel until it rests, or for ten seconds. The rows it used.
    fn run(wheel: &mut Wheel, ids: &[Option<String>], current: &mut usize) -> Vec<usize> {
        let mut used = Vec::new();
        for _ in 0..600 {
            let (moving, row) = wheel.step(ids, *current, FRAME);
            if let Some(row) = row {
                used.push(row);
                *current = row;
            }
            if !moving {
                break;
            }
        }
        used
    }

    #[test]
    fn a_wheel_opens_on_the_device_in_use_and_changes_nothing() {
        let (mut wheel, mut current) = (Wheel::default(), 3);
        assert!(run(&mut wheel, &ids(6), &mut current).is_empty());
        assert_eq!((wheel.at.at, wheel.to), (3.0, 3));
    }

    #[test]
    fn only_the_row_it_rests_on_is_used() {
        let (mut wheel, ids, mut current) = (Wheel::default(), ids(6), 0);
        run(&mut wheel, &ids, &mut current);
        for _ in 0..4 {
            wheel.turn(1);
            for _ in 0..6 {
                assert_eq!(wheel.step(&ids, current, FRAME).1, None);
            }
        }
        assert_eq!(run(&mut wheel, &ids, &mut current), [4]);
        // There and back again is no change.
        wheel.turn(1);
        wheel.turn(-1);
        assert!(run(&mut wheel, &ids, &mut current).is_empty());
        // It stops at its ends.
        wheel.turn(40);
        assert_eq!(run(&mut wheel, &ids, &mut current), [5]);
        wheel.turn(-40);
        assert_eq!(run(&mut wheel, &ids, &mut current), [0]);
    }

    #[test]
    fn a_flick_rolls_on_and_ends_on_a_row() {
        let (mut wheel, ids, mut current) = (Wheel::default(), ids(12), 2);
        run(&mut wheel, &ids, &mut current);
        wheel.held = true;
        wheel.before = wheel.at.at;
        for _ in 0..8 {
            wheel.pull(0.25);
            wheel.step(&ids, current, FRAME);
        }
        let let_go = wheel.at.at;
        wheel.release();
        assert!(wheel.to as f32 > let_go, "{} from {let_go}", wheel.to);
        let to = wheel.to;
        assert_eq!(run(&mut wheel, &ids, &mut current), [to]);
        assert_eq!(wheel.at.at, to as f32);
    }

    #[test]
    fn a_device_that_is_not_taken_gives_the_old_one_back() {
        let (mut wheel, ids) = (Wheel::default(), ids(4));
        run(&mut wheel, &ids, &mut 1);
        wheel.turn(1);
        let mut used = 0;
        for _ in 0..600 {
            used += usize::from(wheel.step(&ids, 1, FRAME).1.is_some());
        }
        assert_eq!((used, wheel.to), (1, 1));
    }

    #[test]
    fn a_new_device_does_not_move_the_choice() {
        let (mut wheel, four, mut current) = (Wheel::default(), ids(4), 1);
        run(&mut wheel, &four, &mut current);
        wheel.turn(2);
        wheel.step(&four, current, FRAME);
        let mut more = four.clone();
        more.insert(0, Some("new".into()));
        current = 2;
        assert_eq!(run(&mut wheel, &more, &mut current), [4]);
        // Without a hand on it, it follows what is in use.
        wheel.step(&more, 0, FRAME);
        assert_eq!(wheel.to, 0);
    }

    #[test]
    fn a_press_finds_the_row_it_is_on() {
        for row in -3..=3 {
            let (y, facing) = place(row as f32).unwrap();
            assert_eq!(row_at(y).round() as i32, row);
            assert!(facing <= 1.0);
        }
        assert!(place(6.0).is_none() && place(-6.0).is_none());
        assert_eq!(place(0.0), Some((0.0, 1.0)));
    }

    #[test]
    fn devices_of_one_name_say_where_they_are() {
        let entry = |name: &str, detail: &str| Entry {
            id: None,
            name: name.into(),
            detail: detail.into(),
        };
        let mut all = [
            entry("Speakers", "Realtek"),
            entry("Speakers", "Dock"),
            entry("Input 1/2", "iD14"),
        ];
        tell_apart(&mut all);
        let names = all.map(|e| e.name);
        assert_eq!(
            names,
            ["Speakers · Realtek", "Speakers · Dock", "Input 1/2"]
        );
    }
}
