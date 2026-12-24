//! The reverb: a feedback delay network of sixteen lines.
//!
//! The voice goes through a low cut, a pre-delay and four allpass filters per
//! side that smear it into a dense burst. The burst runs round sixteen delay
//! lines that are mixed into each other by a Hadamard matrix, which loses no
//! energy, so the filters in the lines alone set how long it lasts: Jot's
//! absorbent filters give the lows the decay time asked for and the highs a
//! shorter one. The lines' lengths drift slowly and apart, which keeps a tail
//! from ringing on single notes.

use super::duck::Ducker;
use super::filter::{Filter, MonoLows};
use super::{Ring, check};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// With fewer, a long tail has so few resonances that single ones are heard.
const LINES: usize = 16;
/// Frames between two looks at the drifting lengths.
const STEP: usize = 16;
const MAX_PRE_DELAY_MS: f32 = 200.0;
/// How far `size` stretches the lines, at 0 and at 100 percent.
const SIZE: [f32; 2] = [0.6, 1.4];
/// How long the wet sound steps aside when the style changes.
const SWAP_MS: f32 = 15.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReverbStyle {
    /// Dense and bright from the first moment.
    #[default]
    Plate,
    /// Large and slow to build.
    Hall,
    /// Small and close.
    Room,
}

/// The settings of a reverb.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ReverbConfig {
    pub style: ReverbStyle,
    /// How long it takes to fall by 60 dB, in seconds.
    pub decay_s: f32,
    /// How long after the voice it starts, in milliseconds.
    pub pre_delay_ms: f32,
    /// How large the space is, in percent.
    pub size: f32,
    /// Where the highs end. Lower also makes them fade sooner.
    pub high_cut_hz: f32,
    /// Leaves out what is below.
    pub low_cut_hz: f32,
    /// How far it steps back while the voice is there, in dB.
    pub duck_db: f32,
}

impl Default for ReverbConfig {
    fn default() -> Self {
        Self {
            style: ReverbStyle::Plate,
            decay_s: 1.8,
            pre_delay_ms: 20.0,
            size: 50.0,
            high_cut_hz: 9000.0,
            low_cut_hz: 180.0,
            duck_db: 0.0,
        }
    }
}

impl ReverbConfig {
    pub fn validate(&self) -> Result<(), String> {
        check(&[
            ("reverb decayS", self.decay_s, 0.2, 12.0),
            (
                "reverb preDelayMs",
                self.pre_delay_ms,
                0.0,
                MAX_PRE_DELAY_MS,
            ),
            ("reverb size", self.size, 0.0, 100.0),
            ("reverb highCutHz", self.high_cut_hz, 1000.0, 20_000.0),
            ("reverb lowCutHz", self.low_cut_hz, 20.0, 1000.0),
            ("reverb duckDb", self.duck_db, 0.0, 24.0),
        ])
    }
}

/// What makes a style: lengths in milliseconds, with no common divisor to
/// speak of.
struct Shape {
    lines: [f32; LINES],
    smear: [[f32; 4]; 2],
    /// How strongly the burst itself is heard before the tail.
    early: f32,
    /// How far the lengths drift, in milliseconds.
    drift: f32,
}

