//! The pages of the built-in effects: a display that shows what the effect
//! does and is dragged to set it, keys for its kinds, and flat dials for the
//! rest. [`crate::scenes`] draws the pictures; the EQ and Tune have editors
//! of their own.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Div, Hsla, MouseButton, MouseDownEvent, Pixels, Point, ScrollEvent, div,
    prelude::*, relative,
};

use crate::app::{ChainTarget, Drag, EditTarget, YapApp};
use crate::chain_types::{
    Character, DelayConfig, EffectConfig, EffectKind, Note, ReverbStyle, SaturationStyle,
};
use crate::effects::{NOISE_MODES, NOTES, REVERBS, SATURATIONS, effect_name, noise_mode};
use crate::eq_canvas::{GRID_HZ, tilted};
use crate::eq_editor::{SLOPES, across};
use crate::presets::{
    DELAYS, STYLES, apply_style, auto_makeup, delay_style, set_delay_style, style_of,
};
use crate::scale::{dp, px};
use crate::scenes::{
    APART, COMPRESSOR_DEPTH, ECHOES, GATE_DEPTH, LATER, LIMITER, SILENT, Scene, TICK, blend,
    echo_label, echo_place, echo_width, note_seconds, render_scene, spacing_over_height,
    take_height,
};
use crate::theme::Palette;
use crate::ui::{hover_button, id, quiet, text};
use crate::values::{Param, ValueId, effect_field, effect_spec};

/// How a compressor behaves, and what that means.
const CHARACTERS: [(Character, &str, &str); 4] = [
    (
        Character::Clean,
        "Clean",
        "Does just what its settings say.",
    ),
    (
        Character::Smooth,
        "Smooth",
        "Follows loudness and lets go slowly.",
    ),
    (
        Character::Punchy,
        "Punchy",
        "Grabs peaks at once, with a little grit.",
    ),
    (Character::Glue, "Glue", "Holds on through a phrase."),
];

/// How far the pitch keys move it.
const OCTAVES: [(&str, f32); 5] = [
    ("-2 oct", -24.0),
    ("-1 oct", -12.0),
    ("normal", 0.0),
    ("+1 oct", 12.0),
    ("+2 oct", 24.0),
];

/// How many columns of the past are kept: more than the widest display shows.
const KEPT: usize = 700;
/// How often a number that follows the sound changes, to stay readable.
const NUMBERS: Duration = Duration::from_millis(120);

/// What the display of the selected effect remembers.
#[derive(Default)]
pub struct ScreenState {
    shown: Option<(ChainTarget, usize)>,
    /// Level and reduction in dB, the latest first, one per [`TICK`].
    past: VecDeque<[f32; 2]>,
    tick: u64,
    /// The loudest since the last column, and how long ago that was.
    now: [f32; 2],
    since: f32,
    /// The reduction as a number, and when it was read.
    turned: f32,
    read: Option<Instant>,
    /// The pointer is on the picture.
    pointed: bool,
    /// When the tempo was tapped.
    taps: Vec<Instant>,
}

impl ScreenState {
    /// Takes in what one frame measured. True while there is something to
    /// see move.
    pub fn step(&mut self, target: &ChainTarget, index: usize, heard: [f32; 2], dt: f32) -> bool {
        let same = |shown: &(ChainTarget, usize)| shown.0 == *target && shown.1 == index;
        if !self.shown.as_ref().is_some_and(same) {
            *self = Self {
                shown: Some((target.clone(), index)),
                now: [SILENT, 0.0],
                ..Self::default()
            };
        }
        self.now = [self.now[0].max(heard[0]), self.now[1].max(heard[1])];
        self.since += dt;
        while self.since >= TICK {
            self.since -= TICK;
            self.past.push_front(self.now);
            self.past.truncate(KEPT);
            self.tick += u64::from(self.now[0] > -90.0);
            if self.since < TICK {
                self.now = heard;
            }
        }
        if self.read.is_none_or(|read| read.elapsed() >= NUMBERS) {
            self.read = Some(Instant::now());
            self.turned = self.past.iter().take(4).fold(0.0, |most, p| p[1].max(most));
        }
        self.past.iter().any(|past| past[0] > -90.0)
    }
}

/// One way a picture is dragged: what that sets, where it is from 0 to 1, and
/// how far a pixel moves it.
#[derive(Debug, Clone, PartialEq)]
struct Axis {
    sets: Sets,
    at: f32,
    per: f32,
}

#[derive(Debug, Clone, PartialEq)]
enum Sets {
    Value(ValueId),
    /// The time of a delay, which keeps to its notes when it has a tempo.
    Echo(ChainTarget, usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScreenDrag {
    last: Point<Pixels>,
    x: Option<Axis>,
    y: Option<Axis>,
}

type Named = &'static [(Param, &'static str)];

/// The page of an effect: the values in its display, the dials under it, and
/// what a drag on the picture does.
struct Page {
    values: Named,
    dials: Named,
    hint: &'static str,
}

