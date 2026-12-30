//! The Headphones page: effects on what the computer plays, a quick EQ and
//! presets for thousands of headphone models from AutoEq.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Div, ExternalPaths, FontWeight, Hsla, PathPromptOptions, Stateful, div,
    prelude::*,
};
use serde_json::{Value, json};

use crate::app::{ChainTarget, YapApp};
use crate::autoeq;
use crate::cable_install::{Offer, Progress, Purpose};
use crate::cables::{self, Route};
use crate::chain_types::{EffectConfig, EffectKind, EqBand, EqShape};
use crate::device_page::Part;
use crate::icons::icon;
use crate::ipc::AudioDeviceInfo;
use crate::menu::{Action, MenuKind};
use crate::scale::{pick, px};
use crate::theme::Palette;
use crate::tunings::TuningAction;
use crate::ui::{Tip, accent_button, button, card, id, quiet, source_link, text};
use crate::values::{QUICK_EQ, ValueId};

/// Larger than any setup: a file above this is something else.
const MAX_SETUP_BYTES: u64 = 256 * 1024;

/// How the headphone effects are doing.
struct PathState {
    status: String,
    ink: Hsla,
    wrong: bool,
    fix: Option<PathFix>,
    headphones: String,
    works: bool,
    needs_cable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathFix {
    /// Devices that work together.
    Route,
    /// Windows plays somewhere else.
    Windows,
}

impl PathFix {
    fn label(self) -> &'static str {
        match self {
            Self::Route => "Fix routing",
            Self::Windows => "Route Windows audio here",
        }
    }
}

#[derive(Clone)]
enum FooterFix {
    EnableCable(String, String),
    GetCable,
    Path(PathFix),
}

