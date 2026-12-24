//! The editor of Tune: what was sung against what others hear, the notes it
//! may pull to, and how fast. In a large window the notes scroll past in a
//! lane; in the compact layout they are a ring that shows this moment.

use std::collections::VecDeque;
use std::f32::consts::PI;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Bounds, ContentMask, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent,
    Pixels, Point, Window, canvas, div, fill, hsla, point, prelude::*, size,
};
use serde::Deserialize;
use serde_json::json;

use crate::app::{ChainTarget, YapApp};
use crate::chain_types::{EffectConfig, EffectKind, Scale, TuneConfig};
use crate::eq_canvas::{draw_line, fill_shape};
use crate::icons::icon;
use crate::key_detector::{Key, NOTES};
use crate::menu::{Action, Item, MenuKind, item};
use crate::scale::{dp, px};
use crate::theme::{Palette, ThemeMode};
use crate::ui::{button, id, quiet, text, title};
use crate::values::{Param, ValueId};

/// The looks: a name, and how fast each pulls to the note, in milliseconds.
pub const LOOKS: [(&str, f32); 3] = [("Natural", 60.0), ("Tight", 12.0), ("Robot", 0.0)];

/// The narrowest window with room for the note above the lane.
const ROOMY: f32 = 960.0;

/// From this many milliseconds on, a singer notices how late they are.
const NOTICED: f32 = 15.0;

/// How often the engine is asked what Tune does.
const ASK: Duration = Duration::from_millis(25);
/// The points kept: what the widest lane shows and more.
const KEPT: usize = 600;
/// One point in the lane: its width and the space it takes, in pixels.
const MARK: (f32, f32) = (4.0, 5.0);
/// The height of one note in the lane, and the room for its name.
const ROW: f32 = 26.0;
const NAMES: f32 = 40.0;
/// How long the note stays after the voice stops.
const LINGERS: Duration = Duration::from_millis(1200);
/// How often the number of cents changes, to stay readable.
const NUMBERS: Duration = Duration::from_millis(140);

const NO_PITCH: i32 = 1;
const TUNED: i32 = 2;
const THROUGH: i32 = 3;

/// A state, a note, and what was sung and heard in cents.
type Point4 = [i32; 4];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TuneReading {
    every_ms: f32,
    points: Vec<Point4>,
    next: u32,
}

/// The Tune effect on screen, and what the engine told of it.
pub struct TuneView {
    shown: Option<(ChainTarget, usize)>,
    shown_at: Instant,
    asked_at: Instant,
    /// Whose sound `points` are, and what to ask for next.
    heard: Option<(ChainTarget, usize)>,
    next: Option<u32>,
    every_ms: f32,
    points: VecDeque<Point4>,
    /// Points that have arrived but not scrolled into view.
    ahead: f32,
    /// The pitch in the middle of the lane, in semitones, once there is one.
    middle: f32,
    placed: bool,
    /// The last note, since when, and its number of cents.
    last: Option<(Point4, Instant)>,
    cents: (i32, Instant),
}

impl Default for TuneView {
    fn default() -> Self {
        Self {
            shown: None,
            shown_at: Instant::now(),
            asked_at: Instant::now(),
            heard: None,
            next: None,
            every_ms: 30.0,
            points: VecDeque::new(),
            ahead: 0.0,
            middle: 60.0,
            placed: false,
            last: None,
            cents: (0, Instant::now()),
        }
    }
}

impl TuneView {
    /// Whether the editor was drawn lately.
    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    fn take(&mut self, reading: &TuneReading) -> bool {
        if self.heard != self.shown {
            self.heard = self.shown.clone();
            self.points.clear();
            self.last = None;
            self.placed = false;
        }
        self.next = Some(reading.next);
        if reading.every_ms > 0.0 {
            self.every_ms = reading.every_ms;
        }
        for point in &reading.points {
            // A single point can be a knock or a click of the tongue.
            if self
                .points
                .back()
                .is_some_and(|last| go_together(last, point))
            {
                let first = self.last.is_none();
                self.last = Some((*point, Instant::now()));
                if first || self.cents.1.elapsed() > NUMBERS {
                    self.cents = (point[2] - point[1] * 100, Instant::now());
                }
            }
            self.points.push_back(*point);
        }
        while self.points.len() > KEPT {
            self.points.pop_front();
        }
        self.ahead += reading.points.len() as f32;
        !reading.points.is_empty()
    }

    /// Scrolls on by `dt` seconds.
    fn step(&mut self, dt: f32) {
        self.ahead = (self.ahead - dt * 1000.0 / self.every_ms).max(0.0);
        if self.ahead > 5.0 {
            self.ahead = 5.0;
        }
        if let Some(wanted) = self.centre() {
            let share = if self.placed {
                1.0 - (-dt / 0.35).exp()
            } else {
                1.0
            };
            self.placed = true;
            self.middle += (wanted - self.middle) * share;
        }
    }

