//! Where the delay comes from, part by part, in a card over the footer's
//! figure while the pointer is on it. The engine is only asked then.

use gpui::{Context, FontWeight, Window, div, prelude::*};
use serde::Deserialize;

use crate::app::YapApp;
use crate::footer::Module;
use crate::scale::{dp, px};
use crate::theme::Palette;
use crate::ui::text;

/// What the engine answers to `audio.delay`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Delay {
    total_ms: f32,
    /// Measured rather than worked out from the buffers.
    measured: bool,
    input_ms: f32,
    margin_ms: f32,
    output_buffer_ms: f32,
    output_ms: f32,
    /// The output is a virtual cable, and its share was measured.
    cable: bool,
    cable_measured: bool,
    effects: Vec<EffectDelay>,
    /// From the mic to the user's own headphones, while they hear themselves.
    pub monitor_ms: Option<f32>,
    converted: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct EffectDelay {
    name: String,
    ms: f32,
}

/// Less than this shows as 0.0 ms.
const NOTHING: f32 = 0.05;

impl Delay {
    /// The parts in the order the sound goes through them.
    fn parts(&self) -> Vec<(String, f32)> {
        let mut parts = vec![("Reading your mic".to_owned(), self.input_ms)];
        // An effect that adds nothing is listed too: that is the usual question.
        parts.extend(self.effects.iter().map(|e| (e.name.clone(), e.ms)));
        parts.extend([
            ("Safety margin".to_owned(), self.margin_ms),
            ("Waiting to play".to_owned(), self.output_buffer_ms),
            (
                if self.cable {
                    "Virtual mic cable"
                } else {
                    "Output device"
                }
                .to_owned(),
                self.output_ms,
            ),
        ]);
        let effects = 1..1 + self.effects.len();
        let mut index = 0;
        parts.retain(|(_, ms)| {
            index += 1;
            effects.contains(&(index - 1)) || *ms >= NOTHING
        });
        parts
    }

    /// How far the figures can be trusted, when there is something to say.
    fn note(&self) -> Option<&'static str> {
        if self.converted {
            Some("Windows also converts the sound, which adds a little.")
        } else if !self.measured {
            Some("An estimate until yap has measured it.")
        } else if self.cable && !self.cable_measured {
            Some("The cable's part is an estimate.")
        } else {
            None
        }
    }
}

pub fn ms(value: f32) -> String {
    format!("{value:.1} ms")
}

impl YapApp {
    /// Over the delay in the footer while the pointer is on it.
    pub fn render_delay_card(
        &mut self,
        window: &Window,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let wanted = self.delay_hovered
            && self.module_shown(Module::Delay)
            && self.menu.is_none()
            && self.search.is_none()
            && self.drag.is_none();
        if !wanted && !self.delay_card_open {
            return None;
        }
        let shown = self.glide("delay-card", f32::from(u8::from(wanted)));
        self.delay_card_open = wanted || shown > 0.0;
        let delay = self.delay.clone()?;
        let figure = self.anchors.borrow().get("delay").copied()?;
        let viewport = window.viewport_size();
        const WIDTH: f32 = 264.0;
        let left =
            (dp(figure.left()) - 8.0).clamp(8.0, (dp(viewport.width) - WIDTH - 8.0).max(8.0));
        let bottom = dp(viewport.height) - dp(figure.top()) + 8.0 - (1.0 - shown) * 6.0;

        let parts = delay.parts();
        let most = parts.len().max(2) as f32 - 1.0;
        // The parts of one bar, from full to faint, and the same dot at each name.
        let shade = |index: usize| p.accent.opacity(1.0 - 0.72 * index as f32 / most);
        let mut bar = div().w_full().h(px(6.0)).flex().gap(px(2.0));
        let mut rows = div().flex().flex_col().gap(px(5.0));
        for (index, (name, time)) in parts.into_iter().enumerate() {
            if time >= NOTHING {
                let share = time / delay.total_ms.max(NOTHING);
                bar = bar.child(
                    div()
                        .h_full()
                        .min_w(px(2.0))
                        .flex_basis(gpui::relative(share))
                        .rounded(px(3.0))
                        .bg(shade(index)),
                );
            }
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .size(px(6.0))
                            .rounded(px(3.0))
                            .bg(shade(index)),
                    )
                    .child(
                        text(name, 12.0, p.text_secondary)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(text(ms(time), 12.0, p.text_primary).flex_none()),
            );
        }
        Some(
            div()
                .absolute()
                .left(px(left))
                .bottom(px(bottom))
                .w(px(WIDTH))
                .p_4()
                .rounded(px(14.0))
                .bg(p.dialog_bg)
                .shadow_lg()
                .opacity(shown)
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            text("Your mic to other apps", 12.5, p.text_primary)
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            text(ms(delay.total_ms), 12.5, p.text_primary)
                                .font_weight(FontWeight::SEMIBOLD),
                        ),
                )
                .child(bar)
                .child(rows)
                .children(delay.monitor_ms.map(|time| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .size(px(6.0))
                                .rounded(px(3.0))
                                .bg(p.monitor),
                        )
                        .child(text("Hearing yourself", 12.0, p.text_secondary).flex_1())
                        .child(text(ms(time), 12.0, p.text_primary))
                }))
                .children(delay.note().map(|note| text(note, 11.0, p.text_tertiary))),
        )
    }

    pub fn hover_delay(&mut self, over: bool, cx: &mut Context<Self>) {
        self.delay_hovered = over;
        if over && !self.tune.is_shown() {
            // Not what it was the last time.
            self.delay = None;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_parts_are_what_adds_up_and_every_effect() {
        let delay: Delay = serde_json::from_value(json!({
            "totalMs": 42.7, "sampleRate": 48000, "pathMs": 22.7, "measured": true,
            "inputMs": 1.7, "marginMs": 0.0, "outputBufferMs": 9.0, "outputMs": 12.0,
            "cable": true, "cableMeasured": false, "effectsMs": 20.0, "converted": false,
            "effects": [
                { "kind": "noiseSuppression", "name": "Noise suppression", "ms": 0.0 },
                { "kind": "plugin", "id": "a", "name": "Tuner", "ms": 20.0 },
            ],
        }))
        .unwrap();
        let parts = delay.parts();
        let names: Vec<&str> = parts.iter().map(|(name, _)| name.as_str()).collect();
        // The margin is nothing here, so it is left out. Effects stay.
        assert_eq!(
            names,
            [
                "Reading your mic",
                "Noise suppression",
                "Tuner",
                "Waiting to play",
                "Virtual mic cable"
            ]
        );
        let sum: f32 = parts.iter().map(|(_, ms)| ms).sum();
        assert!((sum - delay.total_ms).abs() < 0.01);
        assert_eq!(delay.note(), Some("The cable's part is an estimate."));
        assert_eq!(delay.monitor_ms, None);
    }
}
