//! Saturation: rounds off peaks and adds harmonics, from a hint of warmth to
//! open drive.
//!
//! Every style bends the signal with the same curve, x / √(1 + x²). A bent
//! signal has harmonics above what the sample rate can hold, and they fold
//! back as tones that have nothing to do with the voice. So the curve is not
//! applied sample by sample: each output is the curve's average over the line
//! between two samples (first-order antiderivative antialiasing), which this
//! curve has in a closed form that never divides by a small difference. The
//! average dulls the top a little, and a one-pole filter gives it back. That
//! costs a sixth of a sample of delay and no buffer.
//!
//! The output is levelled: whatever the drive, a voice comes out about as
//! loud as it went in.

use crate::space::check;
use serde::{Deserialize, Serialize};
use yap_eq_design::{EqShape, Section};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SaturationStyle {
    /// Leans to one side, for the even harmonics that sound warm.
    #[default]
    Tube,
    /// Even-handed and partly clean: glue rather than grit.
    Console,
    /// The highs give way first, as on tape.
    Tape,
    /// Leaves the voice alone and adds harmonics to its highs.
    Exciter,
}

/// The settings of a saturation effect.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SaturationConfig {
    pub style: SaturationStyle,
    pub drive_db: f32,
    /// Exciter only: the highs start here.
    pub focus_hz: f32,
}

impl Default for SaturationConfig {
    fn default() -> Self {
        Self {
            style: SaturationStyle::Tube,
            drive_db: 9.0,
            focus_hz: 3500.0,
        }
    }
}

impl SaturationConfig {
    pub fn validate(&self) -> Result<(), String> {
        check(&[
            ("saturation driveDb", self.drive_db, 0.0, 36.0),
            ("saturation focusHz", self.focus_hz, 1000.0, 10_000.0),
        ])
    }
}

/// The curve's average between two samples, for wet paths in `f32`.
#[inline(always)]
pub(crate) fn soft_clip(x: f32, before: f32) -> f32 {
    (x + before) / ((1.0 + x * x).sqrt() + (1.0 + before * before).sqrt())
}

#[inline(always)]
fn curve(x: f64) -> f64 {
    x / (1.0 + x * x).sqrt()
}

/// The curve's average between two samples: F(x) = √(1 + x²) is its integral,
/// and (F(a) − F(b)) / (a − b) = (a + b) / (F(a) + F(b)).
#[inline(always)]
fn averaged(x: f64, before: f64) -> f64 {
    (x + before) / ((1.0 + x * x).sqrt() + (1.0 + before * before).sqrt())
}

/// How far a tube leans.
const LEAN: f64 = 0.42;
/// The driven share of a console; the rest stays clean.
const CONSOLE_SHARE: f64 = 0.7;
/// Tape: the highs above this are lifted by this much before the curve, and
/// lowered again after it.
const TAPE_HZ: f32 = 3000.0;
const TAPE_DB: f32 = 7.0;
/// How much of the driven highs an exciter adds.
const EXCITED: f64 = 0.6;
/// The filter that gives back what averaging takes from the top.
const GIVE_BACK: f64 = 0.5;
/// The levels the output is matched at, in dB: a voice, and its highs.
const VOICE_DB: f64 = -20.0;
const HIGHS_DB: f64 = -36.0;

#[derive(Clone, Copy)]
struct Shelf {
    section: Section,
    z: [[f64; 2]; 2],
}

impl Shelf {
    fn new(shape: EqShape, hz: f32, gain_db: f32, rate: f64) -> Self {
        Self {
            section: Section::design(shape, hz, gain_db, std::f32::consts::FRAC_1_SQRT_2, rate),
            z: [[0.0; 2]; 2],
        }
    }

    #[inline(always)]
    fn run(&mut self, side: usize, x: f64) -> f64 {
        let (b, a) = (&self.section.b, &self.section.a);
        let z = &mut self.z[side];
        let y = b[0] * x + z[0];
        z[0] = b[1] * x - a[0] * y + z[1];
        z[1] = b[2] * x - a[1] * y;
        y
    }