    /// The middle of what was sung in the last seconds, without the few
    /// notes far from the rest.
    fn centre(&self) -> Option<f32> {
        let recent = self.points.len().saturating_sub(130);
        let pairs = self.points.iter().skip(recent);
        let mut notes: Vec<i32> = pairs
            .clone()
            .zip(pairs.skip(1))
            .filter(|(a, b)| go_together(a, b))
            .map(|(_, b)| b[1])
            .collect();
        notes.sort_unstable();
        let few = notes.len() / 10;
        let (low, high) = (notes.get(few)?, notes.get(notes.len() - 1 - few)?);
        Some((low + high) as f32 / 2.0)
    }

    /// The note that shows, while there is one.
    fn note(&self) -> Option<Point4> {
        self.last
            .filter(|(_, at)| at.elapsed() < LINGERS)
            .map(|(point, _)| point)
    }
}

/// Whether two points in a row are one voice.
fn go_together(a: &Point4, b: &Point4) -> bool {
    let sung = |p: &Point4| matches!(p[0], TUNED | THROUGH);
    sung(a) && sung(b) && (a[2] - b[2]).abs() < 300
}

/// The notes of a scale on `tonic`, one bit each.
pub fn notes_of(tonic: u8, scale: Scale) -> u16 {
    let steps: &[u8] = match scale {
        Scale::Major => &[0, 2, 4, 5, 7, 9, 11],
        Scale::Minor => &[0, 2, 3, 5, 7, 8, 10],
        Scale::MajorPentatonic => &[0, 2, 4, 7, 9],
        Scale::MinorPentatonic => &[0, 3, 5, 7, 10],
        Scale::Blues => &[0, 3, 5, 6, 7, 10],
        Scale::Chromatic => return 0x0fff,
    };
    steps
        .iter()
        .fold(0, |notes, step| notes | 1 << ((tonic + step) % 12))
}

const SCALES: [(Scale, &str); 6] = [
    (Scale::Major, "major"),
    (Scale::Minor, "minor"),
    (Scale::MajorPentatonic, "major pentatonic"),
    (Scale::MinorPentatonic, "minor pentatonic"),
    (Scale::Blues, "blues"),
    (Scale::Chromatic, "every note"),
];

pub fn key_name(tune: &TuneConfig) -> String {
    let scale = SCALES.iter().find(|(scale, _)| *scale == tune.scale);
    let scale = scale.map_or("", |(_, name)| name);
    if tune.scale == Scale::Chromatic {
        return "Every note".into();
    }
    format!("{} {scale}", NOTES[usize::from(tune.tonic) % 12])
}

fn look_of(tune: &TuneConfig) -> Option<usize> {
    LOOKS.iter().position(|(_, speed)| *speed == tune.speed_ms)
}

/// "A minor · Tight".
pub fn summary(effect: &EffectConfig) -> String {
    let tune = effect.tune.unwrap_or_default();
    let look = look_of(&tune).map_or_else(
        || format!("{:.0} ms", tune.speed_ms),
        |look| LOOKS[look].0.into(),
    );
    format!("{} · {look}", key_name(&tune))
}

fn edited(tune: &TuneConfig) -> bool {
    tune.notes != notes_of(tune.tonic, tune.scale) || tune.through != 0
}

/// A click leaves a note out or takes it back; a right-click lets it through
/// as it is sung, or stops that.
fn turn_note(tune: &mut TuneConfig, note: usize, through: bool) {
    let bit = 1 << note;
    if through {
        tune.through ^= bit;
        tune.notes &= !bit;
        if tune.through & bit == 0 {
            tune.notes |= bit;
        }
    } else if tune.through & bit != 0 {
        tune.through &= !bit;
        tune.notes |= bit;
    } else {
        tune.notes ^= bit;
    }
}

/// The colour behind notes that are left out: darker than the display.
fn shade(p: Palette) -> Hsla {
    let light = p.mode == ThemeMode::Light;
    hsla(0.0, 0.0, 0.0, if light { 0.05 } else { 0.16 })
}

/// What the lane is drawn from.
struct Lane {
    points: Vec<Point4>,
    ahead: f32,
    middle: f32,
    allowed: u16,
}

