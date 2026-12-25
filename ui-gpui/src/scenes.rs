//! What the displays of the built-in effects draw. Every one follows the same
//! rules as the graph of the EQ: the setting is a shape that is dim at rest,
//! the sound that goes through lights it, and what an effect takes away stays
//! behind in grey. The mark with a ring is what a drag moves.

use std::f32::consts::{PI, TAU};

use gpui::{
    Bounds, ContentMask, Hsla, Pixels, Rgba, Window, canvas, fill, point, prelude::*, size,
};

use crate::chain_types::{
    EffectConfig, EffectKind, EqBand, EqShape, Note, SaturationConfig, SaturationStyle,
};
use crate::eq_canvas::{
    COLUMN, MAX_FREQ, MIN_FREQ, NODE, SEGMENT, draw_line, fill_shape, response_db_at, spectrum_at,
};
use crate::scale::{dp, px};
use crate::theme::Palette;

/// How long one column of the past lasts, in seconds.
pub const TICK: f32 = 1.0 / 30.0;
/// The level of silence.
pub const SILENT: f32 = -120.0;

/// How far down the display of a compressor goes, in dB.
pub const COMPRESSOR_DEPTH: f32 = 60.0;
pub const GATE_DEPTH: f32 = 100.0;
/// The display of a limiter: from this far above 0 dB, over this many dB.
pub const LIMITER: (f32, f32) = (12.0, 60.0);
/// The curve of a high-pass, likewise.
const CUT: (f32, f32) = (12.0, 60.0);
/// The last echo a delay's display has room for, in seconds.
pub const ECHOES: f32 = 2.4;
/// The latest a take of the doubler can be, in milliseconds, and how much
/// later than the first the second one is.
const LATEST: f32 = 58.0;
pub const LATER: f32 = 1.45;
/// Where the singer stands in the doubler's display, and the room behind.
const STAND: (f32, f32) = (0.74, 0.58);
/// How far to a side a take can stand, as a share of the width.
pub const APART: f32 = 0.36;
/// A place for the voice at the left end of the echoes.
const START: f32 = 18.0;
/// Semitones each way.
const STEPS: i32 = 24;

/// Everything a display shows.
pub struct Scene {
    /// The settings, on their way to where they were just set.
    pub effect: EffectConfig,
    /// The time from one echo to the next, in seconds.
    pub echo_s: f32,
    /// How much of a plate, a hall and a room a reverb's outline is.
    pub room: [f32; 3],
    /// Level and reduction in dB, the latest first, one per [`TICK`].
    pub past: Vec<[f32; 2]>,
    pub tick: u64,
    /// What comes into the chain, tilted.
    pub spectrum: Option<Vec<f32>>,
    pub color: Hsla,
    /// A second color, for what is on another side.
    pub second: Hsla,
}

/// The share of a scale of `depth` dB that a level fills.
fn share(db: f32, depth: f32) -> f32 {
    (1.0 + db / depth).clamp(0.0, 1.0)
}

/// How long a note lasts, in seconds; none for a free time.
pub fn note_seconds(note: Note, bpm: f32) -> Option<f32> {
    let beats = match note {
        Note::Free => return None,
        Note::Half => 2.0,
        Note::Quarter => 1.0,
        Note::DottedEighth => 0.75,
        Note::Eighth => 0.5,
        Note::EighthTriplet => 1.0 / 3.0,
        Note::Sixteenth => 0.25,
    };
    Some(beats * 60.0 / bpm.max(1.0))
}

/// Where a moment is over the width of the echoes, 0 to 1. The first ones get
/// more room than the last.
pub fn echo_place(seconds: f32) -> f32 {
    (seconds / ECHOES).clamp(0.0, 1.0).sqrt()
}

/// What a compressor makes of a level, before its makeup gain.
pub fn compressed(effect: &EffectConfig, input: f32) -> f32 {
    let over = input - effect.threshold_db;
    let half = effect.knee_db / 2.0;
    let slope = 1.0 / effect.ratio.max(1.0) - 1.0;
    let turned = if half > 0.0 && over.abs() <= half {
        slope * (over + half).powi(2) / (4.0 * half)
    } else {
        slope * over.max(0.0)
    };
    let wet = effect.mix / 100.0;
    input + 20.0 * (1.0 - wet + wet * 10f32.powf(turned / 20.0)).log10()
}

