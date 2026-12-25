//! The delay: a single slap, repeating echoes, or echoes that jump from side
//! to side, at a set time or in step with a tempo.
//!
//! What goes round the loop is filtered and gently driven each time, so
//! repeats grow darker and thicker like those of a tape machine and can never
//! run away.

use super::duck::Ducker;
use super::filter::{Filter, MonoLows};
use super::{Ring, check};
use crate::saturation::soft_clip;
use serde::{Deserialize, Serialize};

pub const MAX_TIME_MS: f32 = 2000.0;
/// How long it fades from one time to another.
const FADE_MS: f32 = 40.0;
/// How quickly a throw opens and closes.
const THROW_MS: f32 = 12.0;
/// How far echoes that change sides are apart: fully would leave one ear with
/// nothing.
const APART: f32 = 0.85;

/// The length of an echo in step with a tempo.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Note {
    /// No tempo: `time_ms` counts.
    #[default]
    Free,
    Half,
    Quarter,
    DottedEighth,
    Eighth,
    EighthTriplet,
    Sixteenth,
}

impl Note {
    /// Its length in quarter notes.
    fn beats(self) -> Option<f32> {
        Some(match self {
            Self::Free => return None,
            Self::Half => 2.0,
            Self::Quarter => 1.0,
            Self::DottedEighth => 0.75,
            Self::Eighth => 0.5,
            Self::EighthTriplet => 1.0 / 3.0,
            Self::Sixteenth => 0.25,
        })
    }
}

/// The settings of a delay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DelayConfig {
    /// The time between echoes without a tempo, in milliseconds.
    pub time_ms: f32,
    pub note: Note,
    /// Quarter notes a minute.
    pub bpm: f32,
    /// How much of each echo comes back as the next, in percent.
    pub feedback: f32,
    /// Echoes take turns on the left and the right.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ping_pong: bool,
    pub low_cut_hz: f32,
    pub high_cut_hz: f32,
    /// How hard the loop is driven, in percent.
    pub drive: f32,
    /// How far the echoes step back while the voice is there, in dB.
    pub duck_db: f32,
    /// Only what is said while `throwing` echoes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub throw: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub throwing: bool,
}

impl Default for DelayConfig {
    fn default() -> Self {
        Self {
            time_ms: 320.0,
            note: Note::Free,
            bpm: 120.0,
            feedback: 30.0,
            ping_pong: false,
            low_cut_hz: 200.0,
            high_cut_hz: 5000.0,
            drive: 20.0,
            duck_db: 6.0,
            throw: false,
            throwing: false,
        }
    }
}

impl DelayConfig {
    pub fn validate(&self) -> Result<(), String> {
        check(&[
            ("delay timeMs", self.time_ms, 10.0, MAX_TIME_MS),
            ("delay bpm", self.bpm, 40.0, 240.0),
            ("delay feedback", self.feedback, 0.0, 95.0),
            ("delay lowCutHz", self.low_cut_hz, 20.0, 1000.0),
            ("delay highCutHz", self.high_cut_hz, 1000.0, 20_000.0),
            ("delay drive", self.drive, 0.0, 100.0),
            ("delay duckDb", self.duck_db, 0.0, 24.0),
        ])
    }

    /// The time between echoes. A note too long for the delay is halved until
    /// it fits, which stays in step.
    pub fn echo_ms(&self) -> f32 {
        let Some(beats) = self.note.beats() else {
            return self.time_ms;
        };
        let mut ms = beats * 60_000.0 / self.bpm;
        while ms > MAX_TIME_MS {
            ms *= 0.5;
        }
        ms
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    delay: usize,
    feedback: f32,
    ping_pong: bool,
    low_cut: Filter,
    high_cut: Filter,
    drive: f32,
    duck_db: f32,
    open: bool,
}

impl Settings {
    pub fn new(config: &DelayConfig, rate: u32) -> Self {
        let rate = rate as f32;
        Self {
            delay: ((config.echo_ms() * rate / 1000.0) as usize).max(1),
            feedback: config.feedback / 100.0,
            ping_pong: config.ping_pong,
            low_cut: Filter::low_cut(config.low_cut_hz, rate),
            high_cut: Filter::high_cut(config.high_cut_hz, rate),
            drive: config.drive / 100.0,
            duck_db: config.duck_db,
            open: !config.throw || config.throwing,
        }
    }
}

#[derive(Clone)]
pub struct Delay {
    settings: Settings,
    at: usize,
    lines: [Ring; 2],
    /// The time now and, while `fade` is below 1, the one it fades to.
    delay: usize,
    next: usize,
    fade: f32,
    fade_step: f32,
    /// How open it is to the voice.
    open: f32,
    open_step: f32,
    /// How far the echoes change sides, and how much comes back; both glide.
    crossed: f32,
    feedback: f32,
    /// The driven signal one sample ago.
    before: [f32; 2],
    mono: MonoLows,
    duck: Ducker,
}

impl Delay {
    pub fn new(settings: &Settings, rate: u32) -> Self {
        let rate = rate as f32;
        Self {
            settings: *settings,
            at: 0,
            lines: std::array::from_fn(|_| Ring::new(MAX_TIME_MS * rate / 1000.0)),
            delay: settings.delay,
            next: settings.delay,
            fade: 1.0,
            fade_step: 1000.0 / (FADE_MS * rate),
            open: f32::from(u8::from(settings.open)),
            open_step: 1000.0 / (THROW_MS * rate),
            crossed: f32::from(u8::from(settings.ping_pong)),
            feedback: settings.feedback,
            before: [0.0; 2],
            mono: MonoLows::new(rate),
            duck: Ducker::new(settings.duck_db, rate),
        }
    }