impl Lane {
    fn paint(&self, area: Bounds<Pixels>, p: Palette, window: &mut Window) {
        let (left, right) = (dp(area.left()) + NAMES, dp(area.right()));
        let (top, bottom) = (dp(area.top()), dp(area.bottom()));
        let y_of = |pitch: f32| (top + bottom) / 2.0 - (pitch - self.middle) * ROW;
        let rect =
            |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let reach = ((bottom - top) / 2.0 / ROW).ceil() as i32 + 1;
        let middle = self.middle.round() as i32;
        for note in middle - reach..=middle + reach {
            let y = y_of(note as f32);
            if self.allowed >> note.rem_euclid(12) & 1 == 0 {
                let row = rect(left, y - ROW / 2.0 + 1.0, right - left - 8.0, ROW - 2.0);
                window.paint_quad(fill(row, shade(p)).corner_radii(px(4.0)));
                continue;
            }
            let mut x = left + 6.0;
            while x < right - 8.0 {
                let dot = rect(x, y - 0.75, 1.5, 1.5);
                window.paint_quad(fill(dot, p.text_primary.opacity(0.22)).corner_radii(px(0.75)));
                x += 24.0;
            }
        }
        let fits = ((right - left) / MARK.1) as usize + 8;
        for (back, [state, note, sung, heard]) in
            self.points.iter().rev().take(fits).copied().enumerate()
        {
            let x = right - 12.0 - (back as f32 - self.ahead) * MARK.1;
            if x < left || x > right {
                continue;
            }
            // Old notes fade out towards the names.
            let seen = ((x - left) / 48.0).clamp(0.0, 1.0);
            let mark = |pitch: i32, tall: f32| {
                rect(x, y_of(pitch as f32 / 100.0) - tall / 2.0, MARK.0, tall)
            };
            match state {
                TUNED | THROUGH => {
                    if state == TUNED {
                        let body = mark(note * 100, ROW - 4.0);
                        window.paint_quad(
                            fill(body, p.accent.opacity(0.26 * seen)).corner_radii(px(1.0)),
                        );
                    }
                    window.paint_quad(
                        fill(mark(sung, 3.0), p.text_secondary.opacity(0.85 * seen))
                            .corner_radii(px(1.0)),
                    );
                    window.paint_quad(
                        fill(mark(heard, 4.0), p.accent.opacity(seen)).corner_radii(px(1.0)),
                    );
                }
                NO_PITCH => {
                    // A breath has no height; it lies low in the middle.
                    let wave = ((back as f32 + sung as f32) * 1.7).sin() * 3.0;
                    let dot = rect(x + 1.0, bottom - 14.0 + wave, 2.0, 2.0);
                    window.paint_quad(
                        fill(dot, p.text_tertiary.opacity(0.7 * seen)).corner_radii(px(1.0)),
                    );
                }
                _ => {}
            }
        }
    }
}

/// The inner edge of the ring, as a share of its outer one.
const INNER: f32 = 0.775;

/// The direction of a pitch on the ring, in radians: C is up.
fn around(pitch: f32) -> f32 {
    (pitch.rem_euclid(12.0) / 12.0) * 2.0 * PI - PI / 2.0
}

/// The note of the ring under `at`.
fn ring_note(bounds: Bounds<Pixels>, at: Point<Pixels>) -> Option<usize> {
    let centre = bounds.center();
    let (x, y) = (dp(at.x - centre.x), dp(at.y - centre.y));
    let outer = dp(bounds.size.width).min(dp(bounds.size.height)) / 2.0;
    let far = x.hypot(y);
    if !(outer * (INNER - 0.06)..=outer).contains(&far) {
        return None;
    }
    let turn = (y.atan2(x) + PI / 2.0) / (2.0 * PI) * 12.0;
    Some((turn.round() as i32).rem_euclid(12) as usize)
}

struct Ring {
    tune: TuneConfig,
    /// The note it pulls to, and what is sung, in cents.
    now: Option<(i32, i32)>,
    over: Option<usize>,
}

impl Ring {
    fn paint(&self, area: Bounds<Pixels>, p: Palette, window: &mut Window) {
        let centre = area.center();
        let outer = dp(area.size.width).min(dp(area.size.height)) / 2.0;
        let inner = outer * INNER;
        let at = |angle: f32, far: f32| {
            point(
                centre.x + px(angle.cos() * far),
                centre.y + px(angle.sin() * far),
            )
        };
        let current = self.now.map(|(note, _)| note.rem_euclid(12) as usize);
        for note in 0..12 {
            let (middle, half) = (around(note as f32), PI / 12.0);
            // The gap is as wide inside as outside.
            let edge = |far: f32| half - 2.0 / far;
            let steps = 8;
            let arc = |far: f32, back: bool| {
                (0..=steps).map(move |i| {
                    let part = i as f32 / steps as f32 * 2.0 - 1.0;
                    let part = if back { -part } else { part };
                    at(middle + part * edge(far), far)
                })
            };
            let shape: Vec<_> = arc(outer, false).chain(arc(inner, true)).collect();
            let color = if current == Some(note) {
                p.accent
            } else if self.over == Some(note) {
                p.button_hover_bg
            } else if self.tune.notes >> note & 1 != 0 {
                p.button_bg
            } else {
                p.track_bg
            };
            fill_shape(&shape, color, window);
            if self.tune.through >> note & 1 != 0 {
                let dot = at(middle, outer - 7.0);
                let dot = Bounds::new(
                    point(dot.x - px(2.0), dot.y - px(2.0)),
                    size(px(4.0), px(4.0)),
                );
                window.paint_quad(fill(dot, p.accent).corner_radii(px(2.0)));
            }
        }
        if let Some((note, sung)) = self.now {
            // From the voice to the note it is pulled to.
            let far = inner - 9.0;
            let (from, to) = (sung as f32 / 100.0, note as f32);
            let steps = 10;
            let way: Vec<_> = (0..=steps)
                .map(|i| {
                    at(
                        around(0.0) + (from + (to - from) * i as f32 / steps as f32) / 6.0 * PI,
                        far,
                    )
                })
                .collect();
            draw_line(&way, 3.0, p.accent, window);
            let angle = around(from);
            draw_line(
                &[at(angle, inner - 16.0), at(angle, inner - 3.0)],
                4.0,
                p.text_primary,
                window,
            );
        }
    }
}

