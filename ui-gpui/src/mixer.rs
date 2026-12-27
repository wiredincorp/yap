//! The Mixer page: a strip for the microphone, the soundboard, each app that
//! runs and a second input, with their levels in the stream (what other apps
//! hear) and in the monitor (what you hear).

use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, Context, Div, Hsla, MouseButton, MouseDownEvent, RenderImage, Stateful,
    div, img, prelude::*, size,
};
use serde_json::json;

use crate::app::{ChainTarget, EditTarget, MainTab, YapApp};
use crate::cables::split_name;
use crate::controls::render_master_meter;
use crate::icons::icon;
use crate::idle_apps::idle_strip;
use crate::ipc::{AppInfo, Held};
use crate::menu::{Action, Item, MenuKind, item};
use crate::scale::{dense, px};
use crate::strips::{Placed, Room, StripSize, all_fit, keep_strip};
use crate::theme::Palette;
use crate::ui::{Tip, icon_button, id, lit_button, quiet, text, title};
use crate::values::ValueId;

pub fn strip_icon(id: &str) -> &'static str {
    match id {
        "soundboard" => "icons/grid.svg",
        "mic" | "input2" => "icons/mic.svg",
        _ => "icons/app.svg",
    }
}

/// App icons side by side in a strip; more are a number.
const SHOWN_APPS: usize = 4;
const STRIP_WIDTH: f32 = 138.0;
const MIX_WIDTH: f32 = 190.0;
const MASTER_WIDTH: f32 = 112.0;
/// The free place behind the strips.
const SLOT_WIDTH: f32 = 48.0;
/// A list is no wider, so its levels stay close to their names.
const LIST_WIDTH: f32 = 880.0;
/// In a list, the places of the name and of the buttons. The names of the
/// columns stand over what is between them.
const NAME_WIDTH: f32 = 150.0;
const BUTTONS_WIDTH: f32 = 124.0;
/// How high the names of a list's columns are.
const COLUMNS: f32 = 22.0;
/// Strips lower than this leave out what they say about their app.
const ROOMY: f32 = 300.0;
/// A strip in a list is one line from this width of window on, else two.
const ONE_LINE: f32 = 640.0;

/// What a strip says about its app.
fn app_status(app: &AppInfo, heard: bool) -> String {
    if let Some(error) = &app.error {
        return error.clone();
    }
    let status = match (app.running, heard) {
        (false, _) => "Not open",
        (_, true) => "Playing",
        _ => "Quiet",
    };
    if app.speakers_off {
        "Only others hear it".into()
    } else {
        status.into()
    }
}

/// How much shows of a level that does nothing for now.
const HELD: f32 = 0.4;

/// How much shows of a level that is all the way down.
const OFF: f32 = 0.45;
/// How large the picture of a strip is, and how wide a level gets.
const FACE: f32 = 26.0;
const LANE: f32 = 60.0;

