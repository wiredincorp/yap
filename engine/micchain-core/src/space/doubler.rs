//! The doubler: two more takes of the voice, one a little sharp and early, the
//! other a little flat and late, to either side of it.
//!
//! Each is moved by a few cents (hundredths of a semitone) with the pitch
//! effect's shifter, which splices at whole periods of the voice, so a held
//! note stays smooth where a plain moving delay would warble. The lows stay
//! out of it: doubled, they would hollow out the middle.

use super::filter::Filter;
use super::{Ring, check};
use crate::chain::MAX_BLOCK_FRAMES;
use crate::pitch::PitchShifter;
use serde::{Deserialize, Serialize};
use std::f32::consts::FRAC_PI_4;

pub const MAX_CENTS: f32 = 25.0;
const MAX_SPACING_MS: f32 = 40.0;
/// The late take is this many times as late as the early one.
const LATER: f32 = 1.45;

/// The settings of a doubler.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DoublerConfig {
    /// How far the takes are out of tune, one up and one down.
    pub cents: f32,
    /// How late the first of them is, in milliseconds.
    pub spacing_ms: f32,
    /// How far apart they stand, in percent; 0 is in the middle.
    pub width: f32,
    /// Leaves out what is below.
    pub low_cut_hz: f32,
}

impl Default for DoublerConfig {
    fn default() -> Self {
        Self {
            cents: 8.0,
            spacing_ms: 14.0,
            width: 100.0,
            low_cut_hz: 200.0,
        }
    }
}

impl DoublerConfig {
    pub fn validate(&self) -> Result<(), String> {
        check(&[
            ("doubler cents", self.cents, 0.0, MAX_CENTS),
            ("doubler spacingMs", self.spacing_ms, 9.0, MAX_SPACING_MS),
            ("doubler width", self.width, 0.0, 100.0),
            ("doubler lowCutHz", self.low_cut_hz, 20.0, 1000.0),
        ])
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    semitones: f32,
    /// How late each take is, in frames.
    late: [f32; 2],
    near: f32,
    far: f32,
    low_cut: Filter,
}

impl Settings {
    pub fn new(config: &DoublerConfig, rate: u32) -> Self {
        let frames = |ms: f32| ms * rate as f32 / 1000.0;
        let angle = (1.0 - config.width / 100.0) * FRAC_PI_4;
        Self {
            semitones: config.cents / 100.0,
            late: [
                frames(config.spacing_ms),
                frames(config.spacing_ms * LATER),
            ],
            near: angle.cos(),
            far: angle.sin(),
            low_cut: Filter::low_cut(config.low_cut_hz, rate as f32),
        }
    }
}

#[derive(Clone)]
struct Take {
    shifter: PitchShifter,
    ring: Ring,
    /// How late it is beyond what the shifter itself holds back.
    wait: f32,
    buffer: Box<[f64; MAX_BLOCK_FRAMES]>,
}

#[derive(Clone)]
pub struct Doubler {
    settings: Settings,
    glide: f32,
    at: usize,
    takes: [Take; 2],
    unused: Box<[f64; MAX_BLOCK_FRAMES]>,
    near: f32,
    far: f32,
}

impl Doubler {
    pub fn new(settings: &Settings, rate: u32) -> Self {
        let own = |shifter: &PitchShifter| shifter.typical_delay() as f32;
        let take = |index: usize| {
            let sign = if index == 0 { 1.0 } else { -1.0 };
            let shifter = PitchShifter::new(sign * settings.semitones, rate);
            Take {
                wait: (settings.late[index] - own(&shifter)).max(2.0),
                shifter,
                ring: Ring::new(MAX_SPACING_MS * LATER * rate as f32 / 1000.0),
                buffer: Box::new([0.0; MAX_BLOCK_FRAMES]),
            }
        };
        Self {
            settings: *settings,
            glide: 1.0 / (0.08 * rate as f32),
            at: 0,
            takes: std::array::from_fn(take),
            unused: Box::new([0.0; MAX_BLOCK_FRAMES]),
            near: settings.near,
            far: settings.far,
        }
    }

    pub fn set(&mut self, settings: &Settings) {
        if settings.semitones != self.settings.semitones {
            for (take, sign) in self.takes.iter_mut().zip([1.0, -1.0]) {
                take.shifter.retune(sign * settings.semitones);
            }
        }
        let low = self.settings.low_cut;
        self.settings = *settings;
        self.settings.low_cut = low;
        self.settings.low_cut.retune(&settings.low_cut);
    }

    /// Replaces the voice in `wet` with the two takes.
    pub fn process(&mut self, wet: &mut [f32]) {
        let frames = wet.len() / 2;
        for (index, frame) in wet.as_chunks::<2>().0.iter().enumerate() {
            let middle = 0.5 * (frame[0] + frame[1]);
            let [middle, _] = self.settings.low_cut.run([middle, 0.0]);
            for take in &mut self.takes {
                take.buffer[index] = f64::from(middle);
            }
        }
        self.settings.low_cut.settle();
        let glide = 1.0 - (-(frames as f32) * self.glide).exp();
        for (take, late) in self.takes.iter_mut().zip(self.settings.late) {
            // The shifter works on two sides; the other one is silent.
            self.unused[..frames].fill(0.0);
            take.shifter
                .process(&mut take.buffer[..frames], &mut self.unused[..frames]);
            let target = (late - take.shifter.typical_delay() as f32).max(2.0);
            let step = (target - take.wait) * glide / frames.max(1) as f32;
            for (index, sample) in take.buffer[..frames].iter_mut().enumerate() {
                let at = self.at.wrapping_add(index);
                take.ring.put(at, *sample as f32);
                take.wait += step;
                *sample = f64::from(take.ring.read(at, take.wait));
            }
        }
        self.at = self.at.wrapping_add(frames);
        let steps = [
            (self.settings.near - self.near) * glide / frames.max(1) as f32,
            (self.settings.far - self.far) * glide / frames.max(1) as f32,
        ];
        let [early, late] = &self.takes;
        for (index, frame) in wet.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            self.near += steps[0];
            self.far += steps[1];
            let (a, b) = (early.buffer[index] as f32, late.buffer[index] as f32);
            *frame = [
                a * self.near + b * self.far,
                b * self.near + a * self.far,
            ];
        }
    }
}