impl YapApp {
    /// Whether this copy of yap has Tune, and its pack is on.
    pub fn sings(&self) -> bool {
        self.has_tune() && self.prefs.text("Singing") == Some("on")
    }

    pub fn has_tune(&self) -> bool {
        self.engine_info.as_ref().is_some_and(|info| info.tune)
    }

    pub fn set_sings(&mut self, on: bool) {
        self.prefs
            .set("Singing", json!(if on { "on" } else { "off" }));
    }

    /// Every Tune effect there is, last first, so each can be removed in turn.
    fn tunes(&self) -> Vec<(ChainTarget, usize)> {
        let channels = self.channels.channels.iter();
        std::iter::once(ChainTarget::Mic)
            .chain(channels.map(|c| ChainTarget::Channel(c.id.clone())))
            .flat_map(|target| {
                let effects = &self.chain(&target).effects;
                let tunes = (0..effects.len())
                    .rev()
                    .filter(|i| effects[*i].kind == EffectKind::Tune);
                let tunes: Vec<_> = tunes.map(|i| (target.clone(), i)).collect();
                tunes
            })
            .collect()
    }

    /// Turning Singing off changes nothing that is heard. If Tune is still
    /// used, this says so and offers to remove it.
    pub fn render_tune_left(&self, cx: &mut Context<Self>, p: Palette) -> Option<Div> {
        if self.sings() || self.tunes().is_empty() {
            return None;
        }
        Some(
            div()
                .min_h(px(40.0))
                .flex()
                .items_center()
                .gap_3()
                .child(
                    text(
                        "Tune is still in your effects and keeps working.",
                        12.5,
                        p.text_secondary,
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(
                    button("remove-tune", p)
                        .flex_none()
                        .child("Remove Tune")
                        .on_click(cx.listener(|this, _, _, cx| {
                            for (target, index) in this.tunes() {
                                this.remove_effect(&target, index, -1.0);
                            }
                            cx.notify();
                        })),
                ),
        )
    }

    pub fn ask_about_tune(&mut self) {
        let view = &mut self.tune;
        let Some((target, index)) = view.shown.clone() else {
            return;
        };
        if view.shown_at.elapsed() > Duration::from_millis(500) {
            view.shown = None;
            view.next = None;
            return;
        }
        if view.asked_at.elapsed() < ASK {
            return;
        }
        view.asked_at = Instant::now();
        let after = view.next.filter(|_| view.heard == view.shown);
        let chain = match &target {
            ChainTarget::Mic => "mic",
            ChainTarget::Headphones => "headphones",
            ChainTarget::Channel(id) => id,
        };
        let params = json!({ "chain": chain, "index": index, "after": after });
        self.engine.request("tune", "tune.scope", params);
    }

    /// Takes what the engine says of Tune, and tells whether that is new.
    pub fn take_tune(&mut self, reading: &TuneReading) -> bool {
        self.tune.take(reading)
    }

    pub fn tune_key_items(&self, target: &ChainTarget, index: usize) -> Vec<Item> {
        let effects = &self.chain(target).effects;
        let tune = effects.get(index).and_then(|e| e.tune).unwrap_or_default();
        let set = |tonic: u8, scale: Scale| Action::TuneKey(target.clone(), index, tonic, scale);
        let playing = match self.key_detector.key() {
            Some(key) => {
                let (tonic, scale) = as_scale(key);
                item("Music", "Use what's playing", set(tonic, scale)).detail(key.to_string())
            }
            None => item("Music", "Use what's playing", Action::Dismiss)
                .detail("Play the song for a few seconds first")
                .taken(true),
        };
        let mut items = vec![playing.icon("icons/pitch.svg")];
        items.extend(SCALES.map(|(scale, name)| {
            let mut name = name.to_owned();
            name[..1].make_ascii_uppercase();
            item("Scale", name, set(tune.tonic, scale)).checked(tune.scale == scale)
        }));
        items.extend(NOTES.iter().enumerate().map(|(note, name)| {
            // A key note needs a scale to mean something.
            let scale = match tune.scale {
                Scale::Chromatic => Scale::Major,
                scale => scale,
            };
            item("Key", *name, set(note as u8, scale))
                .checked(tune.scale != Scale::Chromatic && usize::from(tune.tonic) == note)
        }));
        items
    }

    pub fn set_tune_key(&mut self, target: &ChainTarget, index: usize, tonic: u8, scale: Scale) {
        self.update_effect(target, index, |effect| {
            let tune = effect.tune.get_or_insert_default();
            (tune.tonic, tune.scale) = (tonic, scale);
            (tune.notes, tune.through) = (notes_of(tonic, scale), 0);
        });
    }

    fn turn_tune_note(&mut self, target: &ChainTarget, index: usize, note: usize, through: bool) {
        self.update_effect(target, index, |effect| {
            turn_note(effect.tune.get_or_insert_default(), note, through);
        });
    }

    pub fn render_tune(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        if !self.has_tune() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(text(
                    "This copy of yap doesn't have Tune. Your voice passes as it is.",
                    13.0,
                    p.text_secondary,
                ))
                .into_any_element();
        }
        let tune = effect.tune.unwrap_or_default();
        let another = self.tune.shown.as_ref() != Some(&(target.clone(), index));
        if another {
            self.tune.shown = Some((target.clone(), index));
        }
        self.tune.shown_at = Instant::now();
        self.tune.step(self.dt);
        let compact = self.compact;

        let owner = target.clone();
        let looks = self.choices(
            "tune-look",
            &LOOKS.map(|(name, _)| name),
            look_of(&tune),
            cx,
            p,
            move |this, choice| {
                this.update_effect(&owner, index, |effect| {
                    effect.tune.get_or_insert_default().speed_ms = LOOKS[choice].1;
                });
            },
        );
        let key = self.render_tune_key(target, index, &tune, cx, p);
        let mut knob = |param, label, size| {
            let value = ValueId::Effect(target.clone(), index, param);
            self.knob(value, label, size, p.accent, cx, p)
        };
        let knobs = div()
            .flex_none()
            .flex()
            .justify_center()
            .gap(px(if compact { 44.0 } else { 90.0 }))
            .child(knob(
                Param::Speed,
                "Speed",
                if compact { 66.0 } else { 78.0 },
            ))
            .child(knob(
                Param::Mix,
                "Amount",
                if compact { 66.0 } else { 78.0 },
            ));
        let hint = |words: &'static str| text(words, 12.0, p.text_tertiary).flex_none();
        // Nothing else in yap delays the voice as much, and Tune is for live use.
        let slow = self.chain(target).effects.iter();
        let slow = slow.filter(|e| e.enabled).any(|e| e.high_quality);
        let slow = slow.then(|| {
            text(
                "Noise suppression is on High quality, which delays your voice by 55 ms. For singing, choose another.",
                12.0,
                p.amber,
            )
            .flex_none()
        });

        let hearing = self.render_tune_hearing(target, index, &tune, cx, p);
        if compact {
            let ring = self.render_ring(target, index, &tune, cx, p);
            return div()
                .id("tune")
                .size_full()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .child(looks.flex_none())
                .child(key.w_full())
                .child(ring)
                .child(hint("Click a note to leave it out.").text_center())
                .child(knobs)
                .children(slow.map(|words| words.text_center()))
                .children(hearing)
                .into_any_element();
        }
        // Beside the effects there is less room than the window suggests.
        let roomy = self.width >= ROOMY;
        let head = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .child(looks.flex_none());
        let head = if roomy {
            head.child(self.render_tune_readout(p).flex_1().min_w_0())
                .child(key.w(px(250.0)).flex_none())
        } else {
            head.child(key.flex_1().min_w_0())
        };
        div()
            .id("tune")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(head)
            .child(self.render_lane(&tune, !roomy, p))
            .child(self.render_tune_notes(target, index, &tune, cx, p))
            .when(self.height >= if roomy { 680.0 } else { 760.0 }, |el| {
                el.child(hint(
                    "Click a note to leave it out. Right-click to let it through untouched.",
                ))
            })
            .children(slow)
            .child(knobs)
            .children(hearing)
            .into_any_element()
    }

    /// Who hears which version, and how late the user hears themselves. Only
    /// the microphone's Tune: nobody sings into an app.
    fn render_tune_hearing(
        &mut self,
        target: &ChainTarget,
        index: usize,
        tune: &TuneConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<Div> {
        if *target != ChainTarget::Mic {
            return None;
        }
        let owner = target.clone();
        let two = self.switch("tune-two", tune.two_versions, cx, p, move |this, on| {
            this.update_effect(&owner, index, |effect| {
                effect.tune.get_or_insert_default().two_versions = on;
            });
        });
        let settings = &self.audio.settings;
        let listens = settings.monitor_enabled;
        let words = match (tune.two_versions, listens) {
            (true, true) => "You hear the quick one. Others get a smoother one, 20 ms later.",
            (true, false) => {
                "Others get the smoother one. Listen to yourself to hear the quick one."
            }
            (false, _) => "Quick for you, smoother for others.",
        };
        let versions = div()
            .flex()
            .items_center()
            .gap_3()
            .min_w_0()
            .child(two)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(text("Separate versions", 12.5, p.text_primary))
                    .child(text(words, 12.0, p.text_secondary)),
            );
        let late = self.delay.as_ref().and_then(|delay| delay.monitor_ms);
        let late = late.filter(|_| listens && self.is_running());
        let capture = self.audio.streams.as_ref().map(|streams| &streams.capture);
        // Windows takes most of the time, and this interface can do without.
        let quicker = late.is_some_and(|late| late > NOTICED)
            && !settings.monitor_direct
            && capture.is_some_and(|capture| capture.asio_driver.is_some());
        let hears = late.map(|late| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    text(
                        format!("You hear yourself in {late:.0} ms"),
                        12.0,
                        p.text_secondary,
                    )
                    .whitespace_nowrap(),
                )
                .when(quicker, |el| {
                    el.child(
                        quiet("tune-quicker", p)
                            .h(px(24.0))
                            .px(px(6.0))
                            .child(text("Make it quicker", 12.0, p.accent).whitespace_nowrap())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.play_monitor_directly(true);
                                cx.notify();
                            })),
                    )
                })
        });
        let row = div().flex_none().flex().gap_3();
        let row = if self.width >= ROOMY {
            row.items_center().justify_between()
        } else {
            row.flex_col().items_start()
        };
        Some(row.child(versions).children(hears))
    }

    /// "24 cents low", "pulled up".
    fn tune_words(&self) -> Option<(String, String, &'static str)> {
        let [state, note, ..] = self.tune.note()?;
        let name = format!(
            "{}{}",
            NOTES[note.rem_euclid(12) as usize],
            note.div_euclid(12) - 1
        );
        let cents = self.tune.cents.0;
        let off = match cents {
            -4..=4 => "On the note".into(),
            c if c < 0 => format!("{} cents low", -c),
            c => format!("{c} cents high"),
        };
        let does = match (state, cents) {
            (THROUGH, _) => "let through",
            (_, -4..=4) => "left alone",
            (_, c) if c < 0 => "pulled up",
            _ => "pulled down",
        };
        Some((name, off, does))
    }

    fn render_tune_readout(&self, p: Palette) -> Div {
        let row = div()
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .gap_3();
        let Some((name, off, does)) = self.tune_words() else {
            return row;
        };
        row.child(title(name, 30.0, p).min_w(px(58.0)).text_right())
            .child(
                div()
                    .w(px(110.0))
                    .flex()
                    .flex_col()
                    .child(
                        text(off, 12.0, p.text_primary)
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_nowrap(),
                    )
                    .child(text(does, 12.0, p.text_secondary)),
            )
    }

    fn render_tune_key(
        &self,
        target: &ChainTarget,
        index: usize,
        tune: &TuneConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<Div> {
        let open = self.menu.as_ref().is_some_and(|m| m.anchor == "tune-key");
        let playing = self
            .key_detector
            .key()
            .is_some_and(|key| as_scale(key) == (tune.tonic, tune.scale));
        let more = if edited(tune) {
            "with your changes"
        } else if playing {
            "matches the music"
        } else {
            ""
        };
        let kind = MenuKind::TuneKey(target.clone(), index);
        button("tune-key", p)
            .relative()
            .justify_between()
            .when(open, |el| el.bg(p.button_hover_bg))
            .child(self.track("tune-key"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(title(key_name(tune), 13.0, p).whitespace_nowrap())
                    .child(text(more, 12.0, p.text_secondary).min_w_0().truncate()),
            )
            .child(icon("icons/chevron-down.svg", px(12.0), p.text_secondary))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_menu(kind.clone(), "tune-key", window);
                cx.notify();
            }))
    }

    fn render_lane(&self, tune: &TuneConfig, names_note: bool, p: Palette) -> Div {
        let lane = Lane {
            points: self.tune.points.iter().copied().collect(),
            ahead: self.tune.ahead,
            middle: self.tune.middle,
            allowed: tune.notes | tune.through,
        };
        let middle = self.tune.middle;
        let allowed = lane.allowed;
        let words = self.tune_words().filter(|_| names_note);
        let empty = !lane.points.iter().any(|p| p[0] >= TUNED);
        // The names sit in the middle of a box of unknown height.
        let names = (-14..=14).filter_map(move |step: i32| {
            let note = middle.round() as i32 + step;
            let class = note.rem_euclid(12) as usize;
            if allowed >> class & 1 == 0 {
                return None;
            }
            let octave = if matches!(class, 0 | 9) {
                (note.div_euclid(12) - 1).to_string()
            } else {
                String::new()
            };
            let y = (middle - note as f32) * ROW;
            Some(
                text(format!("{}{octave}", NOTES[class]), 11.0, p.text_secondary)
                    .absolute()
                    .left(px(12.0))
                    .top(px(y - 8.0))
                    .line_height(px(16.0))
                    .whitespace_nowrap(),
            )
        });
        let legend = |color: Hsla, tall: f32, words: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(9.0)).h(px(tall)).rounded(px(1.0)).bg(color))
                .child(text(words, 11.5, p.text_secondary))
        };
        div()
            .flex_1()
            .min_h(px(150.0))
            .relative()
            .rounded(px(12.0))
            .bg(p.screen_bg)
            .overflow_hidden()
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |bounds, _, window: &mut Window, _| {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            lane.paint(bounds, p, window);
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(gpui::relative(0.5))
                    .children(names),
            )
            .child(
                div()
                    .absolute()
                    .left(px(NAMES + 8.0))
                    .bottom(px(8.0))
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .bg(p.screen_bg)
                    .flex()
                    .gap_4()
                    .child(legend(p.text_secondary, 3.0, "You sang"))
                    .child(legend(p.accent, 8.0, "Others hear")),
            )
            .children(words.map(|(name, off, _)| {
                div()
                    .absolute()
                    .right(px(8.0))
                    .top(px(8.0))
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .bg(p.screen_bg)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(title(name, 14.0, p))
                    .child(text(off, 11.5, p.text_secondary))
            }))
            .when(empty, |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            text("Sing, and your notes show up here.", 14.0, p.text_secondary)
                                .px_3()
                                .py_1()
                                .rounded(px(8.0))
                                .bg(p.screen_bg),
                        ),
                )
            })
    }

    fn render_tune_notes(
        &self,
        target: &ChainTarget,
        index: usize,
        tune: &TuneConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let now = self
            .tune
            .note()
            .map(|point| point[1].rem_euclid(12) as usize);
        let mut row = div().flex_none().flex().gap(px(5.0));
        for (note, name) in NOTES.iter().enumerate() {
            let on = tune.notes >> note & 1 != 0;
            let through = tune.through >> note & 1 != 0;
            let current = now == Some(note);
            let (ground, ink) = match (current, on || through) {
                (true, _) => (p.accent, p.on_accent),
                (_, true) => (p.button_bg, p.text_primary),
                _ => (p.track_bg, p.text_tertiary),
            };
            let hover = if current { p.accent } else { p.button_hover_bg };
            let (click, right) = (target.clone(), target.clone());
            row = row.child(
                div()
                    .id(id(format!("tune note {note}")))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(38.0))
                    .rounded(px(9.0))
                    .bg(ground)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        text(*name, 13.0, ink)
                            .when(on || current, |el| el.font_weight(FontWeight::SEMIBOLD)),
                    )
                    .when(through, |el| {
                        el.child(
                            div()
                                .absolute()
                                .bottom(px(5.0))
                                .size(px(4.0))
                                .rounded(px(2.0))
                                .bg(if current { p.on_accent } else { p.accent }),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.turn_tune_note(&click, index, note, false);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.turn_tune_note(&right, index, note, true);
                            cx.notify();
                        }),
                    ),
            );
        }
        row
    }

    /// The ring of notes, with the voice and its note in the middle.
    fn render_ring(
        &self,
        target: &ChainTarget,
        index: usize,
        tune: &TuneConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        // Room is short in a small window: what is left after the controls.
        let controls = if *target == ChainTarget::Mic {
            490.0
        } else {
            420.0
        };
        let side = (self.width - 60.0)
            .min(self.height - controls)
            .clamp(210.0, 330.0);
        let now = self.tune.note();
        let ring = Ring {
            tune: *tune,
            now: now.map(|point| (point[1], point[1] * 100 + self.tune.cents.0)),
            over: None,
        };
        let current = now.map(|point| point[1].rem_euclid(12) as usize);
        let far = side / 2.0 * (1.0 + INNER) / 2.0;
        let names = NOTES.iter().enumerate().map(|(note, name)| {
            let angle = around(note as f32);
            let lit = (tune.notes | tune.through) >> note & 1 != 0;
            let ink = match (current == Some(note), lit) {
                (true, _) => p.on_accent,
                (_, true) => p.text_primary,
                _ => p.text_tertiary,
            };
            text(*name, 13.0, ink)
                .when(lit, |el| el.font_weight(FontWeight::SEMIBOLD))
                .absolute()
                .left(px(side / 2.0 + angle.cos() * far - 16.0))
                .top(px(side / 2.0 + angle.sin() * far - 9.0))
                .w(px(32.0))
                .line_height(px(18.0))
                .text_center()
        });
        let words = self.tune_words();
        let middle = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .map(|el| match words {
                Some((name, off, does)) => el
                    .child(title(name, side * 0.15, p))
                    .child(text(off, 12.5, p.text_primary).font_weight(FontWeight::SEMIBOLD))
                    .child(text(does, 12.5, p.text_secondary)),
                None => el.child(text("Sing a note", 14.0, p.text_secondary)),
            });
        let press = |through: bool| {
            let (target, anchors) = (target.clone(), self.anchors.clone());
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let bounds = anchors.borrow().get("tune-ring").copied();
                if let Some(note) = bounds.and_then(|b| ring_note(b, event.position)) {
                    cx.stop_propagation();
                    this.turn_tune_note(&target, index, note, through);
                    cx.notify();
                }
            })
        };
        div().flex_none().flex().justify_center().child(
            div()
                .relative()
                .size(px(side))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, press(false))
                .on_mouse_down(MouseButton::Right, press(true))
                .child(self.track("tune-ring"))
                .child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |bounds, _, window: &mut Window, _| ring.paint(bounds, p, window),
                    )
                    .absolute()
                    .inset_0(),
                )
                .children(names)
                .child(middle),
        )
    }
}