/// A button that is only a word. It comes forward with the pointer on what it
/// belongs to, the `group`, and is filled under the pointer.
pub fn quiet_button(key: String, group: String, ink: Hsla, p: Palette) -> Stateful<Div> {
    let near = if ink == p.text_tertiary {
        p.text_primary
    } else {
        ink
    };
    div()
        .id(id(key))
        .h(px(24.0))
        .rounded(px(8.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(11.5))
        .text_color(ink)
        .group_hover(group, move |s| s.text_color(near))
        .hover(move |s| s.bg(p.button_hover_bg))
}

/// The line on top of a strip: its picture, and its menu in the corner.
pub fn strip_top(face: AnyElement, menu: Option<Stateful<Div>>) -> Div {
    div()
        .relative()
        .w_full()
        .h(px(32.0))
        .flex_none()
        .flex()
        .justify_center()
        .child(face)
        .children(menu.map(|menu| div().absolute().right_0().top(px(-4.0)).child(menu)))
}

pub fn strip_name(name: String, away: bool, p: Palette) -> Div {
    title(name, 13.0, p)
        .when(away, |el| el.text_color(p.text_secondary))
        .w_full()
        .flex_none()
        .text_center()
        .truncate()
}

fn strip_detail(detail: &str, p: Palette) -> Div {
    text(detail.to_owned(), 11.0, p.text_tertiary)
        .w_full()
        .h(px(16.0))
        .flex_none()
        .text_center()
        .truncate()
}

/// The icons of a strip's apps, or its own.
fn strip_face(
    apps: &[Option<Arc<RenderImage>>],
    glyph: &'static str,
    size: f32,
    away: bool,
    p: Palette,
) -> AnyElement {
    let ink = if away { p.text_tertiary } else { p.accent };
    // Several share the room of a strip.
    let size = if apps.len() > 1 { 18.0 } else { size };
    let glyph = || icon(glyph, px(size * 0.86), ink).into_any_element();
    let faces: Vec<AnyElement> = apps
        .iter()
        .map(|app| match app {
            Some(image) => img(image.clone())
                .size(px(size))
                .flex_none()
                .when(away, |el| el.opacity(0.5))
                .into_any_element(),
            None => glyph(),
        })
        .collect();
    let row = div()
        .h(px(size))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.0));
    if faces.is_empty() {
        row.min_w(px(size)).justify_center().child(glyph())
    } else {
        row.children(faces)
    }
    .into_any_element()
}

/// What a strip shows besides its faders.
struct Strip {
    id: String,
    name: String,
    detail: String,
    /// The icon of each app that plays into it, where it has one.
    apps: Vec<Option<Arc<RenderImage>>>,
    icon: &'static str,
    muted: bool,
    effects: usize,
    signal: f32,
    /// An app that runs but is not shared: its executable.
    idle: Option<String>,
    /// The mixes yap keeps it out of, for they have it already.
    held: Held,
}

/// Why a level is dim: its listeners would get the sound twice.
fn held_reason(held: &Held, monitor: bool) -> Option<&'static str> {
    let reason = if monitor { &held.monitor } else { &held.stream };
    Some(match (reason.as_deref()?, monitor) {
        ("inside", _) => {
            "Its sound is already in the app that opened it. yap leaves out the second copy."
        }
        ("loop", _) => "yap was opened from this app, so its sound would go round in circles.",
        (_, true) => {
            "You already hear this app in your headphones. yap leaves out the second copy, and brings it back when the app plays somewhere else."
        }
        (_, false) => {
            "This app already plays into your virtual mic. yap leaves out the second copy."
        }
    })
}

/// How the mixer is laid out, by the user.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MixerView {
    /// Always a list, never one, or one when there is little room.
    List(Option<bool>),
    Size(StripSize),
    /// 0 at the left, 1 in the middle, 2 at the right.
    Place(u8),
    Levels(Levels),
}

/// Where the levels of all of it are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Levels {
    Right,
    Left,
    Hidden,
}

pub const LAYOUTS: [(Option<bool>, &str); 3] = [
    (None, "Automatic"),
    (Some(false), "Strips"),
    (Some(true), "List"),
];
pub const PLACES: [&str; 3] = ["Left", "Middle", "Right"];
pub const LEVELS: [(Levels, &str); 3] = [
    (Levels::Right, "At the right"),
    (Levels::Left, "At the left"),
    (Levels::Hidden, "Hidden"),
];

impl YapApp {
    fn mixer_size(&self) -> StripSize {
        let saved = self.prefs.text("MixerSize");
        let known = |size: &StripSize| saved == Some(size.label());
        StripSize::ALL
            .into_iter()
            .find(known)
            .unwrap_or(StripSize::Fit)
    }

    fn mixer_place(&self) -> u8 {
        self.prefs
            .number("MixerPlace")
            .map_or(1, |place| place.clamp(0.0, 2.0) as u8)
    }

