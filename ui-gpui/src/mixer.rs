//! The Mixer page: a strip for the microphone, the soundboard, each app that
//! runs and a second input, with their levels in the stream (what other apps
//! hear) and in the monitor (what you hear).

use std::sync::Arc;

use gpui::{AnyElement, Context, FontWeight, Hsla, MouseButton, RenderImage, div, img, prelude::*};
use serde_json::json;

use crate::app::{ChainTarget, EditTarget, MainTab, YapApp};
use crate::controls::render_master_meter;
use crate::icons::icon;
use crate::idle_apps::idle_strip;
use crate::ipc::AppInfo;
use crate::key_detector::Key;
use crate::menu::{Action, MenuKind};
use crate::mixes::MAX_MIXES;
use crate::scale::{dense, px};
use crate::strips::{Placed, keep_strip};
use crate::theme::Palette;
use crate::ui::{button, card, icon_button, id, lit_button, quiet, text, title};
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
/// A mix in a list keeps its levels under its name.
const MIX_HEIGHT: f32 = 230.0;
/// A strip in a list is one line from this width of window on, else two.
const ONE_LINE: f32 = 640.0;

/// What a strip says about its app.
pub fn app_status(app: &AppInfo) -> String {
    if let Some(error) = &app.error {
        return error.clone();
    }
    let status = match (app.running, app.active) {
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

/// "A" over "minor", or a dash while none is known.
fn render_key_name(key: Option<Key>, p: Palette) -> impl IntoElement {
    let (note, mode) = key.map_or(("—", " "), |key| (key.note(), key.mode()));
    div()
        .py_1()
        .flex()
        .flex_col()
        .items_center()
        .child(
            text(note, 30.0, p.text_primary)
                .line_height(px(36.0))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(text(mode, 12.5, p.text_secondary))
}

impl YapApp {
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
        for channel in self.shown_channels() {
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
                        [app] => app_status(app),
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
                detail: app_status(&app),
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
            strips.push(Placed {
                id: mix.id.clone(),
                width: if self.listed() { MIX_HEIGHT } else { MIX_WIDTH },
                element: self.render_mix(&mix, cx, p).into_any_element(),
            });
        }
        let list = self.listed();
        let end = self.render_additions(cx, p).into_any_element();
        let row = self.render_strips(strips, end, list);
        div()
            .size_full()
            .px_3()
            .pb_2()
            .flex()
            .gap_2()
            .child(row)
            .when(!list, |el| el.child(self.render_master(cx, p)))
            .into_any_element()
    }

    /// Strips below each other, their levels lying down.
    fn listed(&self) -> bool {
        self.compact || dense()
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

    /// What else can be mixed in.
    fn render_additions(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let hidden = self.hidden_apps().next().is_some();
        let second = self
            .channel("input2")
            .is_some_and(|c| c.enabled != Some(true));
        let add = |app: &Self,
                   key: &'static str,
                   label: &'static str,
                   kind: MenuKind,
                   cx: &mut Context<Self>| {
            quiet(key, p)
                .relative()
                .px_2()
                .gap_2()
                .justify_start()
                .child(app.track(key))
                .child(icon("icons/plus.svg", px(13.0), p.accent))
                .child(text(label, 12.5, p.text_primary))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu(kind.clone(), key, window);
                    cx.notify();
                }))
        };
        let name_line = |line| {
            div()
                .h(px(34.0))
                .px_3()
                .rounded(px(8.0))
                .bg(p.button_hover_bg)
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Self::typed_line(line, 12.5, p))
        };
        let list = self.listed();
        div()
            .flex_none()
            .flex()
            .gap_1()
            .map(|el| {
                if list {
                    el.w_full().flex_wrap()
                } else {
                    el.w(px(150.0)).h_full().flex_col()
                }
            })
            .when(hidden, |el| {
                el.child(add(
                    self,
                    "add-app",
                    "Hidden apps",
                    MenuKind::HiddenApps,
                    cx,
                ))
            })
            .when(second, |el| {
                el.child(add(self, "add-input", "Input 2", MenuKind::SecondInput, cx))
            })
            .when(self.channels.mixes.len() < MAX_MIXES, |el| {
                el.child(match self.typing(&EditTarget::MixName(None)) {
                    Some(line) => name_line(line).into_any_element(),
                    None => quiet("add-mix", p)
                        .px_2()
                        .gap_2()
                        .justify_start()
                        .child(icon("icons/plus.svg", px(13.0), p.accent))
                        .child(text("Extra mix", 12.5, p.text_primary))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.run(Action::NewMix, window, cx)),
                        )
                        .into_any_element(),
                })
            })
            .when(list, |el| el.child(self.render_key_line(cx, p)))
    }

    /// The key, for a list of strips: as small as the buttons beside it.
    fn render_key_line(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let key = self.mixer_detector.key().map_or("—".to_owned(), |key| {
            format!("{} {}", key.note(), key.mode())
        });
        quiet("key-source", p)
            .relative()
            .px_2()
            .gap_2()
            .child(self.track("key-source"))
            .child(text("Key", 12.5, p.text_secondary))
            .child(title(key, 12.5, p))
            .child(icon("icons/chevron-down.svg", px(10.0), p.text_tertiary))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::KeySource, "key-source", window);
                cx.notify();
            }))
    }

    /// The key of what plays into one of the strips. A click picks which.
    fn render_mixer_key(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let source = self.key_source();
        let name = if source == "mic" {
            "Mic".into()
        } else {
            self.channel(&source)
                .map(|c| c.name.clone())
                .unwrap_or_default()
        };
        let open = self.menu.as_ref().is_some_and(|m| m.anchor == "key-source");
        card(p)
            .id("key-source")
            .relative()
            .w_full()
            .flex_none()
            .p_3()
            .flex()
            .flex_col()
            .items_center()
            .cursor_pointer()
            .when(open, |el| el.bg(p.button_hover_bg))
            .hover(move |s| s.bg(p.button_hover_bg))
            .child(self.track("key-source"))
            .child(title("Key", 13.5, p))
            .child(render_key_name(self.mixer_detector.key(), p))
            .child(
                div()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(text(name, 11.0, p.text_tertiary).min_w_0().truncate())
                    .child(icon("icons/chevron-down.svg", px(10.0), p.text_tertiary)),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::KeySource, "key-source", window);
                cx.notify();
            }))
    }

    fn render_master(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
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
        let levels = card(p)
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
            .child(text("dB", 11.0, p.text_tertiary));
        div()
            .w(px(120.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(levels)
            .child(self.render_mixer_key(cx, p))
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