fn as_scale(key: Key) -> (u8, Scale) {
    let scale = if key.is_minor() {
        Scale::Minor
    } else {
        Scale::Major
    };
    (key.tonic() as u8, scale)
}

/// A new Tune effect: every note, in the look that suits most voices.
pub fn new_tune(effect: &mut EffectConfig) {
    debug_assert_eq!(effect.kind, EffectKind::Tune);
    effect.tune = Some(TuneConfig::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_their_notes_and_names() {
        // C, D, E, F, G, A and B, whichever of the two it is called.
        assert_eq!(notes_of(9, Scale::Minor), 0b1010_1011_0101);
        assert_eq!(notes_of(0, Scale::Major), notes_of(9, Scale::Minor));
        assert_eq!(notes_of(3, Scale::Chromatic), 0x0fff);
        let mut effect = EffectConfig {
            tune: Some(TuneConfig {
                tonic: 9,
                scale: Scale::Minor,
                notes: notes_of(9, Scale::Minor),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(summary(&effect), "A minor · Tight");
        effect.tune.as_mut().unwrap().speed_ms = 35.0;
        assert_eq!(summary(&effect), "A minor · 35 ms");
        assert!(!edited(&effect.tune.unwrap()));
    }

    #[test]
    fn a_click_leaves_a_note_out_and_a_right_click_lets_it_through() {
        let mut tune = TuneConfig::default();
        turn_note(&mut tune, 1, false);
        assert_eq!((tune.notes, tune.through), (0x0ffd, 0));
        turn_note(&mut tune, 1, true);
        assert_eq!((tune.notes, tune.through), (0x0ffd, 2));
        turn_note(&mut tune, 1, false);
        assert_eq!((tune.notes, tune.through), (0x0fff, 0));
        turn_note(&mut tune, 1, true);
        turn_note(&mut tune, 1, true);
        assert_eq!((tune.notes, tune.through), (0x0fff, 0));
    }

    #[test]
    fn the_ring_knows_which_note_is_pressed() {
        let ring = Bounds::new(point(px(100.0), px(50.0)), size(px(300.0), px(300.0)));
        for note in 0..12 {
            let angle = around(note as f32);
            let at = point(
                px(250.0 + angle.cos() * 134.0),
                px(200.0 + angle.sin() * 134.0),
            );
            assert_eq!(ring_note(ring, at), Some(note));
        }
        assert_eq!(ring_note(ring, ring.center()), None);
        assert_eq!(ring_note(ring, ring.origin), None);
    }

    #[test]
    fn another_effect_starts_an_empty_lane() {
        let mut view = TuneView {
            shown: Some((ChainTarget::Mic, 0)),
            ..Default::default()
        };
        let reading = TuneReading {
            every_ms: 30.0,
            points: vec![[TUNED, 57, 5730, 5700]; 4],
            next: 4,
        };
        assert!(view.take(&reading));
        assert_eq!((view.points.len(), view.cents.0), (4, 30));
        // The lane goes to the voice at once, and one stray point after it
        // moves neither the lane nor the note that shows.
        view.step(0.01);
        assert_eq!(view.middle, 57.0);
        let stray = vec![[TUNED, 84, 8350, 8400], [1, 0, 0, 0]];
        view.take(&TuneReading {
            points: stray,
            ..reading.clone()
        });
        view.step(0.5);
        assert_eq!((view.middle, view.note().unwrap()[1]), (57.0, 57));
        view.shown = Some((ChainTarget::Mic, 1));
        view.take(&TuneReading::default());
        assert!(view.points.is_empty() && view.note().is_none());
    }
}