    fn mixer_levels(&self) -> Levels {
        let saved = self.prefs.text("MixerLevels");
        let known = LEVELS.iter().find(|(_, name)| saved == Some(name));
        known.map_or(Levels::Right, |(levels, _)| *levels)
    }

    /// Its layout, size, place and where the levels are.
    pub fn mixer_view(&self) -> (Option<bool>, StripSize, u8, Levels) {
        let list = self.prefs.get("MixerList").and_then(|list| list.as_bool());
        let (size, place) = (self.mixer_size(), self.mixer_place());
        (list, size, place, self.mixer_levels())
    }

    pub fn set_mixer_view(&mut self, view: MixerView) {
        let name = |levels| {
            let known = LEVELS.iter().find(|(l, _)| *l == levels);
            known.map(|(_, name)| *name)
        };
        let (key, value) = match view {
            MixerView::List(list) => ("MixerList", json!(list)),
            MixerView::Size(size) => ("MixerSize", json!(size.label())),
            MixerView::Place(place) => ("MixerPlace", json!(place)),
            MixerView::Levels(levels) => ("MixerLevels", json!(name(levels))),
        };
        self.prefs.set(key, value);
    }

    pub fn mixer_view_items(&self) -> Vec<Item> {
        let chosen = self.prefs.get("MixerList").and_then(|list| list.as_bool());
        let set = Action::MixerView;
        let mut items: Vec<Item> = LAYOUTS
            .map(|(list, name)| {
                item("Layout", name, set(MixerView::List(list))).checked(list == chosen)
            })
            .into();
        items[0].detail = "A list where there is little room".into();
        if self.listed() {
            return items;
        }
        let size = self.mixer_size();
        items.extend(StripSize::ALL.map(|choice| {
            item("Size", choice.label(), set(MixerView::Size(choice))).checked(choice == size)
        }));
        let place = usize::from(self.mixer_place());
        items.extend(PLACES.into_iter().enumerate().map(|(at, name)| {
            item("Place", name, set(MixerView::Place(at as u8))).checked(at == place)
        }));
        let levels = self.mixer_levels();
        items.extend(LEVELS.map(|(choice, name)| {
            item("Levels", name, set(MixerView::Levels(choice))).checked(choice == levels)
        }));
        items
    }

