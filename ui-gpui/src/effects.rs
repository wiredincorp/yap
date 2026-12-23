//! An effect chain and the editor of its selected effect: the Mic page, and
//! what the Headphones page and the mixer's channels show for theirs.

use gpui::{
    AnyElement, ClickEvent, Context, Div, Hsla, MouseButton, MouseDownEvent, ScrollEvent, div,
    prelude::*, relative, rgba,
};

use crate::app::{ChainTarget, Drag, EditTarget, YapApp};
use crate::chain_types::{EffectConfig, EffectKind, EqBand, EqShape};
use crate::controls::render_reduction;
use crate::eq_canvas::{
    BAND_COLORS, CORNER, GRID_DB, GRID_HZ, MARGIN, MAX_FREQ, MIN_FREQ, format_freq, hit_test_band,
    render_eq_canvas, x_to_freq, y_to_db,
};
use crate::icons::icon;
use crate::menu::{Action, BUILT_INS, MenuKind};
use crate::presets::{STYLES, apply_style, auto_makeup, style_of};
use crate::scale::{dp, px};
use crate::theme::Palette;
use crate::ui::{button, card, icon_button, id, quiet, text, title};
use crate::values::{BandParam, Param, ValueId, effect_spec};

const SHAPES: [(EqShape, &str); 8] = [
    (EqShape::LowCut, "Low cut"),
    (EqShape::LowShelf, "Low shelf"),
    (EqShape::Bell, "Bell"),
    (EqShape::Notch, "Notch"),
    (EqShape::BandPass, "Band pass"),
    (EqShape::TiltShelf, "Tilt"),
    (EqShape::HighShelf, "High shelf"),
    (EqShape::HighCut, "High cut"),
];
const SLOPES: [f32; 6] = [6.0, 12.0, 18.0, 24.0, 36.0, 48.0];
/// The height of a label in the graph.
const LABEL: f32 = 14.0;
pub const MAX_BANDS: usize = 16;

/// The noise suppression modes: name and what each costs.
const NOISE_MODES: [(&str, &str); 3] = [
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

fn noise_mode(effect: &EffectConfig) -> usize {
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
        EffectKind::NoiseSuppression => NOISE_MODES[noise_mode(effect)].0.into(),
        EffectKind::Plugin => effect
            .plugin
            .as_ref()
            .map(|p| p.vendor.clone())
            .unwrap_or_default(),
    }
}

type Named = &'static [(Param, &'static str)];

/// The controls of a built-in effect: the ones that matter most first and large.
fn controls(kind: EffectKind) -> (Named, Named) {
    match kind {
        EffectKind::Gain => (&[(Param::Gain, "Gain")], &[]),
        EffectKind::NoiseSuppression => (&[(Param::Range, "Maximum reduction")], &[]),
        EffectKind::Pitch => (&[(Param::Semitones, "Pitch")], &[]),
        EffectKind::HighPass => (
            &[(Param::Frequency, "Cut below")],
            &[(Param::Q, "Resonance")],
        ),
        EffectKind::Gate => (
            &[(Param::Threshold, "Threshold")],
            &[
                (Param::Range, "Floor"),
                (Param::Attack, "Attack"),
                (Param::Hold, "Hold"),
                (Param::Release, "Release"),
            ],
        ),
        EffectKind::Compressor => (
            &[(Param::Threshold, "Threshold"), (Param::Ratio, "Ratio")],
            &[
                (Param::Knee, "Knee"),
                (Param::Attack, "Attack"),
                (Param::Release, "Release"),
                (Param::Gain, "Makeup"),
                (Param::Mix, "Mix"),
            ],
        ),
        EffectKind::Limiter => (
            &[(Param::Gain, "Loudness"), (Param::Ceiling, "Ceiling")],
            &[(Param::Release, "Release")],
        ),
        EffectKind::Equalizer | EffectKind::Plugin => (&[], &[]),
    }
}

