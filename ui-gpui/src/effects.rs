//! An effect chain and the editor of its selected effect: the Mic page, and
//! what the Headphones page and the mixer's channels show for theirs.

use gpui::{AnyElement, Context, MouseButton, div, prelude::*};

use crate::app::{ChainTarget, EditTarget, YapApp};
use crate::chain_types::{EffectConfig, EffectKind, Note, ReverbStyle, SaturationStyle};
use crate::community::CommunityAction;
use crate::eq_canvas::format_freq;
use crate::icons::icon;
use crate::menu::{Action, BUILT_INS, MenuKind};
use crate::presets::{DELAYS, delay_style};
use crate::scale::px;
use crate::theme::Palette;
use crate::ui::{Tip, button, card, icon_button, text, title};
use crate::values::{Param, effect_spec};

/// The noise suppression modes: name and what each costs.
pub const NOISE_MODES: [(&str, &str); 3] = [
    ("No delay", "Adds no delay."),
    (
        "More removal",
        "Removes more between words. Others hear you about 20 ms later.",
    ),
    (
        "High quality",
        "Best with noise under your voice. More CPU, about 55 ms later.",
    ),
];

pub const REVERBS: [(ReverbStyle, &str, &str); 3] = [
    (ReverbStyle::Plate, "Plate", "Dense and bright right away."),
    (ReverbStyle::Hall, "Hall", "Large, and slow to build."),
    (ReverbStyle::Room, "Room", "Small and close."),
];

pub const SATURATIONS: [(SaturationStyle, &str, &str); 4] = [
    (SaturationStyle::Tube, "Tube", "Warm and full."),
    (SaturationStyle::Console, "Console", "Subtle glue."),
    (SaturationStyle::Tape, "Tape", "Soft highs, thick mids."),
    (
        SaturationStyle::Exciter,
        "Air",
        "Adds sparkle to the highs and leaves the rest alone.",
    ),
];

pub const NOTES: [(Note, &str); 7] = [
    (Note::Free, "Free"),
    (Note::Half, "1/2"),
    (Note::Quarter, "1/4"),
    (Note::DottedEighth, "1/8."),
    (Note::Eighth, "1/8"),
    (Note::EighthTriplet, "1/8T"),
    (Note::Sixteenth, "1/16"),
];

pub fn effect_name(effect: &EffectConfig) -> String {
    if let Some(label) = &effect.label {
        return label.clone();
    }
    match &effect.plugin {
        Some(plugin) if effect.kind == EffectKind::Plugin => plugin.name.clone(),
        _ => BUILT_INS
            .iter()
            .find(|(kind, ..)| *kind == effect.kind)
            .map_or("Plugin", |b| b.1)
            .into(),
    }
}

pub fn effect_icon(effect: &EffectConfig) -> &'static str {
    BUILT_INS
        .iter()
        .find(|(kind, ..)| *kind == effect.kind)
        .map_or("icons/plugin.svg", |b| b.3)
}

pub fn noise_mode(effect: &EffectConfig) -> usize {
    if effect.high_quality {
        2
    } else {
        usize::from(effect.inline)
    }
}