/// The engine's curve for each kind of saturation.
fn bent(style: SaturationStyle, x: f32) -> f32 {
    const LEAN: f32 = 0.42;
    let curve = |x: f32| x / (1.0 + x * x).sqrt();
    match style {
        SaturationStyle::Tube | SaturationStyle::Exciter => curve(x + LEAN),
        SaturationStyle::Console => 0.7 * curve(x) + 0.3 * x,
        SaturationStyle::Tape => curve(x),
    }
}

/// One turn of a pure tone after the curve, without its offset and as loud as
/// before.
fn turn(saturation: &SaturationConfig, peak: f32) -> [f32; 128] {
    let push = 10f32.powf(saturation.drive_db / 20.0) * peak;
    let mut wave =
        std::array::from_fn(|i| bent(saturation.style, push * (TAU * i as f32 / 128.0).sin()));
    let mean = wave.iter().sum::<f32>() / 128.0;
    let power = wave.iter().map(|y| (y - mean).powi(2)).sum::<f32>() / 128.0;
    let gain = (0.5 / power.max(1e-12)).sqrt();
    for y in &mut wave {
        *y = (*y - mean) * gain;
    }
    wave
}

/// How strong the first harmonics of a pure tone at `peak` are, in dB below
/// it.
pub fn harmonics(saturation: &SaturationConfig, peak: f32) -> [f32; 16] {
    let wave = turn(saturation, peak);
    let strength = |harmonic: usize| {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, y) in wave.iter().enumerate() {
            let angle = TAU * (harmonic * i % 128) as f32 / 128.0;
            re += y * angle.cos();
            im += y * angle.sin();
        }
        re.hypot(im)
    };
    let first = strength(1).max(1e-9);
    std::array::from_fn(|i| 20.0 * (strength(i + 1) / first).max(1e-6).log10())
}

/// Points on the outline of a plate, a hall and a room, from -1 to 1 each way.
/// `t` goes once around.
fn outline(kind: usize, t: f32) -> (f32, f32) {
    match kind {
        0 => {
            let angle = TAU * t - PI / 2.0;
            (angle.cos(), angle.sin())
        }
        // An arch over a floor: from the top, down the right side.
        1 => {
            let side = if t < 0.5 { 1.0 } else { -1.0 };
            let t = 1.0 - (2.0 * t - 1.0).abs();
            let (x, y) = if t < 0.5 {
                let angle = t / 0.5 * PI / 2.0;
                (angle.sin(), 0.1 - 1.1 * angle.cos())
            } else if t < 0.74 {
                (1.0, 0.1 + 0.9 * (t - 0.5) / 0.24)
            } else {
                (1.0 - (t - 0.74) / 0.26, 1.0)
            };
            (x * side, y)
        }
        _ => {
            let t = t * 4.0 + 0.5;
            let along = 2.0 * t.fract() - 1.0;
            match t as usize % 4 {
                0 => (along, -1.0),
                1 => (1.0, along),
                2 => (-along, 1.0),
                _ => (-1.0, -along),
            }
        }
    }
}

/// The same mess for the same place every time, 0 to 1.
fn scatter(a: i64, b: i64) -> f32 {
    let mut x = (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    x = (x ^ (x >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x >> 40) as f32 / (1u64 << 24) as f32
}

pub fn blend(a: Hsla, b: Hsla, share: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let mix = |a: f32, b: f32| a + (b - a) * share.clamp(0.0, 1.0);
    Rgba {
        r: mix(a.r, b.r),
        g: mix(a.g, b.g),
        b: mix(a.b, b.b),
        a: mix(a.a, b.a),
    }
    .into()
}

pub fn render_scene(scene: Scene, p: Palette) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window: &mut Window, _| {
            let (w, h) = (dp(bounds.size.width), dp(bounds.size.height));
            if w < 60.0 || h < 40.0 {
                return;
            }
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let mut pen = Pen {
                    bounds,
                    w,
                    h,
                    p,
                    window,
                };
                scene.paint(&mut pen);
            });
        },
    )
    .size_full()
}