/// The way to a cable for the headphones.
struct CableSetup {
    button: AnyElement,
    /// How getting it is going.
    progress: Option<String>,
    /// The one to get; none when there is one to turn on.
    offer: Option<Offer>,
}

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
        self.take_tuning(autoeq::effect(profile, name), skipped);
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
        let preset = self.render_tuning_picker(cx, p);
        let header =
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(views)
                .child(div().flex_1())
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
                .child(preset);
        let frame = card(p).p_4().flex().flex_col().gap_3().child(header);
        if !advanced {
            return frame.child(self.render_quick_eq(cx, p));
        }
        match index.and_then(|index| Some((index, self.hp_chain.effects.get(index)?.clone()))) {
            Some((index, effect)) => {
                // An EQ that is off shows what it would do.
                let lit = self.glide("hp-eq lit", if effect.enabled { 1.0 } else { 0.4 });
                let eq = self.render_eq(&ChainTarget::Headphones, index, &effect, cx, p);
                frame.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .opacity(lit)
                        .child(eq),
                )
            }
            None => frame.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(icon("icons/eq.svg", px(28.0), p.text_tertiary))
                    .child(
                        text(
                            "Choose your headphones above to correct them, or shape every band yourself.",
                            13.5,
                            p.text_secondary,
                        )
                        .text_center(),
                    )
                    .child(source_link(
                        "AutoEq on GitHub",
                        "https://github.com/jaakkopasanen/AutoEq".into(),
                        p,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(
                                accent_button("choose-headphones", p)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Choose your headphones")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run(Action::Tuning(TuningAction::Open), window, cx)
                                    })),
                            )
                            .child(button("start-eq", p).child("Start with a flat EQ").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.run(Action::AdvancedEq, window, cx)
                                }),
                            )),
                    ),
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
            let eq = self
                .render_eq_card(cx, p)
                .h(px(if advanced { 680.0 } else { 300.0 }))
                .flex_none();
            let effects = self.render_effect_list(&target, cx, p);
            let area = self.scrolling("headphones", |el| {
                el.flex().flex_col().gap_3().child(eq).child(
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
            // Until some are chosen, those the user hears themselves in.
            settings
                .headphones
                .output_device_id
                .as_deref()
                .or(settings.monitor_device_id.as_deref()),
            settings.render_device_id.as_deref(),
        )
    }

    /// A virtual cable installed on this PC that is turned off in Windows and
    /// not used by the microphone.
    fn disabled_headphone_cable(&self) -> Option<(String, String)> {
        let mic = self.audio.settings.render_device_id.as_deref();
        self.cable_states
            .iter()
            .find(|cable| {
                !(cable.playback.enabled && cable.recording.enabled)
                    && !mic.is_some_and(|id| id.eq_ignore_ascii_case(&cable.playback.id))
            })
            .map(|cable| (cable.name.clone(), cable.playback.id.clone()))
    }

    /// Turns the effects on with devices that work together.
    pub fn use_headphone_route(&mut self) {
        match self.headphone_route() {
            Ok(route) => {
                let headphones = &mut self.audio.settings.headphones;
                // First time turning headphones on: route Windows audio automatically
                // so the user hears their EQ immediately without manual Windows settings.
                let first_time = headphones.source_device_id.is_none();
                headphones.enabled = true;
                headphones.source_device_id = Some(route.carrier.id.clone());
                headphones.output_device_id = Some(route.headphones.id.clone());
                if first_time {
                    headphones.route_windows_output = true;
                }
                let mut patch = json!({
                    "enabled": true,
                    "sourceDeviceId": route.carrier.id,
                    "outputDeviceId": route.headphones.id,
                });
                if first_time {
                    patch["routeWindowsOutput"] = json!(true);
                }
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

    /// How the headphone effects are doing, and what would put them right.
    fn path_state(&self, p: Palette) -> PathState {
        let settings = &self.audio.settings.headphones;
        let state = self.audio.headphones.clone().unwrap_or_default();
        let route = self.headphone_route();
        let label = |device: &AudioDeviceInfo| cables::split_name(&device.name).0.to_owned();
        let carrier_label = |device: &AudioDeviceInfo| {
            let (short, full) = cables::split_name(&device.name);
            if cables::is_cable_endpoint(device) && !full.is_empty() {
                full.to_owned()
            } else {
                short.to_owned()
            }
        };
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
        let windows = self.default_device("render").map(label);
        let bypassed = settings.enabled
            && state.status == "running"
            && !self
                .default_device("render")
                .is_some_and(|d| is(&settings.source_device_id, d));
        let (status, ink, wrong) = match &route {
            Err(problem) => (
                (*problem).to_owned(),
                if settings.enabled {
                    p.amber
                } else {
                    p.text_secondary
                },
                true,
            ),
            Ok(_) if !settings.enabled => ("Effects off".into(), p.text_secondary, false),
            Ok(_) if astray => (
                "Effects on, but the sound has no way through yet".into(),
                p.amber,
                true,
            ),
            Ok(_) if state.error.is_some() => {
                (state.error.clone().unwrap_or_default(), p.amber, true)
            }
            Ok(_) if state.status != "running" => ("Starting…".into(), p.text_secondary, false),
            Ok(route) if bypassed && !settings.route_windows_output => (
                format!(
                    "Effects on for apps sent to {}",
                    carrier_label(&route.carrier)
                ),
                p.accent,
                false,
            ),
            Ok(_) if bypassed => (
                format!(
                    "Effects on, but Windows plays to {}",
                    windows.unwrap_or_default()
                ),
                p.amber,
                true,
            ),
            Ok(_) => ("Effects on for everything you hear".into(), p.accent, false),
        };
        let fix = if route.is_err() {
            None
        } else if astray {
            Some(PathFix::Route)
        } else if bypassed && settings.route_windows_output && state.error.is_none() {
            Some(PathFix::Windows)
        } else {
            None
        };
        let headphones = match &route {
            Ok(route) => label(&route.headphones),
            Err(_) => "Headphone effects".into(),
        };
        PathState {
            status,
            ink,
            wrong,
            fix,
            headphones,
            works: route.is_ok(),
            needs_cable: matches!(route, Err(cables::NO_CARRIER)),
        }
    }

    fn fix_path(&mut self, fix: PathFix) {
        if fix == PathFix::Route {
            return self.use_headphone_route();
        }
        // Windows is asked again even if it was before.
        let headphones = &mut self.audio.settings.headphones;
        let was_on = std::mem::replace(&mut headphones.route_windows_output, true);
        for on in [false, true].into_iter().skip(usize::from(!was_on)) {
            self.engine
                .send_fire_and_forget("headphones.configure", json!({ "routeWindowsOutput": on }));
        }
    }

    fn render_path_fix(
        &self,
        fix: PathFix,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        accent_button("hp-fix", p)
            .font_weight(FontWeight::SEMIBOLD)
            .child(fix.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.fix_path(fix);
                cx.notify();
            }))
    }

    fn start_cable_offer(&mut self, cx: &mut Context<Self>) {
        let offer = self
            .cable_offers()
            .first()
            .copied()
            .unwrap_or(Offer::VbCableMore);
        self.get_cable(offer, Purpose::Headphones, cx);
        self.say(if offer == Offer::VbCable {
            "Opening VB-CABLE setup. Once installed, yap turns headphone effects on automatically."
        } else {
            "Once the virtual cable is installed, yap picks it up automatically."
        });
    }

    fn apply_footer_fix(&mut self, fix: FooterFix, cx: &mut Context<Self>) {
        match fix {
            FooterFix::EnableCable(name, playback_id) => {
                self.engine.request(
                    "cable.prepared",
                    "cables.prepare",
                    json!({ "playbackId": playback_id }),
                );
                self.say(format!("Enabling {name}…"));
            }
            FooterFix::GetCable => self.start_cable_offer(cx),
            FooterFix::Path(fix) => self.fix_path(fix),
        }
    }

    /// Gets the headphones the cable they need, and what there is to know
    /// about that one.
    fn render_cable_setup(&self, cx: &mut Context<Self>, p: Palette) -> CableSetup {
        if let Some((name, playback_id)) = self.disabled_headphone_cable() {
            let button = accent_button("hp-enable-cable", p)
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("Enable {name}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.engine.request(
                        "cable.prepared",
                        "cables.prepare",
                        json!({ "playbackId": playback_id }),
                    );
                    this.say(format!("Enabling {name}…"));
                    cx.notify();
                }));
            return CableSetup {
                button: button.into_any_element(),
                progress: None,
                offer: None,
            };
        }
        let offer = self.cable_offers().first().copied();
        let offer = offer.unwrap_or(Offer::VbCableMore);
        let progress = self.cable_installer.progress();
        let ours = offer == Offer::VbCable;
        let busy = ours && matches!(progress, Progress::Downloading | Progress::Installing);
        let label = match (offer, progress) {
            (Offer::VbCable, Progress::Downloading) => "Downloading VB-CABLE…",
            (Offer::VbCable, Progress::Installing) => "Finish VB-CABLE setup…",
            (Offer::VbCable, Progress::Installed) => "Open VB-CABLE setup again",
            (Offer::VbCable, _) => "Install VB-CABLE (free)",
            (Offer::VirtualAudioCable, _) => "Get Virtual Audio Cable Lite (free)",
            (Offer::VbCableMore, _) => "Get VB-CABLE A+B",
        };
        let told = ours && !matches!(progress, Progress::Idle);
        let button = accent_button("hp-install-cable", p)
            .font_weight(FontWeight::SEMIBOLD)
            .when(busy, |el| el.opacity(0.75))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.get_cable(offer, Purpose::Headphones, cx);
                this.say(if ours {
                    "Opening VB-CABLE setup. Once installed, yap turns headphone effects on automatically."
                } else {
                    "Once the virtual cable is installed, yap picks it up automatically."
                });
                cx.notify();
            }));
        CableSetup {
            button: button.into_any_element(),
            progress: told.then(|| self.offer_detail(offer)),
            offer: Some(offer),
        }
    }

    /// What goes through the effects, and the cable it takes.
    fn path_scope(&self) -> &'static str {
        let headphones = &self.audio.settings.headphones;
        let untouched = !headphones.enabled && headphones.source_device_id.is_none();
        if headphones.route_windows_output || untouched {
            "All Windows audio"
        } else {
            "Selected apps only"
        }
    }

    fn render_path_switch(&mut self, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let on = self.audio.settings.headphones.enabled;
        self.switch("headphones", on, cx, p, |this, on| {
            if on {
                this.use_headphone_route();
            } else {
                this.stop_headphone_effects();
            }
        })
    }

    /// The headphone effects under the headphones on the page for devices:
    /// how they are doing, and all it takes to set them up.
    pub fn render_headphone_setup(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let state = self.path_state(p);
        let foot = div().flex().flex_col().items_center().gap_2();
        let says = |line: String, ink| {
            text(line, 11.5, ink)
                .max_w(px(230.0))
                .text_center()
                .line_height(px(15.0))
        };
        if state.needs_cable {
            let setup = self.render_cable_setup(cx, p);
            let why = setup.progress.unwrap_or_else(|| {
                "Effects on what you hear need a virtual cable of their own.".into()
            });
            return foot
                .child(says(why, p.text_secondary))
                .child(setup.button)
                .when(setup.offer == Some(Offer::VbCable), |el| {
                    el.child(source_link(
                        "By VB-Audio",
                        "https://vb-audio.com/Cable/".into(),
                        p,
                    ))
                });
        }
        if !state.works {
            return foot.child(says(state.status, state.ink));
        }
        let switch = self.render_path_switch(cx, p);
        foot.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(text("Effects on what you hear", 12.5, p.text_primary))
                .child(switch),
        )
        .child(match state.fix {
            Some(fix) => div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(says(state.status, state.ink))
                .child(self.render_path_fix(fix, cx, p)),
            None => div().child(
                quiet("device-source", p)
                    .relative()
                    .h(px(26.0))
                    .px_2()
                    .gap(px(5.0))
                    .child(self.track("device-source"))
                    .child(text(self.path_scope(), 11.5, p.text_secondary))
                    .child(icon("icons/chevron-down.svg", px(9.0), p.text_tertiary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_menu(MenuKind::HeadphoneSource, "device-source", window);
                        cx.notify();
                    })),
            ),
        })
    }

    /// In the microphone's place in the footer: the effects on or off, and
    /// which headphones. How the sound gets there is worked out, and only
    /// said when something is wrong.
    pub fn render_footer_phones(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Div {
        let on = self.audio.settings.headphones.enabled;
        let state = self.path_state(p);
        let fix = if state.needs_cable {
            Some(match self.disabled_headphone_cable() {
                Some((name, id)) => (format!("Enable {name}"), FooterFix::EnableCable(name, id)),
                None => ("Get a virtual cable".into(), FooterFix::GetCable),
            })
        } else {
            state
                .fix
                .map(|fix| (fix.label().to_owned(), FooterFix::Path(fix)))
        };
        let tip = if on {
            "Turn the effects off"
        } else {
            "Turn the effects on"
        };
        let toggle = self
            .render_toggle("hp-effects", "icons/eq.svg", on, p.accent, p)
            .tooltip(move |_, cx| cx.new(|_| Tip(tip.into(), p)).into())
            .on_click(cx.listener(move |this, _, _, cx| {
                if on {
                    this.stop_headphone_effects();
                } else {
                    this.use_headphone_route();
                }
                cx.notify();
            }));
        let line = |says: String, ink| {
            text(says, 11.5, ink)
                .line_height(px(15.0))
                .min_w_0()
                .truncate()
        };
        let second = match fix {
            Some((label, fix)) => div()
                .id("hp-fix")
                .min_w_0()
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .child(line(label, p.accent).font_weight(FontWeight::SEMIBOLD))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.apply_footer_fix(fix.clone(), cx);
                    cx.notify();
                }))
                .into_any_element(),
            None => {
                let ink = if state.wrong {
                    p.amber
                } else {
                    p.text_secondary
                };
                line(state.status.clone(), ink).into_any_element()
            }
        };
        let says = state.status;
        div().w_full().flex().items_center().child(toggle).child(
            quiet("hp-output", p)
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(pick(48.0, 40.0)))
                .rounded(px(12.0))
                .px_2()
                .gap_2()
                .child(self.track("hp-output"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            text(state.headphones, 13.0, p.text_primary)
                                .line_height(px(17.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate(),
                        )
                        .child(second),
                )
                .child(icon("icons/chevron-down.svg", px(12.0), p.text_secondary))
                .tooltip(move |_, cx| cx.new(|_| Tip(says.clone().into(), p)).into())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_devices(Part::Headphones, window);
                    cx.notify();
                })),
        )
    }

    /// In the levels' place in the footer: how loud the headphones are.
    pub fn render_footer_volume(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Div {
        div().w_full().flex().justify_center().child(
            div()
                .w_full()
                .max_w(px(320.0))
                .flex()
                .items_center()
                .gap_2()
                .child(icon("icons/speaker.svg", px(15.0), p.text_secondary))
                .child(self.slider(ValueId::HeadphoneGain, cx, p).flex_1())
                .child(self.value_chip(&ValueId::HeadphoneGain, 12.0, cx, p)),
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