    fn settle(&mut self) {
        for z in self.z.iter_mut().flatten() {
            if z.abs() < 1e-25 {
                *z = 0.0;
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Saturator {
    style: SaturationStyle,
    push: f64,
    level: f64,
    before: [f64; 2],
    given_back: [f64; 2],
    /// What a filter around the curve does: the exciter's band, or tape's lift.
    first: Shelf,
    /// Tape's fall, or what takes a tube's offset out.
    last: Shelf,
}

impl Saturator {
    pub fn new(config: &SaturationConfig, output_db: f32, sample_rate: u32) -> Self {
        let rate = f64::from(sample_rate);
        let push = 10f64.powf(f64::from(config.drive_db) / 20.0);
        let (first, last) = match config.style {
            SaturationStyle::Exciter => (
                Shelf::new(EqShape::LowCut, config.focus_hz, 0.0, rate),
                Shelf::new(EqShape::LowCut, 20.0, 0.0, rate),
            ),
            SaturationStyle::Tape => (
                Shelf::new(EqShape::HighShelf, TAPE_HZ, TAPE_DB, rate),
                Shelf::new(EqShape::HighShelf, TAPE_HZ, -TAPE_DB, rate),
            ),
            _ => (
                Shelf::new(EqShape::Bell, 1000.0, 0.0, rate),
                Shelf::new(EqShape::LowCut, 8.0, 0.0, rate),
            ),
        };
        let mut saturator = Self {
            style: config.style,
            push,
            level: matched(config.style, push) * 10f64.powf(f64::from(output_db) / 20.0),
            before: [0.0; 2],
            given_back: [0.0; 2],
            first,
            last,
        };
        if matches!(
            config.style,
            SaturationStyle::Tube | SaturationStyle::Exciter
        ) {
            // As if there had been silence for a while. From nothing, the lean
            // would arrive as a thump.
            let rest = curve(LEAN);
            saturator.before = [LEAN; 2];
            saturator.given_back = [rest; 2];
            let b = saturator.last.section.b;
            saturator.last.z = [[(b[1] + b[2]) * rest, b[2] * rest]; 2];
        }
        saturator
    }

    /// Goes on with the sound another one has heard.
    pub fn keep_history(&mut self, old: &Self) {
        if self.style != old.style {
            return;
        }
        self.before = old.before;
        self.given_back = old.given_back;
        self.first.z = old.first.z;
        self.last.z = old.last.z;
    }

    pub fn process(&mut self, left: &mut [f64], right: &mut [f64]) {
        for (side, samples) in [left, right].into_iter().enumerate() {
            match self.style {
                SaturationStyle::Tube => {
                    for sample in samples {
                        let bent = self.bend(side, *sample * self.push + LEAN);
                        *sample = self.last.run(side, bent) * self.level;
                    }
                }
                SaturationStyle::Console => {
                    for sample in samples {
                        let x = *sample * self.push;
                        let bent = self.bend(side, x);
                        *sample = (CONSOLE_SHARE * bent + (1.0 - CONSOLE_SHARE) * x) * self.level;
                    }
                }
                SaturationStyle::Tape => {
                    for sample in samples {
                        let x = self.first.run(side, *sample * self.push);
                        let bent = self.bend(side, x);
                        *sample = self.last.run(side, bent) * self.level;
                    }
                }
                SaturationStyle::Exciter => {
                    for sample in samples {
                        let highs = self.first.run(side, *sample) * self.push;
                        let bent = self.bend(side, highs + LEAN);
                        *sample += self.last.run(side, bent) * self.level * EXCITED;
                    }
                }
            }
        }
        self.first.settle();
        self.last.settle();
    }

    #[inline(always)]
    fn bend(&mut self, side: usize, x: f64) -> f64 {
        let y = averaged(x, self.before[side]);
        self.before[side] = x;
        let y = (1.0 + GIVE_BACK) * y - GIVE_BACK * self.given_back[side];
        self.given_back[side] = if y.abs() < 1e-25 { 0.0 } else { y };
        y
    }
}

/// The gain after the curve that keeps a voice as loud as it was. A voice's
/// samples are close to a Laplace distribution, which is sampled here.
fn matched(style: SaturationStyle, push: f64) -> f64 {
    const POINTS: usize = 256;
    let db = match style {
        SaturationStyle::Exciter => HIGHS_DB,
        _ => VOICE_DB,
    };
    let rms = 10f64.powf(db / 20.0);
    let (mut sum, mut square, mut before) = (0.0, 0.0, 0.0);
    for index in 0..POINTS {
        let share = (index as f64 + 0.5) / POINTS as f64;
        let size = -rms / std::f64::consts::SQRT_2 * (1.0 - share).ln();
        for x in [size, -size] {
            let y = match style {
                SaturationStyle::Tube | SaturationStyle::Exciter => curve(x * push + LEAN),
                SaturationStyle::Console => {
                    CONSOLE_SHARE * curve(x * push) + (1.0 - CONSOLE_SHARE) * x * push
                }
                SaturationStyle::Tape => curve(x * push),
            };
            sum += y;
            square += y * y;
            before += x * x;
        }
    }
    let count = (2 * POINTS) as f64;
    // What stays the same all the time is filtered out and not heard.
    let after = (square / count - (sum / count).powi(2)).max(1e-30);
    (before / count / after).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const RATE: u32 = 48_000;
    const STYLES: [SaturationStyle; 4] = [
        SaturationStyle::Tube,
        SaturationStyle::Console,
        SaturationStyle::Tape,
        SaturationStyle::Exciter,
    ];

    fn run(style: SaturationStyle, drive_db: f32, input: &[f64]) -> Vec<f64> {
        let config = SaturationConfig {
            style,
            drive_db,
            ..Default::default()
        };
        let mut saturator = Saturator::new(&config, 0.0, RATE);
        let (mut left, mut right) = (input.to_vec(), input.to_vec());
        for (l, r) in left.chunks_mut(480).zip(right.chunks_mut(480)) {
            saturator.process(l, r);
        }
        assert_eq!(left, right);
        left
    }

    fn rms(x: &[f64]) -> f64 {
        (x.iter().map(|x| x * x).sum::<f64>() / x.len() as f64).sqrt()
    }

    /// A stand-in for a voice: noise with a Laplace distribution and most of
    /// its energy low.
    fn voice(frames: usize, db: f64) -> Vec<f64> {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut low = 0.0;
        let mut out: Vec<f64> = (0..frames)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let u = (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
                let x = -u.signum() * (1.0 - 2.0 * u.abs()).max(1e-12).ln();
                low += 0.12 * (x - low);
                low
            })
            .collect();
        let gain = 10f64.powf(db / 20.0) / rms(&out);
        out.iter_mut().for_each(|x| *x *= gain);
        out
    }

    /// The level of one frequency in dB, over a whole number of its periods.
    fn level_at(x: &[f64], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (index, x) in x.iter().enumerate() {
            let (sin, cos) = (TAU * hz * index as f64 / f64::from(RATE)).sin_cos();
            re += x * cos;
            im += x * sin;
        }
        20.0 * (2.0 * (re * re + im * im).sqrt() / x.len() as f64)
            .max(1e-12)
            .log10()
    }

    #[test]
    fn driving_harder_does_not_get_louder() {
        for db in [-26.0, -20.0, -14.0] {
            let input = voice(48_000, db);
            for style in STYLES {
                for drive in [0.0, 6.0, 12.0, 24.0] {
                    let out = run(style, drive, &input);
                    let change = 20.0 * (rms(&out) / rms(&input)).log10();
                    // Driven hard, every voice comes out at the level it is
                    // matched at, however loud it went in.
                    let room = 1.5 + (db + 20.0).abs();
                    assert!(
                        change.abs() < room,
                        "{style:?} at {drive} dB and {db} dB: {change:+.2} dB"
                    );
                }
            }
        }
    }

    #[test]
    fn what_folds_back_stays_far_below_the_voice() {
        // 1 s, so every whole frequency has a whole number of periods.
        let mut worst = [-200.0f64; 2];
        for style in STYLES {
            for (which, hz, db, drive) in [(0, 1187.0, -12.0, 12.0), (1, 4973.0, -24.0, 18.0)] {
                let gain = 10f64.powf(db / 20.0) * std::f64::consts::SQRT_2;
                let input: Vec<f64> = (0..2 * RATE as usize)
                    .map(|i| gain * (TAU * hz * i as f64 / f64::from(RATE)).sin())
                    .collect();
                let out = &run(style, drive, &input)[RATE as usize..];
                let voice = level_at(out, hz);
                for harmonic in 2..40 {
                    let real = hz * f64::from(harmonic);
                    if real < f64::from(RATE) / 2.0 {
                        continue;
                    }
                    let folded = real % f64::from(RATE);
                    let folded = folded.min(f64::from(RATE) - folded);
                    let level = level_at(out, folded) - voice;
                    // Above 20 kHz nobody hears it.
                    if folded < 20_000.0 && level > worst[which] {
                        worst[which] = level;
                    }
                }
            }
        }
        println!(
            "folded back: {:.1} dB at 1.2 kHz, {:.1} dB at 5 kHz",
            worst[0], worst[1]
        );
        assert!(worst[0] < -70.0, "{worst:?}");
        assert!(worst[1] < -50.0, "{worst:?}");
    }

    #[test]
    fn a_quiet_voice_keeps_its_tone() {
        // Far below the curve every frequency passes alike.
        for style in STYLES {
            let level = |hz: f64| {
                let input: Vec<f64> = (0..2 * RATE as usize)
                    .map(|i| 1e-4 * (TAU * hz * i as f64 / f64::from(RATE)).sin())
                    .collect();
                level_at(&run(style, 0.0, &input)[RATE as usize..], hz)
            };
            let middle = level(1000.0);
            for hz in [100.0, 300.0, 2000.0, 5000.0, 10_000.0, 14_000.0] {
                let off = level(hz) - middle;
                let room = if style == SaturationStyle::Exciter {
                    // It lifts the highs; that is what it is for.
                    7.0
                } else {
                    1.0
                };
                assert!(off.abs() < room, "{style:?} at {hz} Hz: {off:+.2} dB");
            }
        }
    }

    #[test]
    fn silence_stays_silent_from_the_first_sample() {
        for style in STYLES {
            let out = run(style, 18.0, &[0.0; 4800]);
            let peak = out.iter().fold(0.0f64, |peak, x| peak.max(x.abs()));
            assert!(peak < 1e-9, "{style:?}: {peak}");
        }
    }

    #[test]
    fn it_leaves_no_offset() {
        let input = voice(96_000, -14.0);
        let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len() as f64;
        for style in STYLES {
            let out = &run(style, 18.0, &input)[48_000..];
            // The noise has a mean of its own.
            let offset = mean(out) - mean(&input[48_000..]);
            assert!(offset.abs() < 0.003, "{style:?}: {offset}");
        }
    }
}