/// Draws in a display, in lengths at 100 % from its top left corner.
struct Pen<'a> {
    bounds: Bounds<Pixels>,
    w: f32,
    h: f32,
    p: Palette,
    window: &'a mut Window,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> gpui::Point<Pixels> {
        point(self.bounds.left() + px(x), self.bounds.top() + px(y))
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Hsla) {
        if w > 0.0 && h > 0.0 {
            let place = Bounds::new(self.at(x, y), size(px(w), px(h)));
            self.window.paint_quad(fill(place, color));
        }
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, color: Hsla) {
        let place = Bounds::new(self.at(x - r, y - r), size(px(r * 2.0), px(r * 2.0)));
        self.window
            .paint_quad(fill(place, color).corner_radii(px(r)));
    }

    fn line(&mut self, points: &[(f32, f32)], width: f32, color: Hsla) {
        let points: Vec<_> = points.iter().map(|(x, y)| self.at(*x, *y)).collect();
        draw_line(&points, width, color, self.window);
    }

    fn shape(&mut self, points: &[(f32, f32)], color: Hsla) {
        let points: Vec<_> = points.iter().map(|(x, y)| self.at(*x, *y)).collect();
        fill_shape(&points, color, self.window);
    }

    /// What a drag moves.
    fn node(&mut self, x: f32, y: f32, color: Hsla) {
        self.dot(x, y, NODE + 4.0, color.opacity(0.35));
        self.dot(x, y, NODE, color);
        let ink = self.p.ink_on(color);
        self.dot(x, y, 2.5, ink);
    }

    /// Faint dots all over, the same distance from the middle on both sides.
    fn grid(&mut self) {
        const PITCH: f32 = 24.0;
        let ink = self.p.text_primary.opacity(0.13);
        let across = (self.w / 2.0 / PITCH) as i32;
        let down = (self.h / 2.0 / PITCH) as i32;
        for row in -down..=down {
            for column in -across..=across {
                let x = self.w / 2.0 + column as f32 * PITCH;
                let y = self.h / 2.0 + row as f32 * PITCH;
                self.dot(x, y, 0.75, ink);
            }
        }
    }

    /// A row of dots across.
    fn dotted(&mut self, from: f32, to: f32, y: f32, color: Hsla) {
        for i in 0..=((to - from) / 6.0) as i32 {
            self.dot(from + i as f32 * 6.0, y, 0.9, color);
        }
    }

    /// Cuts everything between `from` and `to` into segments, counted from
    /// the height `base`.
    fn cut(&mut self, from: f32, to: f32, base: f32) {
        let first = -(base / SEGMENT.0).ceil() as i32;
        let last = ((self.h - base) / SEGMENT.0).ceil() as i32;
        let ink = self.p.screen_bg;
        for row in first..=last {
            let y = base + row as f32 * SEGMENT.0;
            self.rect(from, y, to - from, SEGMENT.1, ink);
        }
    }

    /// A column of whole segments on `base`, `up` or down, with its last one
    /// bright.
    #[allow(clippy::too_many_arguments)]
    fn column(&mut self, x: f32, w: f32, base: f32, up: bool, tall: f32, body: Hsla, tip: Hsla) {
        let tall = (tall / SEGMENT.0).round() * SEGMENT.0;
        if tall <= 0.0 {
            return;
        }
        let under = tall - SEGMENT.0;
        if up {
            self.rect(x, base - under, w, under, body);
            self.rect(x, base - tall, w, SEGMENT.0, tip);
        } else {
            self.rect(x, base, w, under, body);
            self.rect(x, base + under, w, SEGMENT.0, tip);
        }
    }
}

impl Scene {
    fn level(&self, index: usize) -> f32 {
        self.past.get(index).map_or(SILENT, |past| past[0])
    }

    /// How loud it was some time ago, 0 to 1.
    fn heard(&self, seconds: f32) -> f32 {
        share(self.level((seconds / TICK).round() as usize), 60.0)
    }

    fn paint(&self, pen: &mut Pen) {
        match self.effect.kind {
            EffectKind::Gain => self.paint_gain(pen),
            EffectKind::HighPass => self.paint_cut(pen),
            EffectKind::NoiseSuppression => self.paint_noise(pen),
            EffectKind::Gate => self.paint_gate(pen),
            EffectKind::Compressor => self.paint_compressor(pen),
            EffectKind::Limiter => self.paint_limiter(pen),
            EffectKind::Pitch => self.paint_pitch(pen),
            EffectKind::Reverb => self.paint_reverb(pen),
            EffectKind::Delay => self.paint_delay(pen),
            EffectKind::Doubler => self.paint_doubler(pen),
            EffectKind::Saturation => self.paint_saturation(pen),
            EffectKind::Equalizer | EffectKind::Tune | EffectKind::Plugin => {}
        }
    }