    pub fn set(&mut self, settings: &Settings) {
        let (low, high) = (self.settings.low_cut, self.settings.high_cut);
        self.settings = *settings;
        self.settings.low_cut = low;
        self.settings.low_cut.retune(&settings.low_cut);
        self.settings.high_cut = high;
        self.settings.high_cut.retune(&settings.high_cut);
        self.duck.set(settings.duck_db);
    }

    /// Replaces the voice in `wet` with its echoes; `key` ducks them.
    pub fn process(&mut self, wet: &mut [f32], key: &[f32]) {
        let frames = (wet.len() / 2).max(1) as f32;
        let crossed = f32::from(u8::from(self.settings.ping_pong));
        // Over at least 20 ms, however short the block is.
        let share = (frames * self.fade_step * 2.0).min(1.0) / frames;
        let crossed_step = (crossed - self.crossed) * share;
        let feedback_step = (self.settings.feedback - self.feedback) * share;
        let push = 1.0 + 5.0 * self.settings.drive;

        for frame in wet.as_chunks_mut::<2>().0 {
            let at = self.at;
            if self.fade >= 1.0 {
                self.delay = self.next;
                if self.settings.delay != self.next {
                    self.next = self.settings.delay;
                    self.fade = 0.0;
                }
            }
            let mut echo = [0.0; 2];
            for (echo, line) in echo.iter_mut().zip(&self.lines) {
                *echo = line.get(at.wrapping_sub(self.delay));
                if self.fade < 1.0 {
                    let next = line.get(at.wrapping_sub(self.next));
                    *echo += (next - *echo) * self.fade;
                }
            }
            if self.fade < 1.0 {
                self.fade = (self.fade + self.fade_step).min(1.0);
            }
            self.crossed += crossed_step;
            self.feedback += feedback_step;
            let target = if self.settings.open { 1.0 } else { 0.0 };
            self.open += (target - self.open).clamp(-self.open_step, self.open_step);

            let voice = frame.map(|sample| sample * self.open);
            let middle = 0.5 * (voice[0] + voice[1]);
            let cross = self.crossed;
            // Side to side, the voice enters on the left only and each echo
            // comes back on the other side.
            let into = [
                voice[0]
                    + (middle - voice[0]) * cross
                    + self.feedback * (echo[0] + (echo[1] - echo[0]) * cross),
                voice[1] * (1.0 - cross) + self.feedback * (echo[1] + (echo[0] - echo[1]) * cross),
            ];
            let into = self.settings.low_cut.run(into);
            let into = self.settings.high_cut.run(into);
            for side in 0..2 {
                let mut x = into[side];
                let driven = x * push;
                if self.settings.drive > 0.0 {
                    let before = self.before[side];
                    // Only what the drive changes goes through it, so an
                    // undriven loop stays as it is.
                    let changed = soft_clip(driven, before) - 0.5 * (driven + before);
                    x += self.settings.drive * changed / push;
                }
                self.before[side] = driven;
                self.lines[side].put(at, x);
            }
            let near = 0.5 + 0.5 * (1.0 - cross * (1.0 - APART));
            let far = 1.0 - near;
            *frame = self.mono.run([
                echo[0] * near + echo[1] * far,
                echo[1] * near + echo[0] * far,
            ]);
            self.at = at.wrapping_add(1);
        }
        self.settings.low_cut.settle();
        self.settings.high_cut.settle();
        self.mono.settle();
        self.duck.run(wet, key);
    }
}