fn page(effect: &EffectConfig) -> Page {
    let (values, dials, hint): (Named, Named, _) = match effect.kind {
        EffectKind::Gain => (&[(Param::Gain, "gain")], &[], "drag to turn up or down"),
        EffectKind::HighPass => (
            &[(Param::Frequency, "cut below"), (Param::Q, "resonance")],
            &[],
            "drag across for the frequency, up for resonance",
        ),
        EffectKind::NoiseSuppression => (
            &[(Param::Range, "takes away up to")],
            &[],
            "drag up to take more away",
        ),
        EffectKind::Gate => (
            &[(Param::Threshold, "opens at")],
            &[
                (Param::Range, "floor"),
                (Param::Attack, "attack"),
                (Param::Hold, "hold"),
                (Param::Release, "release"),
            ],
            "drag the line to where your voice starts",
        ),
        EffectKind::Compressor => (
            &[(Param::Threshold, "threshold"), (Param::Ratio, "ratio")],
            &[
                (Param::Knee, "knee"),
                (Param::Attack, "attack"),
                (Param::Release, "release"),
                (Param::Gain, "makeup"),
                (Param::Mix, "mix"),
            ],
            "drag up for the threshold, across for the ratio",
        ),
        EffectKind::Limiter => (
            &[(Param::Gain, "loudness"), (Param::Ceiling, "ceiling")],
            &[(Param::Release, "release")],
            "drag up for the ceiling, across for loudness",
        ),
        EffectKind::Pitch => (
            &[(Param::Semitones, "pitch")],
            &[],
            "drag to go up or down the steps",
        ),
        EffectKind::Reverb => (
            &[(Param::Decay, "length"), (Param::Size, "size")],
            &[
                (Param::Mix, "amount"),
                (Param::PreDelay, "starts after"),
                (Param::LowCut, "cut below"),
                (Param::HighCut, "cut above"),
                (Param::Duck, "ducking"),
            ],
            "drag across for the length, up for the size",
        ),
        EffectKind::Delay => {
            const DIALS: Named = &[
                (Param::Mix, "amount"),
                (Param::LowCut, "cut below"),
                (Param::HighCut, "cut above"),
                (Param::Drive, "grit"),
                (Param::Duck, "ducking"),
            ];
            let free: Named = &[(Param::Time, "time"), (Param::Feedback, "repeats")];
            let kept: Named = &[(Param::Bpm, "tempo"), (Param::Feedback, "repeats")];
            if effect.delay.unwrap_or_default().note == Note::Free {
                (free, DIALS, "drag across for the time, up for repeats")
            } else {
                (kept, DIALS, "drag across for the note, up for repeats")
            }
        }
        EffectKind::Doubler => (
            &[(Param::Width, "width"), (Param::Spacing, "spacing")],
            &[
                (Param::Mix, "amount"),
                (Param::Cents, "detune"),
                (Param::LowCut, "cut below"),
            ],
            "drag outward for width, up for spacing",
        ),
        EffectKind::Saturation => {
            let values: Named = &[(Param::Drive, "drive"), (Param::Mix, "amount")];
            let dials: Named = &[(Param::Gain, "output")];
            let air: Named = &[(Param::Focus, "highs from"), (Param::Gain, "output")];
            let excites = effect.saturation.unwrap_or_default().style == SaturationStyle::Exciter;
            let dials = if excites { air } else { dials };
            (values, dials, "drag up for drive, across for the amount")
        }
        EffectKind::Equalizer | EffectKind::Plugin | EffectKind::Tune => (&[], &[], ""),
    };
    Page {
        values,
        dials,
        hint,
    }
}

/// The colors of an effect's display.
fn colors(effect: &EffectConfig, p: Palette) -> (Hsla, Hsla) {
    let [red, orange, yellow, green, blue, purple, pink, teal] =
        std::array::from_fn(|index| p.band(index));
    match effect.kind {
        EffectKind::HighPass => (teal, blue),
        EffectKind::NoiseSuppression => (blue, teal),
        EffectKind::Gate => (green, teal),
        EffectKind::Compressor => (yellow, orange),
        EffectKind::Limiter => (red, orange),
        EffectKind::Pitch => (orange, yellow),
        EffectKind::Reverb => (purple, blue),
        EffectKind::Delay => (blue, teal),
        EffectKind::Doubler => (pink, teal),
        // It gets hotter.
        EffectKind::Saturation => {
            let drive = effect.saturation.unwrap_or_default().drive_db / 36.0;
            let warm = blend(yellow, orange, drive * 2.0);
            (blend(warm, red, drive * 2.0 - 1.0), orange)
        }
        _ => (p.accent, p.amber),
    }
}

fn echo_seconds(delay: &DelayConfig) -> f32 {
    note_seconds(delay.note, delay.bpm).unwrap_or(delay.time_ms / 1000.0)
}

/// The note whose echo is nearest to a place in the display.
fn nearest_note(place: f32, bpm: f32) -> Note {
    let away = |note: Note| {
        let seconds = note_seconds(note, bpm).unwrap_or(ECHOES);
        (echo_place(seconds) - place).abs()
    };
    NOTES
        .iter()
        .map(|(note, _)| *note)
        .filter(|note| *note != Note::Free)
        .min_by(|a, b| away(*a).total_cmp(&away(*b)))
        .unwrap_or(Note::Quarter)
}

/// The tempo of a few taps in a row, once there are two.
fn tempo(taps: &[Instant]) -> Option<f32> {
    let (first, last) = (taps.first()?, taps.last()?);
    let beats = taps.len().checked_sub(1).filter(|beats| *beats > 0)?;
    let seconds = last.duration_since(*first).as_secs_f32() / beats as f32;
    (seconds > 0.0).then(|| (60.0 / seconds).clamp(40.0, 240.0).round())
}