    /// The last seconds of the level, the latest at the right: what is kept
    /// in color, and what was taken off the top in grey. `place` turns a
    /// level into a height from the bottom.
    fn paint_past(&self, pen: &mut Pen, to: f32, raised: f32, place: impl Fn(f32) -> f32) {
        let ghost = pen.p.text_primary.opacity(0.17);
        let (body, tip) = (self.color.opacity(0.34), self.color.opacity(0.9));
        for index in 0..(to / COLUMN.0) as usize {
            let Some([level, turned]) = self.past.get(index).copied() else {
                break;
            };
            let x = to - (index + 1) as f32 * COLUMN.0;
            let (all, kept) = (place(level + raised), place(level + raised - turned));
            pen.column(x, COLUMN.1, pen.h, true, all, ghost, ghost);
            // The grey must not shine through.
            let covered = (kept / SEGMENT.0).round() * SEGMENT.0;
            pen.rect(x, pen.h - covered, COLUMN.1, covered, pen.p.screen_bg);
            pen.column(x, COLUMN.1, pen.h, true, kept, body, tip);
        }
        pen.cut(0.0, to, pen.h);
        pen.grid();
    }

    fn paint_compressor(&self, pen: &mut Pen) {
        let (w, h) = (pen.w, pen.h);
        let place = |db: f32| share(db, COMPRESSOR_DEPTH) * h;
        // The curve at the right shares its heights with the past.
        let side = h.min(w * 0.44);
        let left = w - side;
        self.paint_past(pen, left - 8.0, 0.0, place);

        let x = |db: f32| left + share(db, COMPRESSOR_DEPTH) * side;
        let curve: Vec<(f32, f32)> = (0..=60)
            .map(|step| step as f32 - COMPRESSOR_DEPTH)
            .map(|db| (x(db), h - place(compressed(&self.effect, db))))
            .collect();
        let mut under = curve.clone();
        under.extend([(w, h), (left, h)]);
        pen.shape(&under, self.color.opacity(0.13));
        // What it would be without the compressor.
        for step in 0..=30 {
            let db = step as f32 * 2.0 - COMPRESSOR_DEPTH;
            pen.dot(x(db), h - place(db), 0.9, pen.p.text_primary.opacity(0.35));
        }
        let threshold = self.effect.threshold_db;
        let level = h - place(threshold);
        pen.dotted(0.0, x(threshold), level, self.color.opacity(0.85));
        pen.line(&curve, 2.0, pen.p.text_primary);
        let now = self.level(0);
        if now > -COMPRESSOR_DEPTH {
            let y = h - place(compressed(&self.effect, now));
            pen.rect(x(now) - 0.75, y, 1.5, h - y, self.color.opacity(0.6));
            pen.dot(x(now), y, 5.0, pen.p.text_primary);
        }
        pen.node(x(threshold), level, self.color);
    }

    fn paint_limiter(&self, pen: &mut Pen) {
        let (w, h) = (pen.w, pen.h);
        let (top, depth) = LIMITER;
        let place = |db: f32| share(db - top, depth) * h;
        self.paint_past(pen, w, self.effect.gain_db, place);
        pen.dotted(0.0, w, h - place(0.0), pen.p.text_primary.opacity(0.3));
        let y = h - place(self.effect.ceiling_db);
        pen.rect(0.0, 0.0, w, y, self.color.opacity(0.08));
        pen.rect(0.0, y - 1.0, w, 2.0, self.color);
        pen.node(w / 2.0, y, self.color);
    }

    fn paint_gate(&self, pen: &mut Pen) {
        let (w, h) = (pen.w, pen.h);
        let place = |db: f32| share(db, GATE_DEPTH) * h;
        self.paint_past(pen, w, 0.0, place);
        let y = h - place(self.effect.threshold_db);
        pen.rect(0.0, y, w, h - y, pen.p.text_primary.opacity(0.05));
        pen.rect(0.0, y - 1.0, w, 2.0, self.color);
        pen.node(w / 2.0, y, self.color);
    }

    fn paint_gain(&self, pen: &mut Pen) {
        let (w, middle) = (pen.w, pen.h / 2.0);
        let set = (self.effect.gain_db + 60.0) / 84.0;
        let unity = 60.0 / 84.0;
        let live = share(self.level(0) + self.effect.gain_db, 60.0);
        let count = (w / COLUMN.0) as usize;
        let tall = |t: f32| middle * 0.86 * (0.05 + 0.95 * t.powf(1.6));
        for index in 0..count {
            let t = (index as f32 + 0.5) / count as f32;
            let x = t * w - COLUMN.1 / 2.0;
            let color = if t > unity { pen.p.amber } else { self.color };
            let (body, tip) = if t <= set {
                (color.opacity(0.30), color.opacity(0.85))
            } else {
                let ink = pen.p.text_primary;
                (ink.opacity(0.07), ink.opacity(0.16))
            };
            for up in [true, false] {
                pen.column(x, COLUMN.1, middle, up, tall(t), body, tip);
                if t <= set {
                    pen.column(x, COLUMN.1, middle, up, tall(t) * live, color, color);
                }
            }
        }
        pen.cut(0.0, w, middle);
        let x = unity * w;
        for row in 0..=((pen.h) / 6.0) as i32 {
            let ink = pen.p.text_primary.opacity(0.3);
            pen.dot(x, row as f32 * 6.0, 0.9, ink);
        }
        let color = if set > unity + 0.003 {
            pen.p.amber
        } else {
            self.color
        };
        let reach = tall(set) + 10.0;
        pen.rect(set * w - 1.0, middle - reach, 2.0, reach * 2.0, color);
        pen.node(set * w, middle, color);
    }

