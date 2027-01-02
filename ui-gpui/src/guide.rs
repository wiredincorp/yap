//! The setup guide: a few steps from a fresh install to being heard in other
//! apps. Also the two checks it uses, which Settings has as well: how loud
//! the microphone is, and a recording of the finished sound to listen to.

use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, MouseButton, Window, div, img, prelude::*};
use serde_json::json;

use crate::app::{MainTab, YapApp};
use crate::cables;
use crate::controls::render_studio_meter;
use crate::goxlr;
use crate::icons::icon;
use crate::ipc::{LevelReading, SoundCheck};
use crate::menu::{Action, MenuKind};
use crate::motion;
use crate::presets::STARTERS;
use crate::scale::{dp, px};
use crate::theme::Palette;
use crate::ui::{accent_button, button, icon_button, id, quiet, text, title};

const TITLES: [&str; 6] = [
    "Welcome to yap",
    "Your microphone",
    "What will you use yap for?",
    "Your sound",
    "Be heard in other apps",
    "All set",
];
const LAST: usize = TITLES.len() - 1;
const MICROPHONE: usize = 1;
const SOUND: usize = 3;
/// The step about the virtual cable.
pub const APPS: usize = 4;
/// The starters it offers; the rest are in the presets menu.
const OFFERED: [usize; 4] = [1, 2, 4, 5];
const CHECK_SECONDS: u32 = 10;
/// The pages for streaming and recording.
const STREAMING: [MainTab; 2] = [MainTab::Mixer, MainTab::Soundboard];

pub struct Guide {
    pub step: usize,
    opened: Instant,
    turned: Instant,
    forward: bool,
    /// It started audio, or muted the output, for its own test.
    started: bool,
    muted: bool,
    /// The microphone was loud enough to be someone talking.
    heard: bool,
    starter: Option<usize>,
}

/// Where the peaks of normal talking belong, in dBFS.
const TARGET: (f32, f32) = (-18.0, -10.0);

/// What to do about a finished reading: a headline and what it means.
fn level_advice(reading: &LevelReading) -> (String, String, bool) {
    if let Some(error) = &reading.error {
        return ("The check didn't finish".into(), error.clone(), false);
    }
    let (Some(speech), Some(loudest)) = (reading.speech_peak_db, reading.loudest_db) else {
        return (
            "yap didn't hear enough talking".into(),
            "Is this the mic you talk into, and is it unmuted?".into(),
            false,
        );
    };
    let middle = (TARGET.0 + TARGET.1) / 2.0;
    let change = if loudest >= -0.5 {
        (-6.0 - loudest).min(middle - speech).min(-2.0)
    } else if (TARGET.0..=TARGET.1).contains(&speech) {
        (-6.0 - loudest).min(0.0).max(TARGET.0 - speech)
    } else {
        // Never so far up that the loudest moment clips.
        (middle - speech).min(-6.0 - loudest)
    }
    .round();
    if speech < TARGET.0 && change < 2.0 {
        return (
            "Quiet, with loud peaks".into(),
            "More gain would clip those. A Compressor evens them out".into(),
            false,
        );
    }
    let how = "Turn the gain on your interface or mic, or its level in Windows";
    match change {
        c if c >= 2.0 => (
            format!("Turn your mic up about {c:.0} dB"),
            how.into(),
            false,
        ),
        c if c <= -2.0 => (
            format!("Turn your mic down about {:.0} dB", -c),
            how.into(),
            false,
        ),
        _ => (
            "Your level is good".into(),
            format!("You peak around {speech:.0} dB. Leave it as it is"),
            true,
        ),
    }
}