/// A few words in a picture, centred on a place given as shares of it.
fn label(words: impl Into<String>, x: f32, y: f32, color: Hsla) -> Div {
    text(words.into(), 10.5, color)
        .absolute()
        .left(relative(x))
        .top(relative(y))
        .ml(px(-50.0))
        .w(px(100.0))
        .h(px(14.0))
        .line_height(px(14.0))
        .text_center()
        .whitespace_nowrap()
}

fn row() -> Div {
    div().flex_none().w_full().flex().gap(px(4.0))
}

/// A flat key that shares its row evenly with its neighbours.
fn key(name: String, words: String, on: bool, color: Hsla, p: Palette) -> gpui::Stateful<Div> {
    let (rest, hover, ink) = if on {
        (color, color.opacity(0.88), p.ink_on(color))
    } else {
        (p.button_bg, p.button_hover_bg, p.text_secondary)
    };
    hover_button(id(name), hover)
        .bg(rest)
        .flex_1()
        .min_w_0()
        .h(px(38.0))
        .child(text(words, 12.0, ink).whitespace_nowrap())
}

impl YapApp {
    pub fn render_screen(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let page = page(effect);
        let (color, second) = colors(effect, p);
        let value = |param| ValueId::Effect(target.clone(), index, param);

        let mut head = div().flex_none().flex().justify_center().pt(px(12.0));
        for (param, name) in page.values {
            head = head.child(self.render_figure(value(*param), name, cx, p));
        }
        let measured = !matches!(target, ChainTarget::Channel(_));
        if measured
            && matches!(
                effect.kind,
                EffectKind::Gate | EffectKind::Compressor | EffectKind::Limiter
            )
        {
            head = head.child(self.render_turned(effect.kind, color, p));
        }

        let picture = self.render_picture(target, index, effect, (color, second), cx, p);
        let words = if self.screen.pointed {
            page.hint.to_owned()
        } else {
            self.screen_words(effect)
        };
        let display = div()
            .flex_1()
            .min_h(px(if self.compact { 270.0 } else { 250.0 }))
            .rounded(px(14.0))
            .bg(p.screen_bg)
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(head)
            .child(picture)
            .child(
                text(words, 11.0, p.text_tertiary)
                    .flex_none()
                    .h(px(26.0))
                    .line_height(px(16.0))
                    .px_3()
                    .text_center()
                    .truncate(),
            );

        let keys = self.render_screen_keys(target, index, effect, color, cx, p);
        let size = if self.compact { 48.0 } else { 58.0 };
        let mut dials = div().flex_none().flex().justify_center().pt(px(4.0));
        for (param, name) in page.dials {
            let dial = self.encoder(value(*param), name, color, size, true, cx, p);
            dials = dials.child(div().flex_1().max_w(px(120.0)).min_w_0().child(dial));
        }
        div()
            .id("screen-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(display)
            .children(keys)
            .when(!page.dials.is_empty(), |el| el.child(dials))
            .into_any_element()
    }

    /// A value in the display, large: drag or scroll to turn it, click to
    /// type another.
    fn render_figure(
        &self,
        value: ValueId,
        name: &'static str,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<Div> {
        let mut shown = self.value_text(&value).replace('-', "−");
        // What is taken away is not below zero.
        if matches!(value, ValueId::Effect(_, _, Param::Range)) {
            shown = shown.replace('−', "");
        }
        let (number, unit) = match shown.split_once(' ') {
            Some((number, unit)) => (number.to_owned(), unit.to_owned()),
            None => (shown, String::new()),
        };
        let large = if self.compact { 28.0 } else { 34.0 };
        let typing = self.typing(&EditTarget::Value(value.clone()));
        let (pressed, wheel) = (value.clone(), value.clone());
        div()
            .id(id(format!("figure {value:?}")))
            .min_w(px(if self.compact { 104.0 } else { 132.0 }))
            .px_2()
            .rounded(px(10.0))
            .cursor_ns_resize()
            .hover(move |s| s.bg(p.quiet_hover_bg))
            .flex()
            .flex_col()
            .items_center()
            .child(match typing {
                Some(line) => Self::typed_line(line, large - 4.0, p).h(px(large + 6.0)),
                None => div()
                    .h(px(large + 6.0))
                    .flex()
                    .items_baseline()
                    .gap(px(4.0))
                    .whitespace_nowrap()
                    .child(text(number, large, p.text_primary).line_height(px(large + 6.0)))
                    .child(text(unit, 12.0, p.text_secondary)),
            })
            .child(text(name, 11.0, p.text_tertiary).line_height(px(16.0)))
            .on_mouse_down(MouseButton::Right, Self::resetting(&value, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    crate::theme::take_keyboard(window);
                    cx.stop_propagation();
                    this.edit = None;
                    this.drag = Some(Drag::Knob {
                        norm: this.spec(&pressed).norm(this.value(&pressed)),
                        id: pressed.clone(),
                        y: dp(event.position.y),
                        moved: false,
                        center: true,
                    });
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                this.on_value_wheel(&wheel, event);
                cx.notify();
            }))
    }