    fn paint_cut(&self, pen: &mut Pen) {
        let (w, h) = (pen.w, pen.h);
        let band = [EqBand {
            shape: EqShape::LowCut,
            frequency_hz: self.effect.frequency_hz,
            q: self.effect.q,
            slope_db: self.effect.slope_db,
            ..Default::default()
        }];
        let span = (MAX_FREQ / MIN_FREQ) as f32;
        let hz = |t: f32| MIN_FREQ * f64::from(span.powf(t));
        let turned = |t: f32| response_db_at(&band, hz(t)) as f32;
        if let Some(levels) = self.spectrum.as_ref().filter(|bins| bins.len() > 2) {
            let ghost = pen.p.text_primary.opacity(0.17);
            let (body, tip) = (self.color.opacity(0.34), self.color.opacity(0.9));
            let count = (w / COLUMN.0) as usize;
            for index in 0..count {
                let t = (index as f32 + 0.5) / count as f32;
                let x = t * w - COLUMN.1 / 2.0;
                let level = spectrum_at(levels, t);
                let kept = share(level + turned(t).min(0.0), 90.0) * h;
                pen.column(x, COLUMN.1, h, true, share(level, 90.0) * h, ghost, ghost);
                let covered = (kept / SEGMENT.0).round() * SEGMENT.0;
                pen.rect(x, h - covered, COLUMN.1, covered, pen.p.screen_bg);
                pen.column(x, COLUMN.1, h, true, kept, body, tip);
            }
            pen.cut(0.0, w, h);
        }
        pen.grid();
        let y = |db: f32| (CUT.0 - db) / CUT.1 * h;
        let count = (w / 2.0) as usize;
        let curve: Vec<(f32, f32)> = (0..=count)
            .map(|index| index as f32 / count as f32)
            .map(|t| (t * w, y(turned(t)).clamp(-20.0, h + 20.0)))
            .collect();
        let mut under = curve.clone();
        under.extend([(w, h), (0.0, h)]);
        pen.shape(&under, self.color.opacity(0.10));
        pen.line(&curve, 2.0, pen.p.text_primary);
        let t = (self.effect.frequency_hz / MIN_FREQ as f32).ln() / span.ln();
        pen.node(t * w, y(turned(t)).clamp(NODE, h - NODE), self.color);
    }

    /// The voice runs out from the middle, through a noise that thins out.
    fn paint_noise(&self, pen: &mut Pen) {
        const CELL: f32 = COLUMN.0 * 2.0;
        let (middle, center) = (pen.w / 2.0, pen.h / 2.0);
        let most = pen.h * 0.42;
        let tall = |ticks: usize| share(self.level(ticks), 60.0).powf(1.4) * most;
        let body = self.color.opacity(0.45);
        for index in 0..=(middle / COLUMN.0) as usize {
            let (away, tall) = (index as f32 * COLUMN.0, tall(index).max(SEGMENT.0));
            for up in [true, false] {
                let x = middle - COLUMN.1 / 2.0;
                pen.column(x + away, COLUMN.1, center, up, tall, body, self.color);
                if index > 0 {
                    pen.column(x - away, COLUMN.1, center, up, tall, body, self.color);
                }
            }
        }
        pen.cut(0.0, pen.w, center);

        // The noise around it moves on only while something is heard.
        let left = 1.0 + self.effect.range_db / 100.0;
        let moved = (self.tick / 2) as i64;
        let ink = pen.p.text_primary;
        let (across, down) = ((middle / CELL) as i64, (center / CELL) as i64);
        for column in -across..=across {
            let away = column.abs();
            let voice = tall(away as usize * 2).max(tall(away as usize * 2 + 1)) + 7.0;
            for row in -down..=down {
                let y = row as f32 * CELL;
                if y.abs() < voice {
                    continue;
                }
                let mess = scatter((away - moved) * 2 + i64::from(column < 0), row);
                let r = 0.75 + 3.4 * mess * mess * left;
                let color = ink.opacity(0.13 + 0.5 * mess * left);
                pen.dot(middle + column as f32 * CELL, center + y, r, color);
            }
        }
    }

