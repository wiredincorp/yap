//! The Headphones page: effects on what the computer plays, a quick EQ and
//! the key of the music.

use std::path::PathBuf;

use gpui::{Context, ExternalPaths, FontWeight, PathPromptOptions, div, prelude::*};
use serde_json::{Value, json};

use crate::app::{ChainTarget, YapApp};
use crate::autoeq;
use crate::cable_install::{Offer, Purpose};
use crate::cables::{self, Route};
use crate::chain_types::{EffectConfig, EffectKind, EqBand, EqShape};
use crate::icons::icon;
use crate::ipc::AudioDeviceInfo;
use crate::menu::{Action, MenuKind};
use crate::scale::px;
use crate::theme::Palette;
use crate::ui::{Tip, accent_button, button, card, id, quiet, source_link, text, title};
use crate::values::{QUICK_EQ, ValueId};

/// Larger than any setup: a file above this is something else.
const MAX_SETUP_BYTES: u64 = 256 * 1024;

impl YapApp {
    pub fn paste_eq(&mut self, cx: &mut Context<Self>) {
        match cx.read_from_clipboard().and_then(|item| item.text()) {
            Some(text) => self.import_eq(&text, None),
            None => self.say("Copy the text of a setup first."),
        }
    }

    pub fn choose_eq(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.import_eq_file(&paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn import_eq_file(&mut self, paths: &[PathBuf]) {
        let Some(path) = paths.first() else { return };
        let small = std::fs::metadata(path)
            .is_ok_and(|file| file.is_file() && file.len() <= MAX_SETUP_BYTES);
        match std::fs::read(path).ok().filter(|_| small) {
            Some(bytes) => self.import_eq(
                &String::from_utf8_lossy(&bytes),
                autoeq::name_from_file(path),
            ),
            None => self.say("Could not read that file as an AutoEq setup."),
        }
    }

    /// Loads a correction, in place of the one loaded before.
    fn import_eq(&mut self, text: &str, name: Option<String>) {
        let profile = match autoeq::parse(text) {
            Ok(profile) => profile,
            Err(problem) => return self.say(problem),
        };
        let skipped = profile.skipped;
        let effect = autoeq::effect(profile, name);
        let name = effect.label.clone().unwrap_or_default();
        let target = ChainTarget::Headphones;
        let before = self.hp_chain.effects.iter().position(|e| e.label.is_some());
        match before {
            Some(index) => {
                self.update_effect(&target, index, |old| *old = effect);
                self.select(&target, index);
            }
            None if self.hp_chain.effects.len() >= 16 => {
                return self.say("A chain can have up to 16 effects.");
            }
            None => self.insert_effect(&target, 0, effect),
        }
        self.prefs.set("HeadphoneEq", json!("Advanced"));
        self.say(if skipped > 0 {
            format!("Loaded {name}, without {skipped} filters yap cannot use")
        } else if self.audio.settings.headphones.enabled {
            format!("Loaded {name}")
        } else {
            format!("Loaded {name}. Turn on headphone effects to hear it")
        });
    }

    /// A flat EQ to shape by hand.
    pub fn start_advanced_eq(&mut self) {
        let shelf = |shape, frequency_hz| EqBand {
            shape,
            frequency_hz,
            q: 0.707,
            ..Default::default()
        };
        let bell = |frequency_hz| EqBand {
            frequency_hz,
            ..Default::default()
        };
        let bands = vec![
            shelf(EqShape::LowShelf, 100.0),
            bell(400.0),
            bell(1500.0),
            bell(4000.0),
            shelf(EqShape::HighShelf, 10_000.0),
        ];
        let effect = EffectConfig {
            kind: EffectKind::Equalizer,
            frequency_hz: 1000.0,
            bands: Some(bands),
            ..Default::default()
        };
        if self.hp_chain.effects.len() < 16 {
            self.insert_effect(&ChainTarget::Headphones, 0, effect);
        } else {
            self.say("A chain can have up to 16 effects.");
        }
    }

    /// The EQ card: five sliders, or every band.
    fn render_eq_card(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Div {
        let advanced = self.prefs.text("HeadphoneEq") == Some("Advanced");
        let index = self.advanced_eq_index();
        let views = self.choices(
            "hp-eq",
            &["Quick", "Advanced"],
            Some(usize::from(advanced)),
            cx,
            p,
            |this, choice| {
                this.selected_band = 0;
                this.prefs
                    .set("HeadphoneEq", json!(["Quick", "Advanced"][choice]));
            },
        );
        let loaded = index
            .filter(|_| advanced)
            .and_then(|i| self.hp_chain.effects[i].label.clone());
        let import = self.picker("import-eq", MenuKind::ImportEq, None, "AutoEq", cx, p);
        let header =
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(views)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(title(loaded.unwrap_or_default(), 14.0, p).truncate()),
                )
                .when(!advanced, |el| {
                    el.child(button("flat", p).child("Flat").on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.quick_eq_index().is_some() {
                                for band in 0..QUICK_EQ.len() {
                                    this.set_value(&ValueId::QuickEq(band), 0.0);
                                }
                            }
                            cx.notify();
                        },
                    )))
                })
                .child(import);
        let frame = card(p).p_4().flex().flex_col().gap_3().child(header);
        if !advanced {
            return frame.child(self.render_quick_eq(cx, p));
        }
        match index.and_then(|index| Some((index, self.hp_chain.effects.get(index)?.clone()))) {
            Some((index, effect)) => frame.child(self.render_eq(&ChainTarget::Headphones, index, &effect, cx, p)),
            None => frame.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(icon("icons/eq.svg", px(28.0), p.text_tertiary))
                    .child(text("Correct your headphones with an AutoEq setup, or shape every band yourself.", 13.5, p.text_secondary).text_center())
                    .child(source_link("AutoEq on GitHub", "https://github.com/jaakkopasanen/AutoEq".into(), p))
                    .child(button("start-eq", p).child("Start with a flat EQ").on_click(cx.listener(
                        |this, _, window, cx| this.run(Action::AdvancedEq, window, cx),
                    ))),
            ),
        }
    }

    pub fn render_headphones(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let compact = self.compact;
        let detail = self.detail_open;
        let target = ChainTarget::Headphones;
        let page = div()
            .id(id("headphones-page"))
            .size_full()
            .px_3()
            .pb_2()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent.opacity(0.10)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.import_eq_file(paths.paths());
                cx.notify();
            }));
        if compact {
            if detail {
                return page
                    .flex()
                    .child(self.render_editor(&target, cx, p))
                    .into_any_element();
            }
            let advanced = self.prefs.text("HeadphoneEq") == Some("Advanced");
            let path = self.render_path(cx, p);
            let eq = self
                .render_eq_card(cx, p)
                .h(px(if advanced { 680.0 } else { 300.0 }))
                .flex_none();
            let effects = self.render_effect_list(&target, cx, p);
            let area = self.scrolling("headphones", |el| {
                el.flex().flex_col().gap_3().child(path).child(eq).child(
                    div()
                        .h(px(280.0))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .child(effects),
                )
            });
            return page.child(area).into_any_element();
        }
        let column = div()
            .w(px(300.0))
            .flex_none()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.render_path(cx, p))
            .child(self.render_effect_list(&target, cx, p));
        let main = if detail {
            self.render_editor(&target, cx, p)
        } else {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .gap_3()
                .child(self.render_eq_card(cx, p).flex_1().min_h_0())
                .into_any_element()
        };
        page.flex()
            .gap_3()
            .child(column)
            .child(main)
            .into_any_element()
    }

    pub fn headphone_route(&self) -> Result<Route, &'static str> {
        let settings = &self.audio.settings;
        cables::headphone_route(
            &self.devices,
            settings.headphones.source_device_id.as_deref(),
            settings.headphones.output_device_id.as_deref(),
            settings.render_device_id.as_deref(),
        )
    }

    /// Turns the effects on with devices that work together.
    pub fn use_headphone_route(&mut self) {
        match self.headphone_route() {
            Ok(route) => {
                let headphones = &mut self.audio.settings.headphones;
                headphones.enabled = true;
                headphones.source_device_id = Some(route.carrier.id.clone());
                headphones.output_device_id = Some(route.headphones.id.clone());
                let patch = json!({
                    "enabled": true,
                    "sourceDeviceId": route.carrier.id,
                    "outputDeviceId": route.headphones.id,
                });
                self.engine
                    .send_fire_and_forget("headphones.configure", patch);
            }
            Err(problem) => self.say(problem),
        }
    }

    pub fn stop_headphone_effects(&mut self) {
        self.audio.settings.headphones.enabled = false;
        self.engine
            .send_fire_and_forget("headphones.configure", json!({ "enabled": false }));
    }

    /// Picks one end of the route, and another for the other end if it has to.
    pub fn pick_headphone_device(&mut self, patch: Value) {
        let settings = &mut self.audio.settings.headphones;
        let id = |key: &str| patch[key].as_str().map(str::to_owned);
        if let Some(source) = id("sourceDeviceId") {
            settings.source_device_id = Some(source);
        }
        if let Some(output) = id("outputDeviceId") {
            settings.output_device_id = Some(output);
        }
        if settings.enabled {
            self.use_headphone_route();
        } else {
            self.engine
                .send_fire_and_forget("headphones.configure", patch);
        }
    }

    /// On or off, and which headphones. How the sound gets there is worked
    /// out, and only shown.
    fn render_path(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let settings = self.audio.settings.headphones.clone();
        let state = self.audio.headphones.clone().unwrap_or_default();
        let route = self.headphone_route();
        let label = |device: &AudioDeviceInfo| cables::split_name(&device.name).0.to_owned();
        let is = |saved: &Option<String>, device: &AudioDeviceInfo| {
            saved
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&device.id))
        };
        // Saved devices that cannot work, though others here can.
        let astray = settings.enabled
            && route.as_ref().is_ok_and(|r| {
                !is(&settings.source_device_id, &r.carrier)
                    || !is(&settings.output_device_id, &r.headphones)
            });
        let windows = self.default_device("render").map(&label);
        let bypassed = settings.enabled
            && state.status == "running"
            && !self
                .default_device("render")
                .is_some_and(|d| is(&settings.source_device_id, d));
        let (status, ink) = match &route {
            Err(problem) => (
                (*problem).to_owned(),
                if settings.enabled {
                    p.amber
                } else {
                    p.text_secondary
                },
            ),
            Ok(_) if !settings.enabled => ("Effects off".into(), p.text_secondary),
            Ok(_) if astray => (
                "Effects on, but the sound has no way through yet".into(),
                p.amber,
            ),
            Ok(_) if state.error.is_some() => (state.error.clone().unwrap_or_default(), p.amber),
            Ok(_) if state.status != "running" => ("Starting…".into(), p.text_secondary),
            Ok(route) if bypassed && !settings.route_windows_output => (
                format!("Effects on for apps that play to {}", label(&route.carrier)),
                p.accent,
            ),
            Ok(_) if bypassed => (
                format!(
                    "Effects on, but Windows plays to {}",
                    windows.unwrap_or_default()
                ),
                p.amber,
            ),
            Ok(_) => ("Effects on for everything you hear".into(), p.accent),
        };
        let fix = if route.is_err() {
            Some("Get a virtual cable")
        } else if astray {
            Some("Fix it")
        } else if bypassed && settings.route_windows_output && state.error.is_none() {
            Some("Use it for everything")
        } else {
            None
        };
        let (headphones, carrier) = match &route {
            Ok(route) => (label(&route.headphones), Some(label(&route.carrier))),
            Err(_) => (
                self.device_name("render", settings.output_device_id.as_deref()),
                None,
            ),
        };
        let is_open = |anchor: &str| self.menu.as_ref().is_some_and(|m| m.anchor == anchor);
        let (open, source_open) = (is_open("hp-output"), is_open("hp-source"));
        let switch = self.switch("headphones", settings.enabled, cx, p, |this, on| {
            if on {
                this.use_headphone_route();
            } else {
                this.stop_headphone_effects();
            }
        });
        // It stands on the page itself. What can be picked shows so under the
        // pointer.
        div()
            .flex_none()
            .pb_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        quiet("hp-output", p)
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h(px(48.0))
                            .h_auto()
                            .py_1()
                            .rounded(px(12.0))
                            .px_2()
                            .gap_3()
                            .when(open, |el| el.bg(p.quiet_hover_bg))
                            .child(self.track("hp-output"))
                            .child(icon(
                                "icons/headphones.svg",
                                px(17.0),
                                if settings.enabled {
                                    p.accent
                                } else {
                                    p.text_secondary
                                },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                title(headphones, 13.5, p).min_w_0().truncate(),
                                            )
                                            .child(icon(
                                                "icons/chevron-down.svg",
                                                px(11.0),
                                                p.text_tertiary,
                                            )),
                                    )
                                    .child(text(status, 11.5, ink)),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_menu(MenuKind::HeadphoneOutput, "hp-output", window);
                                cx.notify();
                            })),
                    )
                    .child(switch),
            )
            .children(fix.map(|label| {
                accent_button("hp-fix", p)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.headphone_route().is_err() {
                            let offers = this.cable_offers();
                            let offer = offers.first().copied().unwrap_or(Offer::VbCableMore);
                            this.get_cable(offer, Purpose::Headphones, cx);
                            this.say(match offer {
                                Offer::VbCable => {
                                    "yap opens VB-CABLE's setup next. It is a donationware by VB-Audio, www.vb-cable.com."
                                }
                                _ => "yap picks the cable up once it is installed.",
                            });
                        } else if astray {
                            this.use_headphone_route();
                        } else {
                            // The engine moves Windows' output when this turns on.
                            for on in [false, true] {
                                let patch = json!({ "routeWindowsOutput": on });
                                this.engine
                                    .send_fire_and_forget("headphones.configure", patch);
                            }
                        }
                        cx.notify();
                    }))
            }))
            .child(
                div()
                    .pl_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("icons/speaker.svg", px(15.0), p.text_tertiary))
                    .child(self.slider(ValueId::HeadphoneGain, cx, p).flex_1())
                    .child(self.value_chip(&ValueId::HeadphoneGain, 12.0, cx, p))
                    .children(carrier.map(|name| {
                        let tip = format!("The sound travels through {name}. Click to change it");
                        quiet("hp-source", p)
                            .relative()
                            .size(px(28.0))
                            .flex_none()
                            .when(source_open, |el| el.bg(p.quiet_hover_bg))
                            .child(self.track("hp-source"))
                            .child(icon("icons/cable.svg", px(14.0), p.text_tertiary))
                            .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone().into(), p)).into())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_menu(MenuKind::HeadphoneSource, "hp-source", window);
                                cx.notify();
                            }))
                    })),
            )
    }

    fn render_quick_eq(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Div {
        let mut sliders = div().flex_1().min_h_0().flex().justify_around().gap_1();
        for (band, (name, _)) in QUICK_EQ.iter().enumerate() {
            let value = ValueId::QuickEq(band);
            sliders = sliders.child(
                div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(self.value_chip(&value, 12.5, cx, p))
                    .child(self.fader(value, 0.0, p.accent, cx, p).flex_1().min_h_0())
                    .child(text(*name, 12.0, p.text_secondary)),
            );
        }
        sliders
    }
}