impl Shape {
    const fn of(style: ReverbStyle) -> Self {
        match style {
            ReverbStyle::Plate => Self {
                lines: [
                    21.13, 24.71, 28.57, 33.19, 37.93, 42.61, 47.77, 53.39, 23.03, 26.87, 30.71,
                    35.51, 40.19, 45.07, 50.33, 56.81,
                ],
                smear: [[3.11, 4.73, 7.93, 11.27], [3.67, 5.29, 7.13, 12.11]],
                early: 0.55,
                drift: 0.16,
            },
            ReverbStyle::Hall => Self {
                lines: [
                    41.27, 47.83, 54.11, 60.89, 67.43, 74.77, 82.31, 89.93, 44.53, 51.07, 57.73,
                    63.97, 70.99, 78.49, 86.17, 94.03,
                ],
                smear: [[4.91, 7.57, 11.83, 17.41], [5.63, 8.23, 12.97, 16.33]],
                early: 0.25,
                drift: 0.24,
            },
            ReverbStyle::Room => Self {
                lines: [
                    9.17, 11.39, 13.61, 16.27, 18.79, 21.83, 24.47, 27.89, 10.27, 12.53, 14.89,
                    17.57, 20.23, 23.17, 26.11, 29.63,
                ],
                smear: [[1.87, 2.83, 4.79, 6.71], [2.21, 3.19, 4.31, 7.27]],
                early: 0.7,
                drift: 0.09,
            },
        }
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    style: ReverbStyle,
    pre_delay: f32,
    lengths: [f32; LINES],
    /// What each line keeps per pass, and the pole that takes the highs.
    keep: [f32; LINES],
    pole: [f32; LINES],
    /// Brings the tail to about the level of the voice.
    level: f32,
    low_cut: Filter,
    high_cut: Filter,
    duck_db: f32,
}

impl Settings {
    pub fn new(config: &ReverbConfig, rate: u32) -> Self {
        let rate = rate as f32;
        let shape = Shape::of(config.style);
        let stretch = SIZE[0] + (SIZE[1] - SIZE[0]) * config.size / 100.0;
        // From 1 to 20 kHz the highs last a tenth to seven tenths as long.
        let bright = ((config.high_cut_hz / 1000.0).ln() / 20f32.ln()).clamp(0.0, 1.0);
        let highs = 0.1 + 0.6 * bright;
        let mut keep = [0.0; LINES];
        let mut pole = [0.0; LINES];
        for (index, ms) in shape.lines.iter().enumerate() {
            let seconds = ms * stretch / 1000.0;
            let low = 10f32.powf(-3.0 * seconds / config.decay_s);
            let high = 10f32.powf(-3.0 * seconds / (config.decay_s * highs));
            let ratio = high / low;
            keep[index] = low;
            pole[index] = (1.0 - ratio) / (1.0 + ratio);
        }
        let kept = keep.iter().map(|keep| keep * keep).sum::<f32>() / LINES as f32;
        Self {
            style: config.style,
            pre_delay: config.pre_delay_ms * rate / 1000.0,
            lengths: shape.lines.map(|ms| ms * stretch * rate / 1000.0),
            keep,
            pole,
            level: (1.0 - kept).sqrt() * 1.35,
            low_cut: Filter::low_cut(config.low_cut_hz, rate),
            high_cut: Filter::high_cut(config.high_cut_hz, rate),
            duck_db: config.duck_db,
        }
    }
}

/// Lets every frequency through and spreads it in time.
#[derive(Clone)]
struct Smear {
    ring: Ring,
    delay: usize,
}

impl Smear {
    #[inline(always)]
    fn run(&mut self, at: usize, x: f32, gain: f32) -> f32 {
        let old = self.ring.get(at.wrapping_sub(self.delay));
        let kept = x - gain * old;
        self.ring.put(at, kept);
        old + gain * kept
    }
}

#[derive(Clone)]
pub struct Reverb {
    settings: Settings,
    rate: f32,
    at: usize,
    pre: [Ring; 2],
    /// The pre-delay now, and the one it fades to.
    pre_delay: usize,
    pre_fade: f32,
    pre_next: usize,
    smear: [[Smear; 4]; 2],
    lines: [Ring; LINES],
    /// Lengths before the drift, on their way to the settings'.
    lengths: [f32; LINES],
    /// Where each line reads now.
    reads: [f32; LINES],
    damped: [f32; LINES],
    phase: [f32; LINES],
    level: f32,
    /// 1 unless the style is changing: down to 0, over to the new, and back.
    shown: f32,
    changing: bool,
    mono: MonoLows,
    duck: Ducker,
}

const SMEAR_GAINS: [f32; 4] = [0.72, 0.7, 0.62, 0.58];
/// How fast each length drifts, in Hz.
const DRIFT_HZ: [f32; LINES] = [
    0.31, 0.43, 0.37, 0.59, 0.47, 0.71, 0.53, 0.83, 0.67, 0.41, 0.79, 0.35, 0.61, 0.49, 0.89, 0.55,
];

impl Reverb {
    pub fn new(settings: &Settings, rate: u32) -> Self {
        let rate = rate as f32;
        let frames = |ms: f32| ms * rate / 1000.0;
        // Every style fits, so changing it never needs memory.
        let hall = Shape::of(ReverbStyle::Hall);
        let mut reverb = Self {
            settings: *settings,
            rate,
            at: 0,
            pre: std::array::from_fn(|_| Ring::new(frames(MAX_PRE_DELAY_MS))),
            pre_delay: settings.pre_delay as usize,
            pre_fade: 1.0,
            pre_next: settings.pre_delay as usize,
            smear: std::array::from_fn(|side| {
                std::array::from_fn(|index| Smear {
                    ring: Ring::new(frames(hall.smear[side][index])),
                    delay: 1,
                })
            }),
            lines: std::array::from_fn(|index| {
                Ring::new(frames(hall.lines[index] * SIZE[1] + 2.0 * hall.drift))
            }),
            lengths: settings.lengths,
            reads: settings.lengths,
            damped: [0.0; LINES],
            phase: std::array::from_fn(|index| index as f32 / LINES as f32 * TAU),
            level: settings.level,
            shown: 1.0,
            changing: false,
            mono: MonoLows::new(rate),
            duck: Ducker::new(settings.duck_db, rate),
        };
        reverb.take_style();
        reverb
    }

    fn take_style(&mut self) {
        let shape = Shape::of(self.settings.style);
        for (side, lengths) in self.smear.iter_mut().zip(shape.smear) {
            for (smear, ms) in side.iter_mut().zip(lengths) {
                smear.delay = ((ms * self.rate / 1000.0) as usize).max(1);
            }
        }
        self.lengths = self.settings.lengths;
        self.level = self.settings.level;
        self.changing = false;
    }

    pub fn set(&mut self, settings: &Settings) {
        self.changing |= settings.style != self.settings.style;
        let (low, high) = (self.settings.low_cut, self.settings.high_cut);
        self.settings = *settings;
        // The filters live in the settings; theirs keep ringing.
        self.settings.low_cut = low;
        self.settings.low_cut.retune(&settings.low_cut);
        self.settings.high_cut = high;
        self.settings.high_cut.retune(&settings.high_cut);
        self.duck.set(settings.duck_db);
    }