    fn paint_pitch(&self, pen: &mut Pen) {
        let (w, middle) = (pen.w, pen.h / 2.0);
        let pitch = w / (2 * STEPS + 1) as f32;
        let set = self.effect.semitones;
        let rise = middle * 0.86 / STEPS as f32;
        let live = self.heard(0.0);
        for step in -STEPS..=STEPS {
            let x = w / 2.0 + step as f32 * pitch - pitch * 0.38;
            let at = step as f32;
            let on = at != 0.0 && at * set > 0.0 && at.abs() <= set.abs() + 0.3;
            let octave = step % 12 == 0;
            let (body, tip) = if on {
                (self.color.opacity(0.30), self.color.opacity(0.9))
            } else {
                let ink = pen.p.text_primary;
                let tip = if octave { 0.5 } else { 0.2 };
                (ink.opacity(0.06), ink.opacity(tip))
            };
            let tall = (at.abs() * rise).max(SEGMENT.0);
            pen.column(x, pitch * 0.76, middle, step >= 0, tall, body, tip);
            if on {
                let lit = tall * live;
                pen.column(
                    x,
                    pitch * 0.76,
                    middle,
                    step >= 0,
                    lit,
                    self.color,
                    self.color,
                );
            }
        }
        pen.cut(0.0, w, middle);
        let (x, y) = (w / 2.0 + set * pitch, middle - set * rise);
        pen.rect(x - 1.0, middle.min(y), 2.0, (y - middle).abs(), self.color);
        pen.node(x, y, self.color);
    }

    /// Looking into the room: each outline is a reflection further back.
    fn paint_reverb(&self, pen: &mut Pen) {
        const DOTS: usize = 96;
        const DEEP: usize = 22;
        let reverb = self.effect.reverb.unwrap_or_default();
        let length = (reverb.decay_s / 0.2).ln() / 60f32.ln();
        let count = 3.0 + 19.0 * length.clamp(0.0, 1.0);
        let step = 0.07 + 0.22 * reverb.size / 100.0;
        let gap = reverb.pre_delay_ms / 200.0 * 0.9;
        let (cx, cy) = (pen.w / 2.0, pen.h / 2.0);
        let (rx, ry) = (cx - 8.0, cy - 6.0);
        let around: Vec<(f32, f32)> = (0..DOTS)
            .map(|dot| {
                let t = dot as f32 / DOTS as f32;
                self.room
                    .iter()
                    .enumerate()
                    .filter(|(_, share)| **share > 0.0)
                    .fold((0.0, 0.0), |(x, y), (kind, share)| {
                        let at = outline(kind, t);
                        (x + at.0 * share, y + at.1 * share)
                    })
            })
            .collect();
        // Far ones first.
        for k in (0..DEEP).rev() {
            let fades = 1.0 - k as f32 / count;
            if fades <= 0.0 {
                continue;
            }
            let near = 1.0 / (1.0 + step * 0.5 + gap + k as f32 * step);
            let lit = self.heard(reverb.pre_delay_ms / 1000.0 + k as f32 * 2.0 * TICK) * fades;
            let color = blend(self.second, self.color, fades);
            let color = color.opacity((0.16 + 0.34 * fades + 0.6 * lit).min(1.0));
            let r = (0.8 + 1.5 * near) * (0.75 + 1.3 * lit);
            for (x, y) in &around {
                pen.dot(cx + x * rx * near, cy + y * ry * near, r, color);
            }
        }
        // Where the voice is.
        let ink = pen.p.text_primary.opacity(0.35 + 0.65 * self.heard(0.0));
        for (x, y) in &around {
            pen.dot(cx + x * rx, cy + y * ry, 1.6, ink);
        }
    }