/// What the sound check is doing, or found.
fn check_status(check: &SoundCheck) -> String {
    match check.phase.as_str() {
        "recording" => format!(
            "Talk normally. {:.0} s left",
            (check.seconds - check.position).max(0.0).ceil()
        ),
        "waiting" => "Getting ready to play it…".into(),
        "playing" => check.output.as_ref().map_or_else(
            || "This is how others hear you".into(),
            |output| format!("This is how others hear you, on {output}"),
        ),
        "done" => match check.peak_db {
            None => "yap heard nothing. Check your mic".into(),
            Some(db) if db < -24.0 => "Done, but it was quiet. Turn your mic up".into(),
            Some(db) if db > -0.5 => "Done, but it clipped. Turn your mic down".into(),
            _ => "Done. Change your effects and compare".into(),
        },
        "stopped" => check.error.clone().unwrap_or("Stopped".into()),
        _ => format!("Record {CHECK_SECONDS} seconds and hear how you sound"),
    }
}

/// The name and state of a check, with its button on the right and how far
/// it is along the bottom.
fn check_row(
    name: &'static str,
    status: String,
    ink: Hsla,
    progress: Option<(f32, Hsla)>,
    action: impl IntoElement,
    p: Palette,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(text(name, 13.0, p.text_primary))
                        .child(text(status, 11.5, ink)),
                )
                .child(action),
        )
        .children(progress.map(|(share, color)| {
            div().w_full().h(px(4.0)).rounded_full().bg(p.rail).child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(color)
                    .w(gpui::relative(share.clamp(0.0, 1.0))),
            )
        }))
}

impl YapApp {
    // ---- Checks ----

    pub fn check_level(&mut self) {
        if !self.is_running() {
            return self.say("Start audio to check your level.");
        }
        self.level_check = LevelReading {
            measuring: true,
            ..Default::default()
        };
        self.engine
            .request("levelCheck", "level.check", json!({ "start": true }));
    }

    pub fn toggle_sound_check(&mut self) {
        if self.sound_check.is_active() {
            return self.stop_sound_check();
        }
        if !self.is_running() {
            return self.say("Start audio to run a sound check.");
        }
        self.engine.request(
            "soundCheck",
            "soundCheck.start",
            json!({ "seconds": CHECK_SECONDS }),
        );
    }

    fn stop_sound_check(&mut self) {
        self.engine
            .request("soundCheck", "soundCheck.stop", json!({}));
    }