    /// How much an effect turns the sound down at the moment.
    fn render_turned(&self, kind: EffectKind, color: Hsla, p: Palette) -> Div {
        let turned = self.screen.turned;
        let large = if self.compact { 28.0 } else { 34.0 };
        let closed = kind == EffectKind::Gate && turned > 6.0;
        let (number, unit) = match kind {
            EffectKind::Gate if closed => ("closed".to_owned(), ""),
            EffectKind::Gate => ("open".to_owned(), ""),
            _ if turned < 0.05 => ("0".to_owned(), "dB"),
            _ => (format!("−{turned:.1}"), "dB"),
        };
        let quiet = self.screen.past.front().is_none_or(|p| p[0] <= -90.0);
        let ink = match kind {
            _ if quiet => p.text_tertiary,
            EffectKind::Gate if closed => p.text_secondary,
            EffectKind::Gate => color,
            _ if turned >= 0.05 => color,
            _ => p.text_secondary,
        };
        div()
            .min_w(px(if self.compact { 104.0 } else { 132.0 }))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .h(px(large + 6.0))
                    .flex()
                    .items_baseline()
                    .gap(px(4.0))
                    .whitespace_nowrap()
                    .child(text(number, large, ink).line_height(px(large + 6.0)))
                    .child(text(unit, 12.0, p.text_secondary)),
            )
            .child(
                text(
                    if kind == EffectKind::Gate {
                        "right now"
                    } else {
                        "turning down"
                    },
                    11.0,
                    p.text_tertiary,
                )
                .line_height(px(16.0)),
            )
    }

    /// What the chosen kind means, under the picture.
    fn screen_words(&self, effect: &EffectConfig) -> String {
        match effect.kind {
            EffectKind::NoiseSuppression => NOISE_MODES[noise_mode(effect)].1.into(),
            EffectKind::Pitch => "Others hear you about 10 ms later while it is on.".into(),
            EffectKind::Compressor => CHARACTERS
                .iter()
                .find(|c| c.0 == effect.character)
                .map_or("", |c| c.2)
                .into(),
            EffectKind::Reverb => {
                let style = effect.reverb.unwrap_or_default().style;
                let reverb = REVERBS.iter().find(|r| r.0 == style);
                reverb.map_or("", |r| r.2).into()
            }
            EffectKind::Delay => {
                let delay = effect.delay.unwrap_or_default();
                let ms = echo_seconds(&delay) * 1000.0;
                match (delay.throw, delay.note) {
                    (true, _) => "Silent until you throw a word into it.".into(),
                    (_, Note::Free) => String::new(),
                    _ => format!("an echo every {ms:.0} ms"),
                }
            }
            EffectKind::Doubler => "Keep the amount under half to stay up front.".into(),
            EffectKind::Saturation => {
                let style = effect.saturation.unwrap_or_default().style;
                let saturation = SATURATIONS.iter().find(|s| s.0 == style);
                saturation.map_or("", |s| s.2).into()
            }
            _ => String::new(),
        }
    }

    // ---- The picture ----

    fn render_picture(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        (color, second): (Hsla, Hsla),
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<Div> {
        let labels = self.picture_labels(effect, (color, second), p);
        let scene = self.scene(target, index, effect, color, second);
        let (press, reset, wheel) = (target.clone(), target.clone(), target.clone());
        div()
            .id("screen-picture")
            .flex_1()
            .min_h_0()
            .mx(px(14.0))
            // Room for the scale under it.
            .when(
                matches!(effect.kind, EffectKind::HighPass | EffectKind::Delay),
                |el| el.mb(px(12.0)),
            )
            .relative()
            .cursor_pointer()
            .child(self.track("screen"))
            .child(render_scene(scene, p))
            .children(labels)
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                this.screen.pointed = *inside;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    crate::theme::take_keyboard(window);
                    cx.stop_propagation();
                    this.edit = None;
                    if event.click_count >= 2 {
                        this.reset_screen(&press, index);
                    } else {
                        this.press_screen(&press, index, event.position);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.reset_screen(&reset, index);
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let effect = this.chain(&wheel).effects.get(index);
                if let Some((param, _)) = effect.and_then(|e| page(e).values.first()) {
                    let value = ValueId::Effect(wheel.clone(), index, *param);
                    this.on_value_wheel(&value, event);
                    cx.notify();
                }
            }))
    }

    /// What the display shows, with everything on its way to its place.
    fn scene(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        color: Hsla,
        second: Hsla,
    ) -> Scene {
        let name = format!("screen {target:?} {index} {:?}", effect.kind);
        let mut shown = effect.clone();
        let page = page(effect);
        for (param, _) in page.values.iter().chain(page.dials) {
            let spec = effect_spec(effect.kind, *param);
            let field = effect_field(&mut shown, *param);
            let at = self.glide(&format!("{name} {param:?}"), spec.norm(*field));
            *field = spec.value(at);
        }
        let echo_s = effect.delay.as_ref().map_or(0.0, |delay| {
            let place = echo_place(echo_seconds(delay));
            self.glide(&format!("{name} echo"), place).powi(2) * ECHOES
        });
        let style = effect.reverb.unwrap_or_default().style;
        let mut room = [ReverbStyle::Plate, ReverbStyle::Hall, ReverbStyle::Room].map(|kind| {
            let on = f32::from(u8::from(kind == style));
            self.glide(&format!("{name} {kind:?}"), on)
        });
        let whole = room.iter().sum::<f32>().max(0.01);
        room.iter_mut().for_each(|share| *share /= whole);
        // Only what comes into a chain is measured at every frequency.
        let frame = match target {
            ChainTarget::Mic => self.analysis.as_ref(),
            ChainTarget::Headphones => self.hp_analysis.as_ref(),
            ChainTarget::Channel(_) => None,
        };
        let spectrum = frame
            .filter(|_| effect.kind == EffectKind::HighPass)
            .map(|frame| tilted(&frame.input, 4.5));
        Scene {
            effect: shown,
            echo_s,
            room,
            past: self.screen.past.iter().copied().collect(),
            tick: self.screen.tick,
            spectrum,
            color,
            second,
        }
    }

    /// The words in a picture.
    fn picture_labels(
        &self,
        effect: &EffectConfig,
        (color, second): (Hsla, Hsla),
        p: Palette,
    ) -> Vec<Div> {
        let ink = p.text_tertiary;
        let (width, height) = self.picture_size();
        match effect.kind {
            EffectKind::HighPass => GRID_HZ
                .iter()
                .filter(|(hz, _)| ![200.0, 2000.0].contains(hz) || !self.compact)
                .map(|(hz, name)| label(*name, across(*hz as f32), 1.0, ink).mt(px(3.0)))
                .collect(),
            EffectKind::Gain => vec![
                label("0 dB", 60.0 / 84.0, 0.0, ink)
                    .ml(px(-104.0))
                    .text_right(),
            ],
            EffectKind::Pitch => [(-24, "2 octaves down"), (24, "2 octaves up")]
                .map(|(step, name)| {
                    let x = 0.5 + step as f32 / 49.0;
                    let left = step < 0;
                    label(name, x, if left { 0.5 } else { 0.5 }, ink)
                        .mt(px(if left { -20.0 } else { 8.0 }))
                        .when(left, |el| el.ml(px(0.0)).text_left())
                        .when(!left, |el| el.ml(px(-96.0)).text_right())
                })
                .into(),
            EffectKind::Limiter => {
                vec![
                    label("0 dB", 1.0, LIMITER.0 / LIMITER.1, ink)
                        .ml(px(-100.0))
                        .mt(px(-16.0))
                        .text_right(),
                ]
            }
            EffectKind::Delay => {
                let crossed = effect.delay.unwrap_or_default().ping_pong;
                let sides = crossed.then(|| {
                    [("left", 0.0, color), ("right", 1.0, second)].map(|(name, y, color)| {
                        label(name, 1.0, y, color)
                            .ml(px(-100.0))
                            .mt(px(-14.0 * y))
                            .text_right()
                    })
                });
                let times = [(0.1, "100 ms"), (0.5, "500 ms"), (1.0, "1 s"), (2.0, "2 s")];
                times
                    .iter()
                    .map(|(at, name)| label(*name, echo_label(*at, width), 1.0, ink).mt(px(3.0)))
                    .filter(|_| !crossed)
                    .chain(sides.into_iter().flatten())
                    .collect()
            }
            EffectKind::Doubler => {
                let doubler = effect.doubler.unwrap_or_default();
                let take = |side: f32, late: f32, color: Hsla| {
                    let ms = doubler.spacing_ms * late;
                    let sign = if side < 0.0 { "+" } else { "−" };
                    let words = format!("{sign}{:.0} ct · {ms:.0} ms", doubler.cents);
                    let away = doubler.width / 100.0 * APART;
                    // Close together, one label is above and the other below.
                    let down: f32 = if away < 0.13 && side < 0.0 {
                        40.0
                    } else {
                        -56.0
                    };
                    label(words, 0.5 + side * away, take_height(ms), color)
                        .mt(px(down.max(-take_height(ms) * height)))
                };
                vec![
                    take(-1.0, 1.0, color),
                    take(1.0, LATER, second),
                    label("you", 0.5, take_height(0.0), p.text_secondary).mt(px(38.0)),
                ]
            }
            EffectKind::Saturation => vec![
                label("harmonics", 1.0, 0.62, ink)
                    .ml(px(-100.0))
                    .text_right(),
            ],
            _ => Vec::new(),
        }
    }

    /// How large the picture is; its last frame knows.
    fn picture_size(&self) -> (f32, f32) {
        let anchors = self.anchors.borrow();
        let size = anchors.get("screen").map(|b| b.size);
        size.map_or((400.0, 220.0), |s| (dp(s.width), dp(s.height)))
    }

    // ---- Dragging it ----

    /// What a drag that starts here sets, across and up.
    fn screen_axes(
        &self,
        target: &ChainTarget,
        index: usize,
        from: Point<Pixels>,
    ) -> (Option<Axis>, Option<Axis>) {
        let Some(effect) = self.chain(target).effects.get(index) else {
            return (None, None);
        };
        let (w, h) = self.picture_size();
        let (w, h) = (w.max(50.0), h.max(50.0));
        let axis = |param, per: f32| {
            let value = ValueId::Effect(target.clone(), index, param);
            let at = self.spec(&value).norm(self.value(&value));
            let sets = Sets::Value(value);
            Some(Axis { sets, at, per })
        };
        let left = self
            .anchors
            .borrow()
            .get("screen")
            .is_some_and(|b| from.x < b.center().x);
        // Where a picture has a scale, the mark stays under the pointer.
        match effect.kind {
            EffectKind::Gain => (axis(Param::Gain, 1.0 / w), axis(Param::Gain, 1.0 / h)),
            EffectKind::HighPass => (axis(Param::Frequency, 1.0 / w), axis(Param::Q, 1.0 / h)),
            // More taken away is further right.
            EffectKind::NoiseSuppression => {
                (axis(Param::Range, 1.0 / w), axis(Param::Range, 1.0 / h))
            }
            EffectKind::Gate => (None, axis(Param::Threshold, GATE_DEPTH / 100.0 / h)),
            EffectKind::Compressor => (
                axis(Param::Ratio, 1.0 / w),
                axis(Param::Threshold, COMPRESSOR_DEPTH / 60.0 / h),
            ),
            EffectKind::Limiter => (
                axis(Param::Gain, 1.0 / w),
                axis(Param::Ceiling, LIMITER.1 / 24.0 / h),
            ),
            EffectKind::Pitch => (
                axis(Param::Semitones, 49.0 / 48.0 / w),
                axis(Param::Semitones, 1.0 / h),
            ),
            EffectKind::Reverb => (axis(Param::Decay, 1.0 / w), axis(Param::Size, 1.0 / h)),
            EffectKind::Delay => {
                let echo = Axis {
                    sets: Sets::Echo(target.clone(), index),
                    at: echo_place(echo_seconds(&effect.delay.unwrap_or_default())),
                    per: 1.0 / echo_width(w),
                };
                (Some(echo), axis(Param::Feedback, 1.0 / h))
            }
            EffectKind::Doubler => (
                axis(Param::Width, if left { -1.0 } else { 1.0 } / (APART * w)),
                axis(Param::Spacing, spacing_over_height() / 31.0 / h),
            ),
            EffectKind::Saturation => (axis(Param::Mix, 1.0 / w), axis(Param::Drive, 1.0 / h)),
            EffectKind::Equalizer | EffectKind::Tune | EffectKind::Plugin => (None, None),
        }
    }

    fn press_screen(&mut self, target: &ChainTarget, index: usize, at: Point<Pixels>) {
        let (x, y) = self.screen_axes(target, index, at);
        self.drag = Some(Drag::Screen(ScreenDrag { last: at, x, y }));
    }

    pub fn drag_screen(&mut self, drag: &mut ScreenDrag, position: Point<Pixels>, fine: bool) {
        let (across, up) = (dp(position.x - drag.last.x), dp(drag.last.y - position.y));
        drag.last = position;
        let share = if fine { 0.15 } else { 1.0 };
        // Both ways can set the same value, and then each goes on from where
        // the other left it.
        let same = matches!((&drag.x, &drag.y), (Some(x), Some(y)) if x.sets == y.sets);
        for (axis, by) in [(&mut drag.x, across), (&mut drag.y, up)] {
            let Some(axis) = axis.as_mut().filter(|_| by != 0.0) else {
                continue;
            };
            axis.at = (axis.at + by * axis.per * share).clamp(0.0, 1.0);
            self.set_axis(axis);
        }
        if same {
            let moved = if across != 0.0 { &drag.x } else { &drag.y };
            let at = moved.as_ref().map_or(0.0, |axis| axis.at);
            for axis in [&mut drag.x, &mut drag.y].into_iter().flatten() {
                axis.at = at;
            }
        }
    }

    fn set_axis(&mut self, axis: &Axis) {
        match &axis.sets {
            Sets::Value(value) => {
                let to = self.spec(value).value(axis.at);
                self.set_value(value, to);
            }
            Sets::Echo(target, index) => {
                let effect = self.chain(target).effects.get(*index);
                let delay = effect.and_then(|e| e.delay).unwrap_or_default();
                if delay.note == Note::Free {
                    let value = ValueId::Effect(target.clone(), *index, Param::Time);
                    self.set_value(&value, axis.at.powi(2) * ECHOES * 1000.0);
                    return;
                }
                let note = nearest_note(axis.at, delay.bpm);
                if note != delay.note {
                    self.update_effect(target, *index, |e| {
                        e.delay.get_or_insert_default().note = note;
                    });
                }
            }
        }
    }

    /// Back to the usual settings of what the picture sets.
    fn reset_screen(&mut self, target: &ChainTarget, index: usize) {
        let from = Point::default();
        let (x, y) = self.screen_axes(target, index, from);
        for axis in [x, y].into_iter().flatten() {
            match axis.sets {
                Sets::Value(value) => self.reset_value(&value),
                Sets::Echo(target, index) => {
                    self.reset_value(&ValueId::Effect(target, index, Param::Time));
                }
            }
        }
    }

    // ---- The keys ----

    /// A row of keys that fills the width, one of them on.
    #[allow(clippy::too_many_arguments)]
    pub fn screen_keys(
        &self,
        name: &str,
        labels: &[&str],
        active: Option<usize>,
        color: Hsla,
        cx: &mut Context<Self>,
        p: Palette,
        choose: impl Fn(&mut Self, usize) + Clone + 'static,
    ) -> Div {
        let mut keys = row();
        for (index, words) in labels.iter().enumerate() {
            let choose = choose.clone();
            let on = active == Some(index);
            // The T of a triplet stays large.
            let words = if words.contains('/') {
                (*words).to_owned()
            } else {
                words.to_lowercase()
            };
            keys = keys.child(
                key(format!("{name} {index}"), words, on, color, p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        choose(this, index);
                        cx.notify();
                    },
                )),
            );
        }
        keys
    }

    /// The rows of keys under an effect's display.
    fn render_screen_keys(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        color: Hsla,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Vec<Div> {
        let owner = target.clone();
        // Changes this effect to the chosen one of some kinds.
        macro_rules! keys {
            ($name:literal, $labels:expr, $active:expr, |$effect:ident, $choice:ident| $change:expr) => {{
                let owner = owner.clone();
                self.screen_keys(
                    $name,
                    $labels,
                    $active,
                    color,
                    cx,
                    p,
                    move |this, $choice| {
                        this.update_effect(&owner, index, |$effect| $change);
                    },
                )
            }};
        }
        let mut rows = match effect.kind {
            EffectKind::HighPass => {
                let names = SLOPES.map(|slope| format!("{slope:.0}"));
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let active = SLOPES.iter().position(|slope| *slope == effect.slope_db);
                let caption = text("slope, dB per octave", 11.0, p.text_secondary).text_center();
                vec![
                    keys!("slope", &names, active, |e, choice| e.slope_db =
                        SLOPES[choice]),
                    caption,
                ]
            }
            EffectKind::Pitch => {
                let active = OCTAVES.iter().position(|(_, by)| *by == effect.semitones);
                vec![keys!(
                    "octaves",
                    &OCTAVES.map(|o| o.0),
                    active,
                    |e, choice| { e.semitones = OCTAVES[choice].1 }
                )]
            }
            EffectKind::NoiseSuppression => {
                let active = Some(noise_mode(effect));
                vec![keys!(
                    "noise",
                    &NOISE_MODES.map(|m| m.0),
                    active,
                    |e, choice| {
                        e.inline = choice == 1;
                        e.high_quality = choice == 2;
                    }
                )]
            }
            EffectKind::Compressor => {
                let active = CHARACTERS.iter().position(|c| c.0 == effect.character);
                vec![
                    keys!(
                        "character",
                        &CHARACTERS.map(|c| c.1),
                        active,
                        |e, choice| { e.character = CHARACTERS[choice].0 }
                    ),
                    keys!(
                        "style",
                        &STYLES.map(|s| s.0),
                        style_of(effect),
                        |e, choice| { apply_style(e, choice) }
                    ),
                ]
            }
            EffectKind::Reverb => {
                let style = effect.reverb.unwrap_or_default().style;
                let active = REVERBS.iter().position(|r| r.0 == style);
                vec![keys!(
                    "reverb",
                    &REVERBS.map(|r| r.1),
                    active,
                    |e, choice| { e.reverb.get_or_insert_default().style = REVERBS[choice].0 }
                )]
            }
            EffectKind::Saturation => {
                let style = effect.saturation.unwrap_or_default().style;
                let active = SATURATIONS.iter().position(|s| s.0 == style);
                vec![keys!(
                    "saturation",
                    &SATURATIONS.map(|s| s.1),
                    active,
                    |e, choice| {
                        e.saturation.get_or_insert_default().style = SATURATIONS[choice].0
                    }
                )]
            }
            EffectKind::Delay => {
                let delay = effect.delay.unwrap_or_default();
                let note = NOTES.iter().position(|(note, _)| *note == delay.note);
                vec![
                    keys!("delay", &DELAYS, Some(delay_style(&delay)), |e, choice| {
                        set_delay_style(e.delay.get_or_insert_default(), choice)
                    }),
                    keys!("note", &NOTES.map(|n| n.1), note, |e, choice| {
                        e.delay.get_or_insert_default().note = NOTES[choice].0
                    }),
                    self.render_throw(target, index, delay, color, cx, p),
                ]
            }
            _ => Vec::new(),
        };
        if effect.kind == EffectKind::Compressor {
            let owner = target.clone();
            let makeup = quiet("auto-makeup", p)
                .h(px(26.0))
                .px_3()
                .child(text("set makeup for me", 11.5, p.text_secondary))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update_effect(&owner, index, |e| {
                        e.gain_db = auto_makeup(e.threshold_db, e.ratio);
                    });
                    cx.notify();
                }));
            rows.push(div().flex_none().flex().justify_center().child(makeup));
        }
        // A reverb, delay or doubler right after another one can leave it out.
        let before = self.chain(target).effects.get(..index).unwrap_or_default();
        let before = before.iter().rev().find(|e| e.enabled);
        if let Some(before) = before.filter(|b| effect.kind.is_space() && b.kind.is_space()) {
            let with = format!("hears {} too", effect_name(before));
            let labels = [with.as_str(), "hears voice only"];
            let active = Some(usize::from(effect.parallel));
            rows.push(keys!("hears", &labels, active, |e, choice| {
                e.parallel = choice == 1
            }));
        }
        rows
    }

    /// What a delay echoes, and the key that throws a word into it.
    fn render_throw(
        &mut self,
        target: &ChainTarget,
        index: usize,
        delay: DelayConfig,
        color: Hsla,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let kinds = [(false, "echo all"), (true, "throws only")].map(|(throws, words)| {
            let owner = target.clone();
            let on = delay.throw == throws;
            key(format!("throw {throws}"), words.into(), on, color, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.update_effect(&owner, index, |e| {
                        let delay = e.delay.get_or_insert_default();
                        delay.throw = throws;
                        delay.throwing = false;
                    });
                    cx.notify();
                },
            ))
        });
        let hold = |on: bool| {
            let owner = target.clone();
            move |this: &mut Self, cx: &mut Context<Self>| {
                let effect = this.chain(&owner).effects.get(index);
                let throwing = effect.and_then(|e| e.delay).is_some_and(|d| d.throwing);
                if throwing != on {
                    this.update_effect(&owner, index, |e| {
                        e.delay.get_or_insert_default().throwing = on;
                    });
                    cx.notify();
                }
            }
        };
        let throw = delay.throw.then(|| {
            let (down, up, out) = (hold(true), hold(false), hold(false));
            let (fill, ink) = if delay.throwing {
                (color, p.ink_on(color))
            } else {
                (color.opacity(0.35), p.text_primary)
            };
            hover_button(
                "throw-now",
                color.opacity(if delay.throwing { 1.0 } else { 0.45 }),
            )
            .bg(fill)
            .flex_1()
            .min_w_0()
            .h(px(38.0))
            .child(text("hold to throw", 12.0, ink).whitespace_nowrap())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| down(this, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| up(this, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| out(this, cx)),
            )
        });
        let owner = target.clone();
        let tap = (delay.note != Note::Free).then(|| {
            key("tap-tempo".into(), "tap tempo".into(), false, color, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(bpm) = this.screen.tap(Instant::now()) {
                        this.update_effect(&owner, index, |e| {
                            e.delay.get_or_insert_default().bpm = bpm;
                        });
                    }
                    cx.notify();
                },
            ))
        });
        row().children(kinds).children(tap).children(throw)
    }
}