    fn paint_delay(&self, pen: &mut Pen) {
        const WIDE: f32 = 10.5;
        let delay = self.effect.delay.unwrap_or_default();
        let (w, middle) = (pen.w, pen.h / 2.0);
        let x = |seconds: f32| START + echo_place(seconds) * (w - 2.0 * START);
        let full = middle * 0.84;
        pen.dotted(0.0, w, middle, pen.p.text_primary.opacity(0.3));
        let waits = delay.throw && !delay.throwing;
        let mut size = 1.0f32;
        for echo in 1..60usize {
            let late = self.echo_s * echo as f32;
            if size < 0.03 || late > ECHOES {
                break;
            }
            let lit = if waits { 0.0 } else { self.heard(late) };
            for up in [true, false] {
                // Side to side, the first echo is on the left.
                if delay.ping_pong && up != (echo % 2 == 1) {
                    continue;
                }
                let color = if delay.ping_pong && !up {
                    self.second
                } else {
                    self.color
                };
                let (body, tip) = if waits {
                    (color.opacity(0.10), color.opacity(0.35))
                } else {
                    (color.opacity(0.28), color.opacity(0.9))
                };
                let (left, tall) = (x(late) - WIDE / 2.0, (full * size).max(SEGMENT.0));
                pen.column(left, WIDE, middle, up, tall, body, tip);
                pen.column(left, WIDE, middle, up, tall * lit, color, color);
            }
            size *= delay.feedback / 100.0;
        }
        // The voice itself.
        let ink = pen.p.text_primary;
        for up in [true, false] {
            let left = x(0.0) - WIDE / 2.0;
            pen.column(left, WIDE, middle, up, full, ink.opacity(0.22), ink);
            pen.column(left, WIDE, middle, up, full * self.heard(0.0), ink, ink);
        }
        pen.cut(0.0, w, middle);
        pen.node(x(self.echo_s), middle, self.color);
    }

    /// Seen from above: the singer in front, a take to each side behind.
    fn paint_doubler(&self, pen: &mut Pen) {
        let doubler = self.effect.doubler.unwrap_or_default();
        let (w, h) = (pen.w, pen.h);
        for ms in [10.0, 20.0, 30.0, 40.0, 50.0] {
            let y = take_height(ms) * h;
            pen.dotted(0.0, w, y, pen.p.text_primary.opacity(0.16));
        }
        let you = (w / 2.0, STAND.0 * h);
        let ink = pen.p.text_primary;
        let mut stand = |x: f32, y: f32, r: f32, tune: f32, heard: f32, color: Hsla| {
            // The rings lie closer for a sharp take, and wider for a flat one.
            for ring in 1..=3 {
                let away = r + 7.0 * ring as f32 / (1.0 + tune);
                let dots = (away * 0.8) as usize + 8;
                let lit = (heard * 3.6 - (ring - 1) as f32).clamp(0.0, 1.0);
                for dot in 0..dots {
                    let angle = TAU * dot as f32 / dots as f32;
                    let (x, y) = (x + away * angle.cos(), y + away * angle.sin());
                    pen.dot(x, y, 0.9 + 0.7 * lit, color.opacity(0.28 + 0.72 * lit));
                }
            }
            pen.dot(x, y, r, color);
        };
        let r = 6.0 + 9.0 * self.effect.mix / 100.0;
        for (side, late, color) in [(-1.0, 1.0, self.color), (1.0, LATER, self.second)] {
            let ms = doubler.spacing_ms * late;
            let x = you.0 + side * doubler.width / 100.0 * APART * w;
            let tune = -side * doubler.cents / 25.0 * 0.45;
            stand(
                x,
                take_height(ms) * h,
                r,
                tune,
                self.heard(ms / 1000.0),
                color,
            );
        }
        stand(you.0, you.1, 13.0, 0.0, self.heard(0.0), ink);
    }

    fn paint_saturation(&self, pen: &mut Pen) {
        let saturation = self.effect.saturation.unwrap_or_default();
        let (w, h) = (pen.w, pen.h);
        let wet = self.effect.mix / 100.0;
        pen.grid();

        // Two turns of a pure tone, before and after.
        let (middle, tall) = (h * 0.31, h * 0.21);
        let wave = turn(&saturation, 0.3);
        let excites = saturation.style == SaturationStyle::Exciter;
        let push = (saturation.drive_db / 36.0).clamp(0.0, 1.0);
        let (mut clean, mut after) = (Vec::new(), Vec::new());
        for i in 0..=256usize {
            let x = i as f32 / 256.0 * w;
            let pure = (TAU * i as f32 / 128.0).sin();
            // An exciter leaves the tone alone and puts new highs on it.
            let bent = if excites {
                pure + (wave[i * 9 % 128] - (TAU * (i * 9 % 128) as f32 / 128.0).sin() * 0.6)
                    * 0.45
                    * push
            } else {
                wave[i % 128]
            };
            clean.push((x, middle - tall * pure));
            after.push((x, middle - tall * (pure + (bent - pure) * wet)));
        }
        let mut between = clean.clone();
        between.extend(after.iter().rev());
        pen.shape(&between, self.color.opacity(0.30));
        pen.line(&clean, 1.25, pen.p.text_primary.opacity(0.4));
        pen.line(&after, 2.25, self.color);

        // The harmonics that adds; those of what is heard now in front.
        let room = h * 0.32;
        let pitch = w / 16.0;
        let rest = harmonics(&saturation, 0.3);
        let now = 10f32.powf(self.level(0) / 20.0);
        let live = harmonics(&saturation, now.max(1e-4));
        let loud = self.heard(0.0);
        for (index, (rest, live)) in rest.iter().zip(live).enumerate() {
            let x = index as f32 * pitch + 2.0;
            let color = if index == 0 {
                pen.p.text_primary
            } else {
                self.color
            };
            let mixed = |db: f32| {
                if index == 0 {
                    db
                } else {
                    db + 20.0 * wet.max(1e-3).log10()
                }
            };
            let tall = share(mixed(*rest), 60.0) * room;
            let (body, tip) = (color.opacity(0.28), color.opacity(0.85));
            pen.column(x, pitch - 4.0, h, true, tall.max(SEGMENT.0), body, tip);
            let tall = share(mixed(live), 60.0) * room * loud;
            pen.column(x, pitch - 4.0, h, true, tall, color, color);
        }
        let gap = pen.p.screen_bg;
        for row in 1..=(room / SEGMENT.0) as i32 + 1 {
            pen.rect(0.0, h - row as f32 * SEGMENT.0, w, SEGMENT.1, gap);
        }
    }
}

