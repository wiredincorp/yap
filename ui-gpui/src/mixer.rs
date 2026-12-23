//! The Mixer page: a strip for the microphone, the soundboard, each app that
//! runs and a second input, with their levels in the stream (what other apps
//! hear) and in the monitor (what you hear).

use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, Context, Hsla, MouseButton, MouseDownEvent, RenderImage, div, img,
    prelude::*, size,
};
use serde_json::json;

use crate::app::{ChainTarget, EditTarget, MainTab, YapApp};
use crate::controls::render_master_meter;
use crate::icons::icon;
use crate::idle_apps::idle_strip;
use crate::ipc::AppInfo;
use crate::menu::{Action, Item, MenuKind, item};
use crate::scale::{dense, px};
use crate::strips::{Placed, Room, StripSize, keep_strip};
use crate::theme::Palette;
use crate::ui::{Tip, button, card, icon_button, id, lit_button, text, title};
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
const MASTER_WIDTH: f32 = 120.0;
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

const LAYOUTS: [(Option<bool>, &str); 3] = [
    (None, "Automatic"),
    (Some(false), "Strips"),
    (Some(true), "List"),
];
const PLACES: [&str; 3] = ["Left", "Middle", "Right"];
const LEVELS: [(Levels, &str); 3] = [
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
            detail: self.device_name("capture", self.audio.settings.capture_device_id.as_deref()),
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
        let add = self.render_additions(beside || list, cx, p);
        let (end, add) = if beside {
            (None, Some(add))
        } else {
            let end = Placed {
                id: "mixer-add".into(),
                width: 34.0,
                element: add,
            };
            (Some(end), None)
        };
        let room = Room {
            width: self.width - 24.0,
            beside: if beside { MASTER_WIDTH + 8.0 } else { 0.0 },
            beside_left: levels == Levels::Left,
            align: f32::from(self.mixer_place()) / 2.0,
            size: self.mixer_size(),
        };
        let row = self.render_strips(strips, end, list, room);
        let (at, height) = (self.strips.beside, self.strips.height);
        div()
            .id("mixer")
            .size_full()
            .px_3()
            .pb_2()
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
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .child(row)
                    .children(add.map(|add| {
                        div()
                            .absolute()
                            .left(px(at))
                            .top_0()
                            .w(px(MASTER_WIDTH))
                            .h(px(height))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(self.render_master(p))
                            .child(add)
                    })),
            )
            .into_any_element()
    }

    /// Strips below each other, their levels lying down.
    fn listed(&self) -> bool {
        let chosen = self.prefs.get("MixerList").and_then(|list| list.as_bool());
        chosen.unwrap_or(self.compact || dense())
    }

    fn place(&mut self, strip: Strip, cx: &mut Context<Self>, p: Palette) -> Placed {
        let id = strip.id.clone();
        if self.listed() {
            let one_line = self.width >= ONE_LINE;
            Placed {
                id,
                width: if one_line { 42.0 } else { 68.0 },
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

    /// A strip in a list: what `render_strip` shows, in one line or two.
    fn render_strip_row(
        &mut self,
        strip: Strip,
        one_line: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let anchor = format!("strip {}", strip.id);
        let typing = self.typing(&EditTarget::ChannelName(strip.id.clone()));
        let has_menu = strip.id != "mic" && strip.id != "soundboard";
        let (muted, away) = (strip.muted, strip.muted || strip.idle.is_some());
        let signal = if muted { 0.0 } else { strip.signal };
        let level = |app: &Self, monitor: bool, label, color: Hsla, cx: &mut Context<Self>| {
            let value = ValueId::Fader(strip.id.clone(), monitor);
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .child(text(label, 11.0, p.text_tertiary).flex_none().pr_1())
                .child(
                    app.level(value.clone(), signal, color, cx, p)
                        .flex_1()
                        .min_w_0(),
                )
                .child(
                    app.value_chip(&value, 11.0, cx, p)
                        .px_0()
                        .w(px(34.0))
                        .text_right(),
                )
        };
        let levels = div()
            .flex_1()
            .min_w_0()
            .flex()
            .gap_3()
            .child(level(self, false, "Others", p.accent, cx))
            .child(level(self, true, "You", p.monitor, cx));
        let face = match strip.apps.first() {
            Some(Some(image)) => img(image.clone())
                .size(px(16.0))
                .flex_none()
                .when(away, |el| el.opacity(0.5))
                .into_any_element(),
            _ => icon(
                strip.icon,
                px(15.0),
                if away { p.text_tertiary } else { p.accent },
            )
            .into_any_element(),
        };
        let name = match typing {
            Some(line) => Self::typed_line(line, 13.0, p)
                .flex_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            None => title(strip.name.clone(), 13.0, p)
                .flex_1()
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
        let small = |el: gpui::Stateful<gpui::Div>| el.h(px(24.0)).px_2().text_size(px(11.5));
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .on_mouse_down(MouseButton::Left, keep_strip);
        let buttons = match strip.idle.clone() {
            Some(exe) => buttons.child(
                small(button(id(format!("share {}", strip.id)), p))
                    .child("Share")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.share_app(&exe);
                        cx.notify();
                    })),
            ),
            None => {
                let (mute, fx) = (strip.id.clone(), strip.id.clone());
                buttons
                    .child(
                        small(lit_button(id(format!("mute {}", strip.id)), muted, p))
                            .child(if muted { "Muted" } else { "Mute" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_strip_mute(&mute, !muted);
                                cx.notify();
                            })),
                    )
                    .child(
                        small(button(id(format!("fx {}", strip.id)), p))
                            .when(strip.effects > 0, |el| el.text_color(p.accent))
                            .child(match strip.effects {
                                0 => "FX".to_owned(),
                                count => format!("FX {count}"),
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_strip_effects(&fx);
                                cx.notify();
                            })),
                    )
            }
        };
        let (menu, menu_anchor) = (strip.id.clone(), anchor.clone());
        let buttons = buttons.map(|el| {
            if !has_menu {
                // Keeps the levels of all strips in line.
                return el.when(one_line, |el| el.child(div().w(px(24.0))));
            }
            el.child(
                icon_button(
                    id(format!("{anchor} menu")),
                    "icons/more.svg",
                    p.text_secondary,
                    p,
                )
                .relative()
                .size(px(24.0))
                .child(self.track(anchor.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu(MenuKind::Channel(menu.clone()), &menu_anchor, window);
                    cx.notify();
                })),
            )
        });
        let frame = card(p)
            .id(id(anchor))
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, Self::strip_grip(strip.id, cx))
            .size_full()
            .px_3()
            .flex();
        if one_line {
            frame
                .items_center()
                .gap_3()
                .child(head.w(px(130.0)).flex_none())
                .child(levels)
                .child(buttons.w(px(134.0)).justify_end())
        } else {
            frame
                .flex_col()
                .justify_center()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(head.flex_1())
                        .child(buttons),
                )
                .child(div().flex().child(levels))
        }
    }

    fn render_strip(
        &mut self,
        strip: Strip,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let mic = strip.id == "mic";
        let anchor = format!("strip {}", strip.id);
        let typing = self.typing(&EditTarget::ChannelName(strip.id.clone()));
        let has_menu = !mic && strip.id != "soundboard";
        let lane = |app: &Self,
                    monitor: bool,
                    label: &'static str,
                    color: Hsla,
                    cx: &mut Context<Self>| {
            let value = ValueId::Fader(strip.id.clone(), monitor);
            div()
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(text(label, 11.0, p.text_secondary))
                .child(
                    app.fader(
                        value.clone(),
                        if strip.muted { 0.0 } else { strip.signal },
                        color,
                        cx,
                        p,
                    )
                    .flex_1()
                    .min_h_0(),
                )
                .child(app.value_chip(&value, 11.5, cx, p))
        };
        let stream = lane(self, false, "Others", p.accent, cx);
        let monitor = lane(self, true, "You", p.monitor, cx);
        let (mute_id, fx_id, menu_id, menu_anchor) = (
            strip.id.clone(),
            strip.id.clone(),
            strip.id.clone(),
            anchor.clone(),
        );
        let muted = strip.muted;
        let idle = strip.idle;
        // An app alone in its strip shows its own icon there.
        let mut apps = strip.apps;
        let face = if apps.len() == 1 {
            apps.pop().flatten()
        } else {
            None
        };
        card(p)
            .id(id(anchor.clone()))
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, Self::strip_grip(strip.id.clone(), cx))
            .size_full()
            .p_3()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .h(px(26.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(match face {
                        Some(face) => img(face)
                            .size(px(18.0))
                            .flex_none()
                            .when(muted || idle.is_some(), |el| el.opacity(0.5))
                            .into_any_element(),
                        None => icon(
                            strip.icon,
                            px(16.0),
                            if muted || idle.is_some() {
                                p.text_tertiary
                            } else {
                                p.accent
                            },
                        )
                        .into_any_element(),
                    })
                    .child(match typing {
                        Some(line) => Self::typed_line(line, 13.0, p)
                            .flex_1()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                        None => title(strip.name, 13.5, p).flex_1().min_w_0().truncate(),
                    })
                    .when(has_menu, |el| {
                        el.child(
                            icon_button(
                                id(format!("{anchor} menu")),
                                "icons/more.svg",
                                p.text_secondary,
                                p,
                            )
                            .relative()
                            .size(px(26.0))
                            .child(self.track(anchor))
                            .on_mouse_down(MouseButton::Left, keep_strip)
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_menu(
                                        MenuKind::Channel(menu_id.clone()),
                                        &menu_anchor,
                                        window,
                                    );
                                    cx.notify();
                                },
                            )),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .children(apps.into_iter().map(|image| match image {
                        Some(image) => img(image).size(px(18.0)).flex_none().into_any_element(),
                        None => icon("icons/app.svg", px(16.0), p.text_tertiary).into_any_element(),
                    }))
                    .child(
                        text(strip.detail, 11.0, p.text_tertiary)
                            .min_w_0()
                            .truncate(),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .justify_around()
                    .child(stream)
                    .child(monitor),
            )
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .flex()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, keep_strip)
                    .when_some(idle.clone(), |el, exe| {
                        el.child(
                            button(id(format!("share {}", strip.id)), p)
                                .flex_1()
                                .px_0()
                                .h(px(30.0))
                                .child("Share")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.share_app(&exe);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(idle.is_none(), |el| {
                        el.child(
                            lit_button(id(format!("mute {}", strip.id)), muted, p)
                                .flex_1()
                                .px_0()
                                .h(px(30.0))
                                .child(if muted { "Muted" } else { "Mute" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_strip_mute(&mute_id, !muted);
                                    cx.notify();
                                })),
                        )
                        .child(
                            button(id(format!("fx {}", strip.id)), p)
                                .flex_1()
                                .px_0()
                                .h(px(30.0))
                                .when(strip.effects > 0, |el| el.text_color(p.accent))
                                .child(if strip.effects > 0 {
                                    format!("FX {}", strip.effects)
                                } else {
                                    "FX".into()
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_strip_effects(&fx_id);
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }

    /// The way to what else can be mixed in, and to how all of it is laid out:
    /// a list's last line, else under the levels, or behind the strips and
    /// then without words.
    fn render_additions(&mut self, worded: bool, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        if let Some(line) = self.typing(&EditTarget::MixName(None)) {
            return div()
                .h(px(34.0))
                .min_w(px(MASTER_WIDTH))
                .flex_none()
                .px_3()
                .rounded(px(8.0))
                .bg(p.button_hover_bg)
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Self::typed_line(line, 12.5, p))
                .into_any_element();
        }
        let open = self.menu.as_ref().is_some_and(|m| m.anchor == "mixer-add");
        let add = button("mixer-add", p)
            .relative()
            .px_0()
            .map(|el| {
                if self.listed() {
                    el.w(px(MASTER_WIDTH))
                } else if worded {
                    el.flex_1()
                } else {
                    el.w_full()
                }
            })
            .when(open, |el| el.bg(p.button_hover_bg))
            .child(self.track("mixer-add"))
            .child(icon("icons/plus.svg", px(13.0), p.accent))
            .when(worded, |el| el.child("Add"))
            .tooltip(move |_, cx| {
                cx.new(|_| Tip("Quiet apps, another input, an extra mix".into(), p))
                    .into()
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::MixerAdd, "mixer-add", window);
                cx.notify();
            }));
        let view = icon_button("mixer-view", "icons/sliders.svg", p.text_secondary, p)
            .relative()
            .child(self.track("mixer-view"))
            .tooltip(move |_, cx| {
                cx.new(|_| Tip("Size and place of the strips".into(), p))
                    .into()
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::MixerView, "mixer-view", window);
                cx.notify();
            }));
        div()
            .on_mouse_down(MouseButton::Left, keep_strip)
            .flex()
            .gap_1()
            .when(!worded, |el| el.flex_col().w(px(34.0)))
            .child(add)
            .child(view)
            .into_any_element()
    }

    fn render_master(&self, p: Palette) -> impl IntoElement + use<> {
        let db = |db: Option<f32>| db.map_or("−∞".into(), |db| format!("{db:.0}"));
        let lane = |label: &'static str, meter: crate::controls::Meter, color: Hsla| {
            div()
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(text(label, 11.0, p.text_secondary))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w(px(20.0))
                        .child(render_master_meter(meter.level, meter.hold, color, p)),
                )
                .child(title(db(meter.db()), 11.5, p).w(px(40.0)).text_center())
        };
        card(p)
            .w_full()
            .flex_1()
            .min_h_0()
            .p_3()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(title("Levels", 13.5, p))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .justify_around()
                    .child(lane("In", self.in_meter, p.monitor))
                    .child(lane("Out", self.out_meter, p.accent)),
            )
            .child(text("dB", 11.0, p.text_tertiary))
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