    /// Replaces the voice in `wet` with its reverb; `key` ducks it.
    pub fn process(&mut self, wet: &mut [f32], key: &[f32]) {
        for chunk in wet.chunks_mut(STEP * 2) {
            self.process_step(chunk);
        }
        self.settings.low_cut.settle();
        self.settings.high_cut.settle();
        self.mono.settle();
        for damped in &mut self.damped {
            if damped.abs() < 1e-18 {
                *damped = 0.0;
            }
        }
        self.duck.run(wet, key);
    }

    fn process_step(&mut self, chunk: &mut [f32]) {
        let frames = (chunk.len() / 2) as f32;
        // Where the lines read at the end of this step.
        let shape = Shape::of(self.settings.style);
        let drift = shape.drift * self.rate / 1000.0;
        // A new size arrives over about a tenth of a second.
        let glide = 1.0 - (-frames / (0.1 * self.rate)).exp();
        let mut steps = [0.0; LINES];
        for index in 0..LINES {
            if !self.changing {
                self.lengths[index] += (self.settings.lengths[index] - self.lengths[index]) * glide;
            }
            self.phase[index] =
                (self.phase[index] + TAU * DRIFT_HZ[index] * frames / self.rate) % TAU;
            let target = self.lengths[index] + drift * (1.0 + self.phase[index].sin());
            steps[index] = (target - self.reads[index]) / frames;
        }
        self.level += (self.settings.level - self.level) * glide;
        let turn = 1000.0 / (SWAP_MS * self.rate);
        let fade = 1000.0 / (30.0 * self.rate);
        if self.pre_fade >= 1.0 {
            self.pre_delay = self.pre_next;
            self.pre_next = self.settings.pre_delay as usize;
            self.pre_fade = if self.pre_next == self.pre_delay {
                1.0
            } else {
                0.0
            };
        }
        let spread = (1.0 / LINES as f32).sqrt();

        for frame in chunk.as_chunks_mut::<2>().0 {
            let at = self.at;
            let input = self.settings.low_cut.run(*frame);
            let input = self.settings.high_cut.run(input);
            let mut burst = [0.0; 2];
            for side in 0..2 {
                self.pre[side].put(at, input[side]);
                let mut x = self.pre[side].get(at.wrapping_sub(self.pre_delay));
                if self.pre_fade < 1.0 {
                    let next = self.pre[side].get(at.wrapping_sub(self.pre_next));
                    x += (next - x) * self.pre_fade;
                }
                for (smear, gain) in self.smear[side].iter_mut().zip(SMEAR_GAINS) {
                    x = smear.run(at, x, gain);
                }
                burst[side] = x;
            }
            if self.pre_fade < 1.0 {
                self.pre_fade = (self.pre_fade + fade).min(1.0);
            }

            let mut out = [0.0; LINES];
            for index in 0..LINES {
                self.reads[index] += steps[index];
                out[index] = self.lines[index].read(at, self.reads[index]);
            }
            let mut back = [0.0; LINES];
            for index in 0..LINES {
                let pole = self.settings.pole[index];
                self.damped[index] = out[index] + pole * (self.damped[index] - out[index]);
                back[index] = self.damped[index] * self.settings.keep[index];
            }
            hadamard(&mut back);
            for (index, line) in self.lines.iter_mut().enumerate() {
                // Each side feeds half of the lines.
                let sign = if index % 4 < 2 { 1.0 } else { -1.0 };
                line.put(at, back[index] * spread + sign * burst[index % 2]);
            }
            // Two rows of the same matrix: nothing in common between the sides.
            let (mut left, mut right) = (0.0, 0.0);
            for four in out.as_chunks::<4>().0 {
                let (near, far) = (four[0] - four[2], four[1] - four[3]);
                left += near + far;
                right += near - far;
            }

            if self.changing {
                self.shown -= turn;
                if self.shown <= 0.0 {
                    self.shown = 0.0;
                    self.take_style();
                    // The drift of the new lengths takes over at the next step.
                    self.reads = self.lengths;
                    steps = [0.0; LINES];
                }
            } else if self.shown < 1.0 {
                self.shown = (self.shown + turn).min(1.0);
            }
            let tail = self.level * spread;
            let early = shape.early * 0.7;
            *frame = self.mono.run([
                (left * tail + burst[0] * early) * self.shown,
                (right * tail + burst[1] * early) * self.shown,
            ]);
            self.at = at.wrapping_add(1);
        }
    }
}

/// Mixes the lines into each other: every one goes into every other. Without
/// the factor of 1/√16 that keeps the energy.
#[inline(always)]
fn hadamard(x: &mut [f32; LINES]) {
    for half in [8, 4, 2, 1] {
        for block in (0..LINES).step_by(half * 2) {
            for index in block..block + half {
                let (a, b) = (x[index], x[index + half]);
                x[index] = a + b;
                x[index + half] = a - b;
            }
        }
    }
}