/// How far down a take that is this late stands, 0 to 1.
pub fn take_height(ms: f32) -> f32 {
    STAND.0 - ms / LATEST * STAND.1
}

/// How far a drag over the whole height moves the doubler's spacing, in
/// milliseconds.
pub fn spacing_over_height() -> f32 {
    LATEST / STAND.1
}

/// The share of the width between the two ends of the echoes.
pub fn echo_width(width: f32) -> f32 {
    (width - 2.0 * START).max(1.0)
}

/// Where a moment is in a display of this width, 0 to 1.
pub fn echo_label(seconds: f32, width: f32) -> f32 {
    (START + echo_place(seconds) * echo_width(width)) / width.max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_compressors_curve_is_the_engines() {
        let effect = EffectConfig {
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 0.0,
            mix: 100.0,
            ..Default::default()
        };
        assert_eq!(compressed(&effect, -30.0), -30.0);
        assert!((compressed(&effect, -8.0) + 17.0).abs() < 1e-3);
        // A knee begins before the threshold and meets the straight line.
        let soft = EffectConfig {
            knee_db: 12.0,
            ..effect.clone()
        };
        assert!((compressed(&soft, -20.0) + 21.125).abs() < 1e-3);
        assert!((compressed(&soft, -14.0) - compressed(&effect, -14.0)).abs() < 1e-3);
        // Half of the dry sound is still there.
        let mixed = EffectConfig {
            mix: 50.0,
            ..effect
        };
        let level = compressed(&mixed, -8.0);
        assert!(level > -17.0 && level < -8.0, "{level}");
    }

    #[test]
    fn a_tube_adds_even_harmonics_and_tape_only_odd_ones() {
        let of = |style, drive_db| {
            let saturation = SaturationConfig {
                style,
                drive_db,
                ..Default::default()
            };
            harmonics(&saturation, 0.3)
        };
        let (tube, tape) = (
            of(SaturationStyle::Tube, 12.0),
            of(SaturationStyle::Tape, 12.0),
        );
        assert_eq!(tube[0], 0.0);
        assert!(tube[1] > -30.0, "{tube:?}");
        assert!(tape[1] < -80.0 && tape[2] > -40.0, "{tape:?}");
        // Driving harder adds more.
        assert!(of(SaturationStyle::Tape, 24.0)[2] > tape[2] + 3.0);
    }

    #[test]
    fn outlines_close_and_stay_inside() {
        for kind in 0..3 {
            let mut before = outline(kind, 0.0);
            for step in 1..=400 {
                let at = outline(kind, step as f32 / 400.0);
                assert!(at.0.abs() <= 1.001 && at.1.abs() <= 1.001, "{kind} {at:?}");
                let jump = (at.0 - before.0).hypot(at.1 - before.1);
                assert!(jump < 0.06, "{kind} jumps by {jump} at {step}");
                before = at;
            }
        }
    }

    #[test]
    fn echoes_have_room_in_order() {
        assert_eq!(note_seconds(Note::Free, 120.0), None);
        assert_eq!(note_seconds(Note::Quarter, 120.0), Some(0.5));
        assert_eq!(echo_place(0.0), 0.0);
        assert_eq!(echo_place(ECHOES), 1.0);
        assert!(echo_label(0.1, 440.0) < echo_label(0.2, 440.0));
    }
}