impl ScreenState {
    /// Counts a tap; the tempo once there are two. A pause starts a new count.
    fn tap(&mut self, now: Instant) -> Option<f32> {
        let paused = |last: &Instant| now - *last > Duration::from_secs(2);
        if self.taps.last().is_some_and(paused) {
            self.taps.clear();
        }
        self.taps.push(now);
        if self.taps.len() > 8 {
            self.taps.remove(0);
        }
        tempo(&self.taps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::BUILT_INS;

    #[test]
    fn a_tempo_is_the_mean_of_the_taps() {
        let start = Instant::now();
        let taps = |ms: &[u64]| -> Vec<Instant> {
            ms.iter()
                .map(|ms| start + Duration::from_millis(*ms))
                .collect()
        };
        assert_eq!(tempo(&taps(&[])), None);
        assert_eq!(tempo(&taps(&[0])), None);
        assert_eq!(tempo(&taps(&[0, 500])), Some(120.0));
        assert_eq!(tempo(&taps(&[0, 480, 1010, 1500])), Some(120.0));
        assert_eq!(tempo(&taps(&[0, 1])), Some(240.0));
        let mut screen = ScreenState::default();
        assert_eq!(screen.tap(start), None);
        assert_eq!(screen.tap(start + Duration::from_millis(500)), Some(120.0));
        assert_eq!(screen.tap(start + Duration::from_secs(4)), None);
    }

    #[test]
    fn every_built_in_effect_has_a_page_of_its_own() {
        for (kind, name, ..) in BUILT_INS {
            let page = page(&crate::presets::new_effect(kind));
            let own = matches!(kind, EffectKind::Equalizer | EffectKind::Tune);
            assert_eq!(page.values.is_empty(), own, "{name}");
            // Nothing is there twice.
            let all: Vec<_> = page.values.iter().chain(page.dials).collect();
            for (at, value) in all.iter().enumerate() {
                assert!(all[..at].iter().all(|v| v.0 != value.0), "{name}");
            }
        }
    }

    #[test]
    fn the_past_starts_anew_with_another_effect() {
        let mut screen = ScreenState::default();
        for _ in 0..30 {
            assert!(screen.step(&ChainTarget::Mic, 0, [-20.0, 3.0], TICK) || screen.tick == 0);
        }
        assert!(screen.past.len() >= 28 && screen.past.iter().all(|p| *p == [-20.0, 3.0]));
        // A short peak between two columns is not lost.
        screen.step(&ChainTarget::Mic, 0, [-3.0, 0.0], TICK * 0.4);
        screen.step(&ChainTarget::Mic, 0, [-40.0, 0.0], TICK * 0.7);
        assert!(screen.past.iter().take(2).any(|p| p[0] == -3.0));
        assert!(!screen.step(&ChainTarget::Mic, 1, [SILENT, 0.0], TICK));
        assert!(screen.past.len() <= 1);
    }

    #[test]
    fn an_echo_keeps_to_the_nearest_note() {
        for (note, _) in NOTES.iter().skip(1) {
            let place = echo_place(note_seconds(*note, 120.0).unwrap());
            assert_eq!(nearest_note(place, 120.0), *note);
            assert_eq!(nearest_note(place + 0.004, 120.0), *note);
        }
        assert_eq!(nearest_note(0.0, 120.0), Note::Sixteenth);
        assert_eq!(nearest_note(1.0, 120.0), Note::Half);
    }
}