pub fn effect_summary(effect: &EffectConfig) -> String {
    match effect.kind {
        EffectKind::Gain => effect_spec(effect.kind, Param::Gain).format(effect.gain_db),
        EffectKind::HighPass => format!("Below {}", format_freq(effect.frequency_hz)),
        EffectKind::Equalizer => match effect.bands.as_ref().map_or(0, Vec::len) {
            1 => "1 band".into(),
            count => format!("{count} bands"),
        },
        EffectKind::Gate => format!("Opens at {:.0} dB", effect.threshold_db),
        EffectKind::Compressor => {
            format!("{:.1}:1 from {:.0} dB", effect.ratio, effect.threshold_db)
        }
        EffectKind::Limiter => format!("Ceiling {:.1} dB", effect.ceiling_db),
        EffectKind::Pitch => match effect.semitones {
            0.0 => "Unchanged".into(),
            -12.0 => "An octave down".into(),
            12.0 => "An octave up".into(),
            steps => effect_spec(effect.kind, Param::Semitones).format(steps),
        },
        EffectKind::Reverb => {
            let reverb = effect.reverb.unwrap_or_default();
            let style = REVERBS.iter().find(|r| r.0 == reverb.style);
            format!("{}, {:.1} s", style.map_or("", |r| r.1), reverb.decay_s)
        }
        EffectKind::Delay => {
            let delay = effect.delay.unwrap_or_default();
            let name = DELAYS[delay_style(&delay)];
            match NOTES.iter().find(|(note, _)| *note == delay.note) {
                Some((note, length)) if *note != Note::Free => {
                    format!("{name}, {length} at {:.0}", delay.bpm)
                }
                _ => format!("{name}, {:.0} ms", delay.time_ms),
            }
        }
        EffectKind::Doubler => {
            let doubler = effect.doubler.unwrap_or_default();
            format!("{:.0} cents, {:.0} ms", doubler.cents, doubler.spacing_ms)
        }
        EffectKind::Saturation => {
            let saturation = effect.saturation.unwrap_or_default();
            let style = SATURATIONS.iter().find(|s| s.0 == saturation.style);
            format!(
                "{}, {:.0} dB",
                style.map_or("", |s| s.1),
                saturation.drive_db
            )
        }
        EffectKind::NoiseSuppression => NOISE_MODES[noise_mode(effect)].0.into(),
        EffectKind::Tune => crate::tune_editor::summary(effect),
        EffectKind::Plugin => effect
            .plugin
            .as_ref()
            .map(|p| p.vendor.clone())
            .unwrap_or_default(),
    }
}

impl YapApp {
    pub fn render_mic(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let compact = self.compact;
        if compact && self.detail_open {
            return div()
                .size_full()
                .px_3()
                .pb_2()
                .flex()
                .child(self.render_editor(&ChainTarget::Mic, cx, p));
        }
        let column = div()
            .flex()
            .flex_col()
            .min_h_0()
            .gap_3()
            .map(|el| {
                if compact {
                    el.flex_1()
                } else {
                    el.w(px(300.0)).flex_none()
                }
            })
            .child(self.render_presets(cx, p))
            .child(self.render_effect_list(&ChainTarget::Mic, cx, p));
        div()
            .size_full()
            .px_3()
            .pb_2()
            .flex()
            .gap_3()
            .child(column)
            .when(!compact, |el| {
                el.child(self.render_editor(&ChainTarget::Mic, cx, p))
            })
    }