    pub fn render_level_check(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let reading = &self.level_check;
        let finished = !reading.measuring
            && (reading.error.is_some() || reading.progress > 0.0 || reading.loudest_db.is_some());
        let (status, ink) = if reading.measuring {
            ("Keep talking…".to_owned(), p.text_secondary)
        } else if finished {
            let (headline, detail, good) = level_advice(reading);
            let ink = if good { p.accent } else { p.amber };
            (format!("{headline}. {detail}."), ink)
        } else {
            (
                "Talk for five seconds to see if your mic is loud enough".to_owned(),
                p.text_secondary,
            )
        };
        let progress = reading.measuring.then_some((reading.progress, p.accent));
        let label = if finished { "Check again" } else { "Check" };
        let action = button("level-check", p)
            .when(reading.measuring, |el| el.opacity(0.5))
            .child(label)
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.level_check.measuring {
                    this.check_level();
                }
                cx.notify();
            }));
        check_row("Mic level", status, ink, progress, action, p)
    }

    pub fn render_sound_check(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let check = &self.sound_check;
        let active = check.is_active();
        let progress = active.then(|| {
            let color = if check.phase == "recording" {
                p.warm
            } else {
                p.monitor
            };
            (check.position / check.seconds.max(0.1), color)
        });
        let label = match (active, check.phase.as_str()) {
            (true, _) => "Stop",
            (_, "done" | "stopped") => "Record again",
            _ => "Record and listen",
        };
        let action =
            button("sound-check", p)
                .child(label)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_sound_check();
                    cx.notify();
                }));
        check_row(
            "Sound check",
            check_status(check),
            p.text_secondary,
            progress,
            action,
            p,
        )
    }

    // ---- The guide ----

    pub fn open_guide(&mut self, step: usize) {
        self.menu = None;
        self.edit = None;
        self.capturing = None;
        self.prefs.set("SetupGuideSeen", json!(true));
        let now = Instant::now();
        self.guide = Some(Guide {
            step: 0,
            opened: now,
            turned: now,
            forward: true,
            started: false,
            muted: false,
            heard: false,
            starter: None,
        });
        self.guide_to(step.min(LAST));
    }

    fn guide_to(&mut self, step: usize) {
        if self.sound_check.is_active() {
            self.stop_sound_check();
        }
        let Some(guide) = &mut self.guide else {
            return;
        };
        guide.forward = step >= guide.step;
        guide.step = step;
        guide.turned = Instant::now();
        if step == MICROPHONE {
            self.test_microphone();
        }
    }

    pub fn guide_next(&mut self) {
        match &self.guide {
            Some(guide) if guide.step < LAST => self.guide_to(guide.step + 1),
            _ => self.close_guide(),
        }
    }

    /// Runs audio so there is a level to see. Until a cable is chosen the
    /// output is the speakers, and those must not play the user's voice.
    fn test_microphone(&mut self) {
        if self.is_running() || !self.engine.is_connected() {
            return;
        }
        let mute = self.cable_in_use().is_none() && !self.audio.settings.muted;
        if mute {
            self.set_muted(true);
        }
        self.engine.start_audio();
        if let Some(guide) = &mut self.guide {
            guide.started = true;
            guide.muted |= mute;
        }
    }

    pub fn close_guide(&mut self) {
        if self.sound_check.is_active() {
            self.stop_sound_check();
        }
        let Some(guide) = self.guide.take() else {
            return;
        };
        self.menu = None;
        // With a cable, others hear the user now; that is what they set up.
        // Without one, the speakers would, so audio stops before the mute ends.
        if self.cable_in_use().is_none() && guide.started && self.is_running() {
            self.engine.stop_audio();
        }
        if guide.muted && self.audio.settings.muted {
            self.set_muted(false);
        }
    }

    pub fn render_guide(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let level = self.in_meter.level;
        // The backdrop needs a drawn window, so it comes on the second frame.
        let guide = self.guide.as_mut()?;
        guide.heard |= level > 0.35;
        let (step, forward) = (guide.step, guide.forward);
        let opened = motion::progress(guide.opened, 0.2);
        let turned = motion::progress(guide.turned, 0.2);
        self.animating |= opened < 1.0 || turned < 1.0;
        let (shown, moved) = (motion::ease_out(opened), motion::ease_out(turned));
        let slide = (1.0 - moved) * if forward { 16.0 } else { -16.0 };

        let page = match step {
            0 => self.guide_welcome(p),
            MICROPHONE => self.guide_microphone(cx, p),
            SOUND => self.guide_sound(cx, p),
            APPS => self.guide_apps(cx, p),
            LAST => self.guide_summary(cx, p),
            _ => self.guide_uses(cx, p),
        };
        let mut dots = div().flex().items_center().gap(px(6.0));
        for dot in 0..=LAST {
            let on = self.glide(
                &format!("guide dot {dot}"),
                f32::from(u8::from(dot == step)),
            );
            dots = dots.child(
                div()
                    .h(px(6.0))
                    .w(px(6.0 + 14.0 * on))
                    .rounded_full()
                    .bg(if dot == step { p.accent } else { p.rail }),
            );
        }
        let next = match step {
            0 => "Get started",
            LAST => "Open yap",
            _ => "Continue",
        };
        let size = window.viewport_size();
        let width = (dp(size.width) - 24.0).min(540.0);
        let height = (dp(size.height) - 24.0).min(560.0);
        Some(
            div()
                .id("guide-behind")
                .absolute()
                .inset_0()
                .occlude()
                .opacity(shown)
                .bg(p.scrim_bg)
                .children(self.blurred.clone().map(|image| {
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(gpui::ObjectFit::Fill)
                }))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .relative()
                        .top(px(10.0 * (1.0 - shown)))
                        .w(px(width))
                        .h(px(height))
                        .p_6()
                        .rounded(px(18.0))
                        .bg(p.dialog_bg)
                        .shadow_xl()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .flex_none()
                                .h(px(34.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(dots)
                                .child(
                                    icon_button(
                                        "guide-close",
                                        "icons/close.svg",
                                        p.text_secondary,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.close_guide();
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .id("guide-page")
                                .relative()
                                .left(px(slide))
                                .opacity(0.15 + 0.85 * moved)
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap_4()
                                .when(step > 0, |el| el.child(title(TITLES[step], 22.0, p)))
                                .child(page),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    quiet("guide-back", p)
                                        .px_3()
                                        .child(text(
                                            if step == 0 { "Skip" } else { "Back" },
                                            13.0,
                                            p.text_secondary,
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if step == 0 {
                                                this.close_guide();
                                            } else {
                                                this.guide_to(step - 1);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(primary("guide-next", next, p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.guide_next();
                                        cx.notify();
                                    },
                                ))),
                        ),
                ),
        )
    }

    fn guide_welcome(&mut self, p: Palette) -> AnyElement {
        let connected = self.engine.is_connected();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .size(px(96.0))
                    .rounded(px(26.0))
                    .bg(p.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("icons/yap-mark.svg", px(86.0), p.on_accent)),
            )
            .child(title(TITLES[0], 26.0, p).pt_2())
            .child(
                text(
                    "Pick your mic, choose a sound, and use it in Discord, OBS or a game. It takes about a minute.",
                    13.5,
                    p.text_secondary,
                )
                .max_w(px(360.0))
                .text_center(),
            )
            .when(!connected, |el| {
                el.child(text(self.link.clone(), 12.0, p.amber))
            })
            .into_any_element()
    }

    fn guide_microphone(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let name = self.device_name("capture", self.audio.settings.capture_device_id.as_deref());
        let heard = self.guide.as_ref().is_some_and(|g| g.heard);
        let running = self.is_running();
        let (status, ink) = match (running, heard) {
            (false, _) => ("Start audio to see your level", p.text_secondary),
            (_, true) => ("yap hears you", p.accent),
            _ => (
                "Say something. The bar moves when yap hears you",
                p.text_secondary,
            ),
        };
        let picker = self
            .picker(
                "guide-input",
                MenuKind::Input,
                Some("icons/mic.svg"),
                name,
                cx,
                p,
            )
            .w_full();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(picker)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().w_full().h(px(22.0)).child(render_studio_meter(
                        self.in_meter.level,
                        self.in_meter.hold,
                        p,
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .min_h(px(34.0))
                            .child(text(status, 12.5, ink))
                            .when(!running, |el| {
                                el.child(button("guide-start", p).child("Start audio").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.test_microphone();
                                        cx.notify();
                                    }),
                                ))
                            }),
                    ),
            )
            .child(self.render_level_check(cx, p))
            .into_any_element()
    }

    /// What to show and what to hide. It starts from what is shown now, so
    /// going on without touching anything changes nothing.
    fn guide_uses(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let streams = STREAMING.into_iter().any(|tab| self.page_on(tab));
        let sings = self.has_vocal_pack();
        let mut cards = div().flex().flex_col().gap_2();
        let uses = [
            // yap is about the mic, so this one stays.
            ("Talking", "Calls, games and meetings", true),
            (
                "Streaming and recording",
                "Mixer, soundboard and app sound",
                streams,
            ),
            ("Singing", "Tune, reverb, echoes and vocal chains", sings),
        ];
        for (index, (name, detail, on)) in uses.into_iter().enumerate() {
            let card = div()
                .id(id(format!("guide use {index}")))
                .px_4()
                .h(px(54.0))
                .rounded(px(12.0))
                .bg(if on { p.card_selected_bg } else { p.button_bg })
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(text(name, 13.5, p.text_primary).font_weight(FontWeight::SEMIBOLD))
                        .child(text(detail, 11.5, p.text_secondary).truncate()),
                )
                .when(on, |el| {
                    el.child(icon("icons/check.svg", px(16.0), p.accent))
                });
            cards = cards.child(if index == 0 {
                card
            } else {
                card.when(!on, |el| el.hover(move |s| s.bg(p.button_hover_bg)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if index == 1 {
                            for tab in STREAMING {
                                this.turn_page_on(tab, !on);
                            }
                        } else {
                            this.set_vocal_pack(!on);
                        }
                        cx.notify();
                    }))
            });
        }
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(text(
                "Pick any. yap shows the tools for it and hides the rest.",
                13.0,
                p.text_secondary,
            ))
            .child(cards)
            .child(text(
                "What you hide adds no delay. Change it any time in Settings, Appearance.",
                12.5,
                p.text_tertiary,
            ))
            .into_any_element()
    }

    fn guide_sound(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let chosen = self.guide.as_ref().and_then(|g| g.starter);
        let mut cards = div().flex().flex_col().gap_2();
        for index in OFFERED {
            let (name, detail) = STARTERS[index];
            let on = chosen == Some(index);
            cards = cards.child(
                div()
                    .id(id(format!("guide sound {index}")))
                    .px_4()
                    .h(px(54.0))
                    .rounded(px(12.0))
                    .bg(if on { p.card_selected_bg } else { p.button_bg })
                    .when(!on, |el| el.hover(move |s| s.bg(p.button_hover_bg)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(
                                text(name, 13.5, p.text_primary).font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(text(detail, 11.5, p.text_secondary)),
                    )
                    .when(on, |el| {
                        el.child(icon("icons/check.svg", px(16.0), p.accent))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(guide) = &mut this.guide {
                            guide.starter = Some(index);
                        }
                        this.run(Action::LoadStarter(index), window, cx);
                    })),
            );
        }
        let note = if self.mic_chain.effects.is_empty() || chosen.is_some() {
            "You can change every part of it later."
        } else {
            "Picking one replaces the effects you have now."
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(text(note, 13.0, p.text_secondary))
            .child(cards)
            .child(self.render_sound_check(cx, p))
            .into_any_element()
    }

    fn guide_apps(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let used = self.cable_in_use();
        // Its own stream mix has the mic in it as well, without yap.
        let goxlr_step = used
            .as_ref()
            .filter(|_| self.used_input().is_some_and(goxlr::is_goxlr))
            .map(|cable| {
                let (label, _) = cables::split_name(&cable.recording_name);
                let say = |words: String| text(words, 12.0, p.text_secondary).pt_1();
                div()
                    .p_4()
                    .rounded(px(12.0))
                    .bg(p.track_bg)
                    .child(title("On your GoXLR", 14.0, p))
                    .child(say(format!(
                        "Your stream gets your mic without yap through Broadcast Stream Mix. In the GoXLR app's routing table, turn off Mic to Broadcast Stream Mix. Then add {label} in OBS next to it."
                    )))
                    .child(say(
                        "Leave Mic to Chat Mic on, because yap listens to that. Keep Chat as the output in Discord.".into(),
                    ))
            });
        let choices = self.cable_choices();
        let explain = if choices.is_empty() {
            "Other apps hear yap through a virtual cable, a small driver. Get one here and yap sets it up."
        } else {
            "Other apps hear yap through a virtual cable. Pick the one to use."
        };
        let mut list = div().flex().flex_col().gap_2();
        for cable in choices {
            let (on, device) = (cable.on, cable.playback_id.clone());
            list = list.child(
                div()
                    .id(id(format!("guide cable {}", cable.playback_id)))
                    .px_4()
                    .h(px(54.0))
                    .rounded(px(12.0))
                    .bg(if on { p.card_selected_bg } else { p.button_bg })
                    .when(!on, |el| el.hover(move |s| s.bg(p.button_hover_bg)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon("icons/cable.svg", px(16.0), p.text_secondary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                text(cable.name, 13.5, p.text_primary)
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(text(cable.detail, 11.5, p.text_secondary).truncate()),
                    )
                    .when(on, |el| {
                        el.child(icon("icons/check.svg", px(16.0), p.accent))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.use_cable(&device);
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(text(explain, 13.0, p.text_secondary))
            .child(list)
            .children(self.render_cable_problem(cx, p))
            .children(used.map(|cable| {
                div()
                    .p_4()
                    .rounded(px(12.0))
                    .bg(p.track_bg)
                    .child(text(
                        "In Discord, OBS or your game, choose this microphone:",
                        12.0,
                        p.text_secondary,
                    ))
                    .child(title(cable.recording_name, 14.0, p).pt_1())
            }))
            .children(goxlr_step)
            .children(self.render_cable_offers(cx, p))
            .into_any_element()
    }

    fn guide_summary(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let mic = self.device_name("capture", self.audio.settings.capture_device_id.as_deref());
        let heard =
            self.guide.as_ref().is_some_and(|g| g.heard) || self.level_check.loudest_db.is_some();
        let effects = self.mic_chain.effects.iter().filter(|e| e.enabled).count();
        let sound = match effects {
            0 => "No effects yet".to_owned(),
            1 => "1 effect".to_owned(),
            count => format!("{count} effects"),
        };
        let cable = self.cable_in_use();
        let routed = cable.is_some();
        let route = cable.map_or("Not connected yet".to_owned(), |c| {
            format!("Apps pick “{}”", c.recording_name)
        });
        let rows = [
            (MICROPHONE, "Microphone", mic, heard),
            (SOUND, "Sound", sound, effects > 0),
            (APPS, "Other apps", route, routed),
        ];
        let mut list = div().flex().flex_col().gap_2();
        for (step, name, detail, good) in rows {
            list = list.child(
                div()
                    .id(id(format!("guide summary {step}")))
                    .px_4()
                    .h(px(58.0))
                    .rounded(px(12.0))
                    .bg(p.button_bg)
                    .hover(move |s| s.bg(p.button_hover_bg))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon(
                        if good {
                            "icons/check.svg"
                        } else {
                            "icons/info.svg"
                        },
                        px(17.0),
                        if good { p.accent } else { p.amber },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                text(name, 13.5, p.text_primary).font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(text(detail, 11.5, p.text_secondary).truncate()),
                    )
                    .when(!good, |el| el.child(text("Fix", 12.5, p.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.guide_to(step);
                        cx.notify();
                    })),
            );
        }
        let note = if routed {
            "yap keeps running in the tray when you close its window."
        } else {
            "Without a virtual cable only you hear yap. You can add one any time from the mic button at the bottom."
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(list)
            .child(text(note, 12.5, p.text_secondary))
            .child(text(
                "Open this guide again from Settings, About.",
                12.5,
                p.text_tertiary,
            ))
            .into_any_element()
    }
}

/// The one button a page leads to.
fn primary(key: &'static str, label: &'static str, p: Palette) -> gpui::Stateful<Div> {
    accent_button(key, p)
        .h(px(40.0))
        .px_5()
        .rounded(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(speech: f32, loudest: f32) -> LevelReading {
        LevelReading {
            speech_peak_db: Some(speech),
            loudest_db: Some(loudest),
            ..Default::default()
        }
    }

    #[test]
    fn level_advice_aims_for_the_middle_without_clipping() {
        let advice = |speech, loudest| level_advice(&reading(speech, loudest)).0;
        assert_eq!(advice(-14.0, -9.0), "Your level is good");
        assert_eq!(advice(-30.0, -24.0), "Turn your mic up about 16 dB");
        assert_eq!(advice(-26.0, -14.0), "Turn your mic up about 8 dB");
        assert_eq!(advice(-24.0, -6.0), "Quiet, with loud peaks");
        assert_eq!(advice(-4.0, -2.0), "Turn your mic down about 10 dB");
        assert_eq!(advice(-12.0, 0.0), "Turn your mic down about 6 dB");
        let nothing = level_advice(&LevelReading::default());
        assert_eq!(nothing.0, "yap didn't hear enough talking");
    }

    #[test]
    fn a_sound_check_says_what_it_found() {
        let done = |peak_db| {
            check_status(&SoundCheck {
                phase: "done".into(),
                peak_db,
                ..Default::default()
            })
        };
        assert!(done(None).contains("nothing"));
        assert!(done(Some(-30.0)).contains("quiet"));
        assert!(done(Some(0.0)).contains("clipped"));
        assert!(done(Some(-8.0)).starts_with("Done. "));
    }
}
