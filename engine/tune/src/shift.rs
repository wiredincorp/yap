//! Moves the voice to another pitch while staying as close to now as possible.
//!
//! The sound goes into a ring that is read a little faster or slower than it
//! is written. Whenever the reading gets too close or a period too late, it
//! jumps by exactly one period of the voice and fades over, so what is played
//! is between nothing and one period old.

use std::f64::consts::PI;

/// Samples on each side of the read position that shape one read sample.
const SIDE: usize = 6;
const TAPS: usize = SIDE * 2;
/// Read positions between two samples; what lies between is interpolated.
const PHASES: usize = 256;
/// The least it stays behind, in samples: what one read needs ahead of it.
pub const CLOSEST: f64 = SIDE as f64;
/// The longest a fade between two reads takes, in seconds.
const FADE: f64 = 0.004;
/// The same when the voice has no pitch and the reading catches up.
const CATCH_UP: f64 = 0.0025;
/// The ring in seconds: the longest period, the most it may be late and a rest.
const RING: f64 = 0.05;

type Shape = [f32; TAPS];

pub struct Shifter {
    ring: Box<[[f32; 2]]>,
    written: usize,
    shapes: Box<[Shape]>,
    rate: f64,
    /// Where it is at rest, in samples behind the newest one.
    middle: f64,
    /// How many samples behind the newest one it reads.
    delay: f64,
    /// The read it is leaving, and the samples left of the fade.
    leaving: f64,
    fading: usize,
    fade: f32,
}

/// A sinc in a Kaiser-like window, for every read position between two samples.
fn shapes() -> Box<[Shape]> {
    (0..=PHASES)
        .map(|phase| {
            let part = phase as f64 / PHASES as f64;
            let mut shape = [0.0f64; TAPS];
            for (tap, value) in shape.iter_mut().enumerate() {
                let x = tap as f64 - (SIDE as f64 - 1.0) - part;
                let sinc = if x.abs() < 1e-9 {
                    1.0
                } else {
                    (PI * x).sin() / (PI * x)
                };
                let edge = (x / SIDE as f64).abs().min(1.0);
                let window = 0.42 + 0.5 * (PI * edge).cos() + 0.08 * (2.0 * PI * edge).cos();
                *value = sinc * window;
            }
            let sum: f64 = shape.iter().sum();
            shape.map(|value| (value / sum) as f32)
        })
        .collect()
}

impl Shifter {
    /// Reads as close to now as it can, and up to a period behind that. With
    /// `middle` it stays half a period on either side of that delay instead.
    pub fn new(sample_rate: f64, middle: Option<f64>) -> Self {
        let middle = middle.unwrap_or(CLOSEST);
        let frames = ((RING * sample_rate) as usize).next_power_of_two();
        Self {
            ring: vec![[0.0; 2]; frames].into_boxed_slice(),
            written: 0,
            shapes: shapes(),
            rate: sample_rate,
            middle,
            delay: middle,
            leaving: middle,
            fading: 0,
            fade: 1.0,
        }
    }

    /// How late the sound is now, in samples.
    pub fn delay(&self) -> f64 {
        self.delay
    }

    #[inline]
    fn read(&self, delay: f64) -> [f32; 2] {
        let whole = delay.ceil();
        let part = (whole - delay) * PHASES as f64;
        let phase = part as usize;
        let rest = (part - phase as f64) as f32;
        let mask = self.ring.len() - 1;
        // `written` is one past the newest sample.
        let start = self.written.wrapping_sub(whole as usize + SIDE);
        let mut sum = [0.0f32; 2];
        let (a, b) = (
            &self.shapes[phase],
            &self.shapes[phase + usize::from(rest > 0.0)],
        );
        for tap in 0..TAPS {
            let gain = a[tap] + (b[tap] - a[tap]) * rest;
            let frame = self.ring[start.wrapping_add(tap) & mask];
            sum[0] += frame[0] * gain;
            sum[1] += frame[1] * gain;
        }
        sum
    }

    fn jump(&mut self, to: f64, seconds: f64) {
        self.leaving = self.delay;
        self.delay = to;
        self.fading = ((seconds * self.rate) as usize).max(1);
        self.fade = 1.0 / self.fading as f32;
    }

    /// Plays the next sample at `ratio` times the pitch. `period` is the
    /// voice's own, in samples, or `None` while it has no pitch.
    #[inline]
    pub fn run(&mut self, frame: [f32; 2], ratio: f64, period: Option<f64>) -> [f32; 2] {
        let mask = self.ring.len() - 1;
        self.ring[self.written & mask] = frame;
        self.written = self.written.wrapping_add(1);
        let drift = 1.0 - ratio;
        if self.fading == 0 {
            match period {
                Some(period) => {
                    let fade = (0.5 * period / self.rate).min(FADE);
                    let closest = (self.middle - 0.5 * period).max(CLOSEST);
                    // A read that is left keeps moving until its fade ends.
                    let used = (ratio - 1.0).max(0.0) * (fade * self.rate + 1.0);
                    if drift < 0.0 && self.delay + drift < closest + used {
                        self.jump(self.delay + period, fade);
                    } else if self.delay >= closest + used + period {
                        self.jump(self.delay - period, fade);
                    }
                }
                // Nothing to line up with, and nothing to wait for.
                None if self.delay != self.middle => self.jump(self.middle, CATCH_UP),
                None => {}
            }
        }
        self.delay = (self.delay + drift).max(CLOSEST);
        let new = self.read(self.delay);
        if self.fading == 0 {
            return new;
        }
        self.leaving = (self.leaving + drift).max(CLOSEST);
        let old = self.read(self.leaving);
        let share = self.fading as f32 * self.fade;
        self.fading -= 1;
        [
            new[0] + (old[0] - new[0]) * share,
            new[1] + (old[1] - new[1]) * share,
        ]
    }
}