fn band_color(index: usize) -> Hsla {
    rgba((BAND_COLORS[index % BAND_COLORS.len()] << 8) | 0xFF).into()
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
            _ => self
                .render_knobs(target, index, &effect, cx, p)
                .into_any_element(),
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

    /// An effect that is a handful of numbers: large knobs, centred, and the
    /// finer ones in a row under them.
    fn render_knobs(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let (main, fine) = controls(effect.kind);
        let compact = self.compact;
        let size = match (main.len(), fine.is_empty(), compact) {
            (1, true, false) => 260.0,
            (1, _, false) => 220.0,
            (_, _, false) => 184.0,
            (1, _, true) => 200.0,
            _ => 142.0,
        };
        let value = |param| ValueId::Effect(target.clone(), index, param);
        let mut large = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(if compact { 20.0 } else { 48.0 }));
        for (param, label) in main {
            large = large.child(self.knob(value(*param), label, size, p.accent, cx, p));
        }
        let mut small = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(if compact { 10.0 } else { 26.0 }));
        for (param, label) in fine {
            small = small.child(self.knob(value(*param), label, 68.0, p.accent, cx, p));
        }
        let extra = match effect.kind {
            EffectKind::HighPass => {
                let slopes = SLOPES.map(|slope| format!("{slope:.0} dB"));
                let active = SLOPES.iter().position(|slope| *slope == effect.slope_db);
                let owner = target.clone();
                Some(
                    self.choices("slope", &slopes, active, cx, p, move |this, choice| {
                        this.update_effect(&owner, index, |e| e.slope_db = SLOPES[choice]);
                    }),
                )
            }
            EffectKind::Pitch => {
                const STEPS: [(&str, f32); 5] = [
                    ("-2 oct", -24.0),
                    ("-1 oct", -12.0),
                    ("Normal", 0.0),
                    ("+1 oct", 12.0),
                    ("+2 oct", 24.0),
                ];
                let active = STEPS.iter().position(|(_, by)| *by == effect.semitones);
                let owner = target.clone();
                let row = self.choices(
                    "octaves",
                    &STEPS.map(|(name, _)| name),
                    active,
                    cx,
                    p,
                    move |this, choice| {
                        this.update_effect(&owner, index, |e| e.semitones = STEPS[choice].1);
                    },
                );
                Some(
                    row.flex_col().items_center().gap_2().child(
                        text(
                            "Others hear you about 10 ms later while it is on.",
                            12.5,
                            p.text_secondary,
                        )
                        .text_center(),
                    ),
                )
            }
            EffectKind::Compressor => {
                let owner = target.clone();
                let styles = STYLES.map(|(name, _)| name);
                let row = self.choices(
                    "style",
                    &styles,
                    style_of(effect),
                    cx,
                    p,
                    move |this, choice| {
                        this.update_effect(&owner, index, |e| apply_style(e, choice));
                    },
                );
                let owner = target.clone();
                Some(
                    row.gap_2()
                        .items_center()
                        .flex_wrap()
                        .justify_center()
                        .child(button("auto-makeup", p).child("Auto makeup").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.update_effect(&owner, index, |e| {
                                    e.gain_db = auto_makeup(e.threshold_db, e.ratio)
                                });
                                cx.notify();
                            }),
                        )),
                )
            }
            EffectKind::NoiseSuppression => {
                let mode = noise_mode(effect);
                let owner = target.clone();
                let modes = NOISE_MODES.map(|(name, _)| name);
                let row = self.choices("noise", &modes, Some(mode), cx, p, move |this, choice| {
                    this.update_effect(&owner, index, |e| {
                        e.inline = choice == 1;
                        e.high_quality = choice == 2;
                    });
                });
                Some(
                    row.flex_col().items_center().gap_2().child(
                        text(NOISE_MODES[mode].1, 12.5, p.text_secondary)
                            .max_w(px(420.0))
                            .text_center(),
                    ),
                )
            }
            _ => None,
        };
        let reduces = matches!(
            effect.kind,
            EffectKind::Gate | EffectKind::Compressor | EffectKind::Limiter
        ) && !matches!(target, ChainTarget::Channel(_));
        div()
            .id("effect-controls")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(if compact { 20.0 } else { 30.0 }))
                    .py_3()
                    .child(large)
                    .when(!fine.is_empty(), |el| el.child(small))
                    .children(extra),
            )
            .when(reduces, |el| {
                el.child(self.render_reduction_meter(effect.kind, p))
            })
    }

    fn render_reduction_meter(&self, kind: EffectKind, p: Palette) -> Div {
        // A gate turns down much further than a compressor or limiter.
        let full = if kind == EffectKind::Gate { 60.0 } else { 24.0 };
        let shown = if self.reduction < 0.05 {
            "0 dB".into()
        } else {
            format!("−{:.1} dB", self.reduction)
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .child(text("Turning down", 12.0, p.text_secondary))
            .child(
                div()
                    .flex_1()
                    .h(px(12.0))
                    .child(render_reduction(self.reduction / full, p)),
            )
            .child(title(shown, 12.5, p).w(px(58.0)).text_right())
    }

    // ---- Equaliser ----

    pub fn remove_band(&mut self, target: &ChainTarget, index: usize, band: usize) {
        self.update_effect(target, index, |effect| {
            if let Some(bands) = effect.bands.as_mut().filter(|bands| band < bands.len()) {
                bands.remove(band);
            }
        });
        self.selected_band = band.saturating_sub(1);
    }

    fn add_band(&mut self, target: &ChainTarget, index: usize, frequency_hz: f32, gain_db: f32) {
        let mut added = None;
        self.update_effect(target, index, |effect| {
            let bands = effect.bands.get_or_insert_default();
            if bands.len() < MAX_BANDS {
                bands.push(EqBand {
                    frequency_hz,
                    gain_db,
                    ..Default::default()
                });
                added = Some(bands.len() - 1);
            }
        });
        match added {
            Some(band) => self.selected_band = band,
            None => self.say(format!("An EQ can have up to {MAX_BANDS} bands.")),
        }
    }

    pub fn render_eq(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let compact = self.compact;
        let bands = effect.bands.clone().unwrap_or_default();
        let current = self.selected_band.min(bands.len().saturating_sub(1));
        let spectrum = match target {
            ChainTarget::Mic => self.analysis.as_ref().map(|f| f.output.clone()),
            ChainTarget::Headphones => self.hp_analysis.as_ref().map(|f| f.output.clone()),
            ChainTarget::Channel(_) => None,
        };
        let (press, wheel, remove) = (target.clone(), target.clone(), target.clone());
        let anchors = self.anchors.clone();
        let graph = div()
            .id("eq-graph")
            .flex_1()
            .min_h(px(if compact { 170.0 } else { 120.0 }))
            .rounded(px(CORNER))
            .bg(p.track_bg)
            .relative()
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let Some(bounds) = this.anchors.borrow().get("eq").copied() else {
                        return;
                    };
                    let bands = this
                        .chain(&press)
                        .effects
                        .get(index)
                        .and_then(|e| e.bands.clone())
                        .unwrap_or_default();
                    match hit_test_band(&bands, bounds, event.position) {
                        Some(band) if event.click_count >= 2 => {
                            this.update_effect(&press, index, |e| {
                                if let Some(bands) = e.bands.as_mut() {
                                    bands[band].gain_db = 0.0;
                                }
                            });
                        }
                        Some(band) => {
                            this.selected_band = band;
                            this.drag = Some(Drag::Band {
                                target: press.clone(),
                                index,
                                band,
                            });
                        }
                        None if event.click_count >= 2 => {
                            let (hz, db) = (
                                x_to_freq(event.position.x, bounds),
                                y_to_db(event.position.y, bounds),
                            );
                            this.add_band(&press, index, hz, db);
                        }
                        None => {}
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let bounds = this.anchors.borrow().get("eq").copied();
                    let bands = this
                        .chain(&remove)
                        .effects
                        .get(index)
                        .and_then(|e| e.bands.clone())
                        .unwrap_or_default();
                    if let Some(band) =
                        bounds.and_then(|b| hit_test_band(&bands, b, event.position))
                    {
                        this.remove_band(&remove, index, band);
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let q = ValueId::Band(wheel.clone(), index, this.selected_band, BandParam::Q);
                let up = dp(event.delta.pixel_delta(px(1.0)).y) > 0.0;
                let next = this.value(&q) * if up { 1.12 } else { 1.0 / 1.12 };
                this.set_value(&q, next);
                cx.notify();
            }))
            .child(render_eq_canvas(
                bands.clone(),
                current,
                spectrum,
                p,
                move |bounds| {
                    anchors.borrow_mut().insert("eq".into(), bounds);
                },
            ))
            .child(
                // The same area as the canvas uses for its levels.
                div()
                    .absolute()
                    .top(px(MARGIN))
                    .bottom(px(MARGIN))
                    .left_2()
                    .children(GRID_DB.map(|(db, label)| {
                        axis_label(label, p)
                            .top(relative(((18.0 - db) / 36.0) as f32))
                            .mt(px(-LABEL / 2.0))
                    })),
            )
            .children(GRID_HZ.map(|(hz, label)| {
                let share = (hz / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln();
                axis_label(label, p)
                    .left(relative(share as f32))
                    .ml(px(4.0))
                    .bottom(px(3.0))
            }));

        let mut chips = div().flex().flex_none().flex_wrap().items_center().gap_1();
        for (i, band) in bands.iter().enumerate() {
            let owner = target.clone();
            chips = chips.child(
                quiet(id(format!("band {i}")), p)
                    .h(px(30.0))
                    .px_2()
                    .gap_2()
                    .when(i == current, |el| el.bg(p.card_selected_bg))
                    .child(
                        div()
                            .size(px(9.0))
                            .rounded_full()
                            .bg(band_color(i))
                            .opacity(if band.enabled { 1.0 } else { 0.35 }),
                    )
                    .child(text(format_freq(band.frequency_hz), 12.0, p.text_primary))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.selected_band = i;
                        // A second click turns the band off or on.
                        if event.click_count() >= 2 {
                            this.update_effect(&owner, index, |e| {
                                if let Some(bands) = e.bands.as_mut() {
                                    bands[i].enabled = !bands[i].enabled;
                                }
                            });
                        }
                        cx.notify();
                    })),
            );
        }
        if bands.len() < MAX_BANDS {
            let owner = target.clone();
            chips = chips.child(
                quiet("add-band", p)
                    .h(px(30.0))
                    .px_2()
                    .gap_1()
                    .child(icon("icons/plus.svg", px(12.0), p.accent))
                    .child(text("Band", 12.0, p.accent))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add_band(&owner, index, 1000.0, 0.0);
                        cx.notify();
                    })),
            );
        }

        let mut view = div()
            .id("eq")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(graph)
            .child(chips);
        if let Some(band) = bands.get(current).copied() {
            let owner = target.clone();
            let active = SHAPES.iter().position(|(shape, _)| *shape == band.shape);
            let shapes = self.choices(
                "shape",
                &SHAPES.map(|(_, name)| name),
                active,
                cx,
                p,
                move |this, choice| {
                    let selected = this.selected_band;
                    this.update_effect(&owner, index, |e| {
                        if let Some(band) = e.bands.as_mut().and_then(|b| b.get_mut(selected)) {
                            band.shape = SHAPES[choice].0;
                        }
                    });
                },
            );
            let cut = matches!(band.shape, EqShape::LowCut | EqShape::HighCut);
            let flat = cut || matches!(band.shape, EqShape::Notch | EqShape::BandPass);
            let color = band_color(current);
            let value = |param| ValueId::Band(target.clone(), index, current, param);
            let size = if compact { 60.0 } else { 74.0 };
            let owner = target.clone();
            let slopes = cut.then(|| {
                let names = SLOPES.map(|slope| format!("{slope:.0}"));
                let active = SLOPES.iter().position(|slope| *slope == band.slope_db);
                self.choices("band-slope", &names, active, cx, p, move |this, choice| {
                    let selected = this.selected_band;
                    this.update_effect(&owner, index, |e| {
                        if let Some(band) = e.bands.as_mut().and_then(|b| b.get_mut(selected)) {
                            band.slope_db = SLOPES[choice];
                        }
                    });
                })
            });
            let owner = target.clone();
            let output = ValueId::Effect(target.clone(), index, Param::Output);
            let slopes = slopes.map(|choices| {
                let label = text("Slope, dB per octave", 12.0, p.text_secondary);
                // As tall as a knob, so its label is on their line.
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(label)
                    .child(
                        div()
                            .when(!compact, |el| el.h(px(size)))
                            .flex()
                            .items_center()
                            .child(choices),
                    )
            });
            // Even places over the whole width; the slope takes the gain's.
            let place = || div().flex_1().flex().justify_center();
            let (beside, below) = if compact {
                (None, slopes)
            } else {
                (slopes, None)
            };
            view = view
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().min_w_0().child(shapes))
                        .child(
                            icon_button("remove-band", "icons/trash.svg", p.text_secondary, p)
                                .flex_none()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_band(&owner, index, current);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .flex()
                        .items_start()
                        .child(place().child(self.knob(
                            value(BandParam::Frequency),
                            "Frequency",
                            size,
                            color,
                            cx,
                            p,
                        )))
                        .when(!flat, |el| {
                            el.child(place().child(self.knob(
                                value(BandParam::Gain),
                                "Gain",
                                size,
                                color,
                                cx,
                                p,
                            )))
                        })
                        .children(beside.map(|slopes| place().child(slopes)))
                        .child(place().child(self.knob(
                            value(BandParam::Q),
                            "Width (Q)",
                            size,
                            color,
                            cx,
                            p,
                        )))
                        .child(place().child(self.knob(output, "EQ level", size, p.accent, cx, p))),
                )
                .children(below.map(|slopes| slopes.flex_none()));
        }
        view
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

fn axis_label(label: &'static str, p: Palette) -> Div {
    text(label, 10.0, p.text_tertiary)
        .absolute()
        .h(px(LABEL))
        .line_height(px(LABEL))
        .whitespace_nowrap()
}