    pub fn render_mixer(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        if let Some(channel) = self.mixer_fx.clone() {
            return self.render_channel_effects(&channel, cx, p);
        }
        self.follow_apps();
        let mut strips = Vec::new();
        let mic = Strip {
            id: "mic".into(),
            name: "Mic".into(),
            detail: {
                let id = self.audio.settings.capture_device_id.as_deref();
                let name = self.device_name("capture", id);
                split_name(&name).0.to_owned()
            },
            apps: Vec::new(),
            icon: "icons/mic.svg",
            muted: self.audio.settings.muted,
            effects: if self.mic_chain.bypassed {
                0
            } else {
                self.mic_chain.effects.iter().filter(|e| e.enabled).count()
            },
            signal: self.out_meter.level,
            idle: None,
            held: Held::default(),
        };
        strips.push(self.place(mic, cx, p));
        let channels: Vec<_> = self.shown_channels().cloned().collect();
        for channel in channels {
            // Its app is still being raised in the strip it had.
            if self.held_idle(&channel.id) {
                continue;
            }
            let mut icons = Vec::new();
            let glyph = strip_icon(&channel.id);
            let detail = match channel.id.as_str() {
                "soundboard" => match self.board.clips.len() {
                    1 => "1 sound".into(),
                    count => format!("{count} sounds"),
                },
                "input2" => channel
                    .error
                    .clone()
                    .or(channel.device_name.clone())
                    .unwrap_or_default(),
                _ => {
                    let apps: Vec<_> = self.apps_in(&channel.id).collect();
                    icons = apps
                        .iter()
                        .take(SHOWN_APPS)
                        .map(|a| self.app_icon(a.path.as_deref()))
                        .collect();
                    match apps[..] {
                        // Said where it is looked for: its level seems to do nothing.
                        [_] if channel.held.monitor.as_deref() == Some("direct")
                            && channel.monitor > 0.0 =>
                        {
                            "You hear it directly".into()
                        }
                        [app] => app_status(app, self.is_heard(app)),
                        _ if apps.len() > SHOWN_APPS => format!("+{}", apps.len() - SHOWN_APPS),
                        _ => String::new(),
                    }
                }
            };
            let signal = self
                .strip_meters
                .get(&channel.id)
                .map_or(0.0, |(_, meter)| meter.level);
            let effects = &channel.chain;
            let strip = Strip {
                effects: if effects.bypassed {
                    0
                } else {
                    effects.effects.iter().filter(|e| e.enabled).count()
                },
                id: channel.id,
                name: channel.name,
                detail,
                apps: icons,
                icon: glyph,
                muted: channel.muted,
                signal: if channel.muted { 0.0 } else { signal },
                idle: None,
                held: channel.held,
            };
            strips.push(self.place(strip, cx, p));
        }
        for app in self.idle_apps() {
            let strip = Strip {
                id: idle_strip(&app.exe),
                name: app.name.clone(),
                detail: app_status(&app, self.is_heard(&app)),
                apps: vec![self.app_icon(app.path.as_deref())],
                icon: "icons/app.svg",
                muted: false,
                effects: 0,
                signal: 0.0,
                idle: Some(app.exe),
                held: Held::default(),
            };
            strips.push(self.place(strip, cx, p));
        }
        for mix in self.channels.mixes.clone() {
            let (width, tall) = if self.listed() {
                let height = self.mix_height(&mix);
                (height, height)
            } else {
                (MIX_WIDTH, self.strips.tall)
            };
            strips.push(Placed {
                id: mix.id.clone(),
                width,
                element: self.render_mix(&mix, tall, cx, p).into_any_element(),
            });
        }
        let list = self.listed();
        let levels = self.mixer_levels();
        let beside = !list && !self.compact && levels != Levels::Hidden;
        let typing = self.typing(&EditTarget::MixName(None)).is_some();
        let end = Placed {
            id: "mixer-add".into(),
            width: match (list, typing) {
                (true, _) => 36.0,
                (_, true) => STRIP_WIDTH,
                _ => SLOT_WIDTH,
            },
            element: self.render_slot(list, cx, p),
        };
        let room = Room {
            width: self.width - 24.0,
            beside: if beside { MASTER_WIDTH + 8.0 } else { 0.0 },
            beside_left: levels == Levels::Left,
            align: f32::from(self.mixer_place()) / 2.0,
            size: self.mixer_size(),
        };
        let row = self.render_strips(strips, end, list, room);
        let (at, down, height) = (self.strips.beside, self.strips.down(), self.strips.height);
        div()
            .id("mixer")
            .size_full()
            .px_3()
            .py_2()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let at = Bounds::new(event.position, size(px(0.0), px(0.0)));
                    this.anchors.borrow_mut().insert("mixer-menu".into(), at);
                    this.menu = None;
                    this.open_menu(MenuKind::MixerView, "mixer-menu", window);
                    cx.notify();
                }),
            )
            .map(|el| {
                if list {
                    return el.child(
                        div()
                            .size_full()
                            .max_w(px(LIST_WIDTH))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(self.render_columns(p))
                            .child(div().flex_1().min_h_0().flex().child(row)),
                    );
                }
                el.child(
                    div()
                        .relative()
                        .size_full()
                        .flex()
                        .child(row)
                        .when(beside, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(px(at))
                                    .top(px(down))
                                    .w(px(MASTER_WIDTH))
                                    .h(px(height))
                                    .child(self.render_master(p)),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    /// Strips below each other, their levels lying down.
    fn listed(&self) -> bool {
        let chosen = self.prefs.get("MixerList").and_then(|list| list.as_bool());
        chosen.unwrap_or_else(|| self.compact || dense() || self.crowded())
    }

    /// Whether some strips would be out of sight below the others.
    fn crowded(&self) -> bool {
        let Some(height) = self.strips.space(COLUMNS + 4.0) else {
            return false;
        };
        let strips = 1 + self.shown_channels().count() + self.idle_apps().len();
        let mut widths = vec![STRIP_WIDTH; strips];
        widths.extend(self.channels.mixes.iter().map(|_| MIX_WIDTH));
        let beside = match self.mixer_levels() {
            Levels::Hidden => 0.0,
            _ => MASTER_WIDTH + 8.0,
        };
        let width = self.width - 24.0 - beside - SLOT_WIDTH - 8.0;
        !all_fit(&widths, (width, height))
    }

    fn place(&mut self, strip: Strip, cx: &mut Context<Self>, p: Palette) -> Placed {
        let id = strip.id.clone();
        if self.listed() {
            let one_line = self.width >= ONE_LINE;
            Placed {
                id,
                width: if one_line { 44.0 } else { 62.0 },
                element: self
                    .render_strip_row(strip, one_line, cx, p)
                    .into_any_element(),
            }
        } else {
            Placed {
                id,
                width: STRIP_WIDTH,
                element: self.render_strip(strip, cx, p).into_any_element(),
            }
        }
    }

    fn toggle_strip_mute(&mut self, strip: &str, muted: bool) {
        if strip == "mic" {
            return self.set_muted(muted);
        }
        if let Some(channel) = self.channels.channels.iter_mut().find(|c| c.id == strip) {
            channel.muted = muted;
        }
        let patch = json!({ "id": strip, "muted": muted });
        self.engine
            .request("channels.changed", "channels.set", patch);
    }

    fn open_strip_effects(&mut self, strip: &str) {
        if strip == "mic" {
            self.show_tab(MainTab::Mic);
        } else {
            self.open_channel_effects(strip);
        }
    }

    /// What the levels of a list are, over them.
    fn render_columns(&self, p: Palette) -> impl IntoElement + use<> {
        let one_line = self.width >= ONE_LINE;
        let column = |label: &'static str, color: Hsla| {
            div()
                .flex_1()
                .min_w_0()
                .pl(px(3.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().size(px(6.0)).rounded_full().bg(color))
                .child(text(label, 11.0, p.text_secondary).truncate())
        };
        div()
            .flex_none()
            .h(px(COLUMNS))
            .px_3()
            .flex()
            .gap_3()
            .when(one_line, |el| el.child(div().w(px(NAME_WIDTH)).flex_none()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_4()
                    .child(column("Others hear", p.accent))
                    .child(column("You hear", p.monitor)),
            )
            .when(one_line, |el| {
                el.child(div().w(px(BUTTONS_WIDTH)).flex_none())
            })
    }

    /// The ground a strip stands on. It is one with the window until the
    /// pointer is on it.
    pub fn strip_ground(&self, strip: &str, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let name = format!("strip {strip}");
        div()
            .id(id(name.clone()))
            .group(name)
            .size_full()
            .rounded(px(12.0))
            .hover(move |s| s.bg(p.card_bg))
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, Self::strip_grip(strip.to_owned(), cx))
    }

    /// The way to all else a strip has. It shows with the pointer on the strip.
    pub fn strip_menu(
        &self,
        strip: &str,
        kind: MenuKind,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Stateful<Div> {
        let anchor = format!("strip {strip}");
        let open = self.menu.as_ref().is_some_and(|m| m.anchor == anchor);
        let at = anchor.clone();
        icon_button(
            id(format!("{anchor} menu")),
            "icons/more.svg",
            p.text_secondary,
            p,
        )
        .relative()
        .size(px(24.0))
        .when(!open, |el| {
            el.opacity(0.0)
                .group_hover(anchor.clone(), |s| s.opacity(1.0))
        })
        .child(self.track(anchor))
        .on_mouse_down(MouseButton::Left, keep_strip)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_menu(kind.clone(), &at, window);
            cx.notify();
        }))
    }

    /// A strip in a list: what `render_strip` shows, in one line or two.
    fn render_strip_row(
        &mut self,
        strip: Strip,
        one_line: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let typing = self.typing(&EditTarget::ChannelName(strip.id.clone()));
        let away = self.is_away(&strip);
        let level = |app: &Self, monitor: bool, color: Hsla, cx: &mut Context<Self>| {
            let value = ValueId::Fader(strip.id.clone(), monitor);
            let up = app.value(&value) > 0.0;
            let held = held_reason(&strip.held, monitor).filter(|_| up);
            let quiet = strip.muted || held.is_some();
            div()
                .id(id(format!("lane {} {monitor}", strip.id)))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .when(strip.muted, |el| el.opacity(HELD))
                .when_some(held, |el, why| {
                    el.opacity(HELD)
                        .tooltip(move |_, cx| cx.new(|_| Tip(why.into(), p)).into())
                })
                .child(
                    app.level(
                        value.clone(),
                        if quiet { 0.0 } else { strip.signal },
                        color,
                        cx,
                        p,
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(
                    app.value_chip(&value, 11.5, cx, p)
                        .px_0()
                        .w(px(36.0))
                        .text_right()
                        .when(!up, |el| el.opacity(OFF)),
                )
        };
        let levels = div()
            .flex_1()
            .min_w_0()
            .flex()
            .gap_4()
            .child(level(self, false, p.accent, cx))
            .child(level(self, true, p.monitor, cx));
        let face = strip_face(&strip.apps, strip.icon, 18.0, away, p);
        let name = match typing {
            Some(line) => Self::typed_line(line, 13.0, p)
                .flex_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            None => title(strip.name.clone(), 13.0, p)
                .when(away, |el| el.text_color(p.text_secondary))
                .min_w_0()
                .truncate(),
        };
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(face)
            .child(name);
        let has_menu = strip.id != "mic" && strip.id != "soundboard";
        let menu = has_menu.then(|| {
            let kind = MenuKind::Channel(strip.id.clone());
            self.strip_menu(&strip.id, kind, cx, p)
        });
        let buttons = div()
            .w(px(BUTTONS_WIDTH))
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.0))
            .children(menu)
            .child(self.strip_buttons(&strip, cx, p));
        let frame = self.strip_ground(&strip.id, cx, p).px_3().flex();
        if one_line {
            return frame
                .items_center()
                .gap_3()
                .child(head.w(px(NAME_WIDTH)).flex_none())
                .child(levels)
                .child(buttons);
        }
        let detail = text(strip.detail, 11.0, p.text_tertiary);
        frame
            .flex_col()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(head)
                    .child(detail.flex_1().min_w_0().truncate())
                    .child(buttons),
            )
            .child(div().flex().child(levels))
    }

    /// Whether nobody hears a strip now, so it takes a step back.
    fn is_away(&self, strip: &Strip) -> bool {
        let up = |monitor| self.value(&ValueId::Fader(strip.id.clone(), monitor)) > 0.0;
        strip.muted || strip.idle.is_some() || !(up(false) || up(true))
    }

    /// What can be done with a strip: words only, until the pointer is there.
    fn strip_buttons(&self, strip: &Strip, cx: &mut Context<Self>, p: Palette) -> Div {
        let group = format!("strip {}", strip.id);
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, keep_strip);
        if let Some(exe) = strip.idle.clone() {
            return row.child(
                quiet_button(format!("share {}", strip.id), group, p.accent, p)
                    .w(px(64.0))
                    .child("Share")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.share_app(&exe);
                        cx.notify();
                    })),
            );
        }
        let (muted, mute, fx) = (strip.muted, strip.id.clone(), strip.id.clone());
        let mute_key = format!("mute {}", strip.id);
        let mute_button = if muted {
            lit_button(id(mute_key), true, p)
                .h(px(24.0))
                .px_0()
                .text_size(px(11.5))
                .child("Muted")
        } else {
            quiet_button(mute_key, group.clone(), p.text_tertiary, p).child("Mute")
        };
        let (ink, effects) = match strip.effects {
            0 => (p.text_tertiary, "FX".to_owned()),
            count => (p.accent, format!("FX {count}")),
        };
        row.child(
            mute_button
                .w(px(46.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_strip_mute(&mute, !muted);
                    cx.notify();
                })),
        )
        .child(
            quiet_button(format!("fx {}", strip.id), group, ink, p)
                .w(px(46.0))
                .child(effects)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_strip_effects(&fx);
                    cx.notify();
                })),
        )
    }

    /// A strip from top to bottom: what it is, how loud it is for others and
    /// for the user, and what else can be done with it. All of it is centred.
    fn render_strip(
        &mut self,
        strip: Strip,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let typing = self.typing(&EditTarget::ChannelName(strip.id.clone()));
        let away = self.is_away(&strip);
        let lane = |app: &Self,
                    monitor: bool,
                    label: &'static str,
                    color: Hsla,
                    cx: &mut Context<Self>| {
            let value = ValueId::Fader(strip.id.clone(), monitor);
            let up = app.value(&value) > 0.0;
            let held = held_reason(&strip.held, monitor).filter(|_| up);
            let quiet = strip.muted || held.is_some();
            let signal = if quiet { 0.0 } else { strip.signal };
            div()
                .id(id(format!("lane {} {monitor}", strip.id)))
                .when(strip.muted, |el| el.opacity(HELD))
                .when_some(held, |el, why| {
                    el.opacity(HELD)
                        .tooltip(move |_, cx| cx.new(|_| Tip(why.into(), p)).into())
                })
                .h_full()
                .flex_1()
                .max_w(px(LANE))
                .flex()
                .flex_col()
                .items_center()
                .child(
                    app.fader(value.clone(), signal, color, cx, p)
                        .flex_1()
                        .min_h_0(),
                )
                .child(
                    app.value_chip(&value, 12.0, cx, p)
                        .px_1()
                        .when(!up, |el| el.opacity(OFF)),
                )
                .child(text(label, 11.0, p.text_tertiary))
        };
        let lanes = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .justify_center()
            .child(lane(self, false, "Others", p.accent, cx))
            .child(lane(self, true, "You", p.monitor, cx));
        let name = match typing {
            Some(line) => Self::typed_line(line, 13.0, p)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            None => strip_name(strip.name.clone(), away, p),
        };
        let menu = (strip.id != "mic" && strip.id != "soundboard").then(|| {
            let kind = MenuKind::Channel(strip.id.clone());
            self.strip_menu(&strip.id, kind, cx, p)
        });
        let detail = (self.strips.tall >= ROOMY).then(|| strip_detail(&strip.detail, p));
        self.strip_ground(&strip.id, cx, p)
            .px_2()
            .py_3()
            .flex()
            .flex_col()
            .items_center()
            .child(strip_top(
                strip_face(&strip.apps, strip.icon, FACE, away, p),
                menu,
            ))
            .child(name)
            .children(detail)
            .child(div().h(px(6.0)).flex_none())
            .child(lanes)
            .child(div().h(px(8.0)).flex_none())
            .child(self.strip_buttons(&strip, cx, p))
    }

    /// The place behind the last strip: free for another one. How all of them
    /// are laid out is there too.
    fn render_slot(&mut self, list: bool, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        if let Some(line) = self.typing(&EditTarget::MixName(None)) {
            return div()
                .size_full()
                .px_3()
                .rounded(px(12.0))
                .bg(p.card_bg)
                .flex()
                .items_center()
                .when(!list, |el| el.justify_center())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Self::typed_line(line, 12.5, p))
                .into_any_element();
        }
        let open = |key: &str| self.menu.as_ref().is_some_and(|m| m.anchor == key);
        let add = quiet("mixer-add", p)
            .relative()
            .rounded(px(12.0))
            .gap_2()
            .when(open("mixer-add"), |el| el.bg(p.quiet_hover_bg))
            .child(self.track("mixer-add"))
            .child(icon("icons/plus.svg", px(14.0), p.text_secondary))
            .tooltip(move |_, cx| {
                cx.new(|_| Tip("Add a quiet app, another input or an extra mix".into(), p))
                    .into()
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::MixerAdd, "mixer-add", window);
                cx.notify();
            }));
        let view = icon_button("mixer-view", "icons/sliders.svg", p.text_tertiary, p)
            .relative()
            .when(open("mixer-view"), |el| el.bg(p.quiet_hover_bg))
            .child(self.track("mixer-view"))
            .tooltip(move |_, cx| {
                cx.new(|_| Tip("Size and place of the strips".into(), p))
                    .into()
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::MixerView, "mixer-view", window);
                cx.notify();
            }));
        let slot = div()
            .on_mouse_down(MouseButton::Left, keep_strip)
            .size_full()
            .flex()
            .items_center();
        if list {
            slot.justify_between()
                .child(
                    add.h_full()
                        .px_3()
                        .child(text("Add", 12.5, p.text_secondary)),
                )
                .child(view.mr(px(7.0)))
        } else {
            // In line with the buttons of the strips.
            slot.flex_col()
                .pb(px(7.0))
                .gap_1()
                .child(add.w_full().flex_1())
                .child(view)
        }
        .into_any_element()
    }

    /// All of it together, built like a strip so that everything lines up.
    fn render_master(&self, p: Palette) -> impl IntoElement + use<> {
        let db = |db: Option<f32>| db.map_or("−∞".into(), |db| format!("{db:.0}"));
        let lane = |label: &'static str, meter: crate::controls::Meter, color: Hsla| {
            div()
                .h_full()
                .flex_1()
                .max_w(px(LANE))
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        // As far as a fader's rail goes.
                        .py(px(9.0))
                        .w(px(12.0))
                        .child(render_master_meter(meter.level, meter.hold, color, p)),
                )
                .child(
                    title(db(meter.db()), 12.0, p)
                        .py(px(2.0))
                        .when(meter.db().is_none(), |el| el.opacity(OFF)),
                )
                .child(text(label, 11.0, p.text_tertiary))
        };
        let face = icon("icons/wave.svg", px(20.0), p.text_tertiary);
        div()
            .size_full()
            .px_2()
            .py_3()
            .flex()
            .flex_col()
            .items_center()
            .child(strip_top(face.into_any_element(), None))
            .child(strip_name("Levels".into(), true, p))
            .children((self.strips.tall >= ROOMY).then(|| strip_detail("dB", p)))
            .child(div().h(px(6.0)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(lane("In", self.in_meter, p.monitor))
                    .child(lane("Out", self.out_meter, p.accent)),
            )
            .child(div().h(px(32.0)).flex_none())
    }

    fn render_channel_effects(
        &mut self,
        channel: &str,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let target = ChainTarget::Channel(channel.to_owned());
        let name = self
            .channel(channel)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let compact = self.compact;
        let page = div().size_full().px_3().pb_2().flex().gap_3();
        if compact && self.detail_open {
            return page
                .child(self.render_editor(&target, cx, p))
                .into_any_element();
        }
        let column = div()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .map(|el| {
                if compact {
                    el.flex_1()
                } else {
                    el.w(px(300.0)).flex_none()
                }
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        icon_button("mixer-back", "icons/back.svg", p.text_primary, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.go_back();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(title(format!("{name} effects"), 15.0, p).truncate()),
            )
            .child(self.render_effect_list(&target, cx, p));
        page.child(column)
            .when(!compact, |el| el.child(self.render_editor(&target, cx, p)))
            .into_any_element()
    }
}