    fn render_presets(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let renaming = self
            .preset
            .clone()
            .and_then(|name| self.typing(&EditTarget::PresetRename(name)));
        if let Some(line) = renaming.or_else(|| self.typing(&EditTarget::PresetName)) {
            return div()
                .flex_none()
                .h(px(34.0))
                .px_3()
                .rounded(px(8.0))
                .bg(p.button_hover_bg)
                .flex()
                .items_center()
                .justify_between()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Self::typed_line(line, 13.0, p))
                .child(text("Enter to save", 11.0, p.text_tertiary));
        }
        let name = self.preset.clone().unwrap_or_else(|| "Presets".into());
        div()
            .flex_none()
            .flex()
            .gap_2()
            .child(
                self.picker(
                    "presets",
                    MenuKind::Preset,
                    Some("icons/star.svg"),
                    name,
                    cx,
                    p,
                )
                .flex_1(),
            )
            .when(self.community_from.is_some(), |el| {
                let open = Action::Community(CommunityAction::Open);
                el.child(
                    button("community-open", p)
                        .w(px(34.0))
                        .px_0()
                        .child(icon("icons/store.svg", px(15.0), p.text_primary))
                        .tooltip(move |_, cx| {
                            cx.new(|_| Tip("Presets from other people".into(), p))
                                .into()
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(open.clone(), window, cx);
                        })),
                )
            })
            .child(button("save-preset", p).child("Save").on_click(cx.listener(
                |this, _, window, cx| {
                    this.run(Action::NamePreset, window, cx);
                },
            )))
    }

    /// The selected effect's own card.
    pub fn render_editor(
        &mut self,
        target: &ChainTarget,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        if *target == ChainTarget::Mic
            && let Some(page) = self.render_voice_page(cx, p)
        {
            return page;
        }
        let index = self.selected(target);
        let frame = card(p).flex_1().min_w_0().h_full().flex().flex_col();
        let Some(effect) = self.chain(target).effects.get(index).cloned() else {
            return frame
                .items_center()
                .justify_center()
                .gap_3()
                .child(icon("icons/sparkle.svg", px(30.0), p.text_tertiary))
                .child(text(
                    "Add an effect to shape the sound",
                    14.0,
                    p.text_secondary,
                ))
                .into_any_element();
        };
        let compact = self.compact;
        // The one before leaves in the direction of travel through the list. A
        // plugin's own window cannot slide along, so its place stays still.
        let (fade, slide) = self.editor_turn();
        let slide = if effect.kind == EffectKind::Plugin {
            0.0
        } else {
            slide
        };
        let toggle = target.clone();
        let switch = self.switch(
            &format!("editor {target:?} {index}"),
            effect.enabled,
            cx,
            p,
            move |this, on| {
                this.update_effect(&toggle, index, |e| e.enabled = on);
            },
        );
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .when(compact || *target == ChainTarget::Headphones, |el| {
                el.child(
                    icon_button("editor-back", "icons/back.svg", p.text_primary, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.go_back();
                            cx.notify();
                        }),
                    ),
                )
            })
            .child(
                title(effect_name(&effect), 19.0, p)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(
                icon_button("editor-menu", "icons/more.svg", p.text_secondary, p)
                    .relative()
                    .child(self.track("editor-menu"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_menu(MenuKind::Effect(index), "editor-menu", window);
                        cx.notify();
                    })),
            )
            .child(switch);
        let body = match effect.kind {
            EffectKind::Equalizer => self
                .render_eq(target, index, &effect, cx, p)
                .into_any_element(),
            EffectKind::Plugin => self.render_plugin(&effect, cx, p).into_any_element(),
            EffectKind::Tune => self.render_tune(target, index, &effect, cx, p),
            _ => self.render_screen(target, index, &effect, cx, p),
        };
        frame
            .p(px(if compact { 12.0 } else { 18.0 }))
            .gap_3()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .relative()
                    .top(px(slide))
                    .opacity(fade * if effect.enabled { 1.0 } else { 0.55 })
                    .child(body),
            )
            .into_any_element()
    }

    // ---- Plugins ----

    fn render_plugin(
        &mut self,
        effect: &EffectConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let plugin = effect.plugin.clone().unwrap_or_default();
        let status = self
            .audio
            .plugins
            .iter()
            .find(|s| s.id == plugin.id)
            .cloned();
        let popped_out = self.plugin_host.popped_out.as_deref() == Some(plugin.id.as_str());
        let retry = Action::ResumePlugins(Some(plugin.id.clone()));
        let (message, offer): (String, Option<(&'static str, Action)>) =
            if self.audio.plugins_suspended.is_some() {
                (
                    "Plugins are paused.".into(),
                    Some(("Resume plugins", Action::ResumePlugins(None))),
                )
            } else if let Some(error) = status.as_ref().and_then(|s| s.error.clone()) {
                (error, Some(("Try again", retry)))
            } else if let Some(error) = self.plugin_host.error.clone() {
                (error, Some(("Try again", retry)))
            } else if popped_out {
                (
                    "Open in its own window.".into(),
                    Some(("Show it here", retry)),
                )
            } else if status.is_none_or(|s| !s.loaded) {
                (format!("Loading {}…", plugin.name), None)
            } else if self.plugin_host.is_opening() {
                (format!("Opening {}…", plugin.name), None)
            } else {
                (String::new(), None)
            };
        let clipped = self.plugin_host.is_clipped();
        let pop_out = Action::PopOut(plugin.id);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .when(clipped, |el| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(text("This plugin needs more room.", 12.5, p.text_secondary))
                        .child(
                            button("pop-out", p)
                                .child("Open in its own window")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.run(pop_out.clone(), window, cx)
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(self.track("plugin"))
                    .when(!message.is_empty(), |el| {
                        el.child(text(message, 13.0, p.text_secondary).text_center())
                    })
                    .when_some(offer, |el, (label, action)| {
                        el.child(button("plugin-offer", p).child(label).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.plugin_host.forget();
                                // Showing a popped-out editor again needs no reload.
                                if popped_out {
                                    cx.notify();
                                } else {
                                    this.run(action.clone(), window, cx);
                                }
                            },
                        )))
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effect_says_what_it_is_set_to() {
        for (kind, name, ..) in BUILT_INS {
            let effect = crate::presets::new_effect(kind);
            assert_eq!(effect_name(&effect), name);
            assert!(!effect_summary(&effect).is_empty(), "{name}");
        }
    }
}
