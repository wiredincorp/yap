//! Tune: keeps a voice on the right notes, live.
//!
//! One core for every shell: yap's own effect today, VST3 and CLAP plugins
//! later. It knows nothing of Windows, yap or files. It takes blocks of any
//! size from one sample on, at any usual rate, and reserves all its memory in
//! [`Tuner::new`]: everything else is safe to call on an audio thread.

#![forbid(unsafe_code)]

mod detect;
mod filter;
mod notes;
mod shift;
mod track;

/// Keeps the example in the README working.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

use detect::{Detector, Heard};
pub use notes::{ALL_NOTES, Notes};
use notes::{Chooser, has};
use shift::Shifter;
use track::{Sung, Track};

/// The slowest correction, in milliseconds.
pub const SLOWEST_MS: f32 = 200.0;
/// How long the sound must be without a pitch, in seconds, before the reading
/// catches up. A note that only falters keeps its place.
const FALTERS: f64 = 0.004;
/// How much of the foreseen movement is trusted.
const TRUST: f64 = 0.8;
/// Over how many seconds the movement of the voice is measured.
const WATCHED: f64 = 0.012;
const WATCHES: usize = 32;
/// How late the careful version plays, in seconds.
const CAREFUL: f64 = 0.020;

/// What it is told to do. Plain values, so any shell can pass them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// How fast it pulls to the note: most of the way in so many
    /// milliseconds. 0 is at once.
    pub speed_ms: f32,
    /// How much of the way it goes, from 0 to 1.
    pub amount: f32,
    /// The notes it may pull to.
    pub notes: Notes,
    /// Notes that pass as they are sung.
    pub through: Notes,
    /// A4, in Hz.
    pub reference_hz: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            speed_ms: 12.0,
            amount: 1.0,
            notes: ALL_NOTES,
            through: 0,
            reference_hz: 440.0,
        }
    }
}

impl Settings {
    /// The same with nothing out of range, whatever a shell passes.
    fn sane(self) -> Self {
        let or = |value: f32, usual: f32| if value.is_finite() { value } else { usual };
        Self {
            speed_ms: or(self.speed_ms, 12.0).clamp(0.0, SLOWEST_MS),
            amount: or(self.amount, 1.0).clamp(0.0, 1.0),
            notes: self.notes & ALL_NOTES,
            through: self.through & ALL_NOTES,
            reference_hz: or(self.reference_hz, 440.0).clamp(400.0, 480.0),
        }
    }
}

/// What the voice is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Quiet,
    /// A breath, an S, a click: left alone.
    Noise,
    /// Pulled to a note.
    Tuned,
    /// A note that passes as it is sung.
    Through,
}

/// What a display shows. Pitches are in semitones, where A4 is 69.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Reading {
    pub state: State,
    /// What is sung, and what comes out. Only with a note.
    pub sung: f32,
    pub heard: f32,
    pub note: i32,
    /// How late the sound is now, in milliseconds.
    pub delay_ms: f32,
}

/// Who listens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Version {
    /// The singer: as close to now as it goes.
    #[default]
    Quick,
    /// Everyone else: 20 ms later, and surer of every note.
    Careful,
}

pub struct Tuner {
    settings: Settings,
    rate: f64,
    detector: Detector,
    chooser: Chooser,
    shifter: Shifter,
    /// How far the voice is moved now, in semitones, and as a ratio.
    moved: f64,
    ratio: f64,
    /// Of the voice, in samples.
    period: Option<f64>,
    lost_for: f64,
    /// The last pitches, to foresee where the voice goes.
    seen: [f64; WATCHES],
    seen_count: usize,
    watched: usize,
    /// Only for the careful version.
    track: Option<Track>,
    /// Samples taken.
    taken: u64,
    reading: Reading,
}

fn real(sample_rate: u32) -> f64 {
    f64::from(sample_rate.clamp(16_000, 768_000))
}

/// In semitones, for a period in seconds.
fn pitch(period: f64, reference_hz: f32) -> f64 {
    69.0 + 12.0 * (1.0 / (period * f64::from(reference_hz))).log2()
}

impl Tuner {
    /// Allocates; everything else doesn't.
    pub fn new(sample_rate: u32, version: Version) -> Self {
        let rate = real(sample_rate);
        let careful = version == Version::Careful;
        let detector = Detector::new(rate);
        let watched = (WATCHED / detector.step_seconds()).round() as usize;
        Self {
            settings: Settings::default(),
            rate,
            detector,
            chooser: Chooser::default(),
            shifter: Shifter::new(
                rate,
                careful.then(|| f64::from(Self::fixed_delay(sample_rate, version))),
            ),
            moved: 0.0,
            ratio: 1.0,
            period: None,
            lost_for: 0.0,
            seen: [0.0; WATCHES],
            seen_count: 0,
            watched: watched.clamp(2, WATCHES - 1),
            track: careful.then(Track::new),
            taken: 0,
            reading: Reading::default(),
        }
    }

    pub fn set(&mut self, settings: Settings) {
        self.settings = settings.sane();
    }

    pub fn reading(&self) -> Reading {
        Reading {
            delay_ms: (self.shifter.delay() * 1000.0 / self.rate) as f32,
            ..self.reading
        }
    }

    /// What it always holds the sound back, in samples. A host that lines
    /// tracks up needs this; the rest comes and goes with the voice.
    pub fn fixed_delay(sample_rate: u32, version: Version) -> u32 {
        match version {
            Version::Quick => shift::CLOSEST as u32,
            Version::Careful => (CAREFUL * real(sample_rate)).round() as u32,
        }
    }

    /// Interleaved stereo.
    pub fn process_interleaved(&mut self, stereo: &mut [f32]) {
        for frame in stereo.as_chunks_mut::<2>().0 {
            *frame = self.tick(*frame);
        }
    }

    /// One slice for each channel; `right` is `None` for mono.
    pub fn process(&mut self, left: &mut [f32], right: Option<&mut [f32]>) {
        match right {
            Some(right) => {
                for (left, right) in left.iter_mut().zip(right) {
                    [*left, *right] = self.tick([*left, *right]);
                }
            }
            None => {
                for sample in left {
                    *sample = self.tick([*sample; 2])[0];
                }
            }
        }
    }

    #[inline]
    fn tick(&mut self, frame: [f32; 2]) -> [f32; 2] {
        let frame = frame.map(|x| {
            if x.is_finite() {
                x.clamp(-64.0, 64.0)
            } else {
                0.0
            }
        });
        let both = 0.5 * (f64::from(frame[0]) + f64::from(frame[1]));
        self.taken += 1;
        if let Some(heard) = self.detector.push(both) {
            if self.track.is_some() {
                self.steer_late(heard);
            } else {
                self.steer(heard);
            }
        }
        self.shifter.run(frame, self.ratio, self.period)
    }

    /// Decides how far to move the voice, about every millisecond.
    fn steer(&mut self, heard: Heard) {
        let step = self.detector.step_seconds();
        let Heard::Note { period, age } = heard else {
            self.rest(heard, step);
            return;
        };
        let pitch = pitch(period, self.settings.reference_hz);
        self.lost_for = 0.0;
        self.period = Some(period * self.rate);
        let sung = pitch + self.ahead(pitch, age, step);
        self.pull(sung, sung, step);
    }

    /// The same for the careful version: what plays now is well known by now.
    fn steer_late(&mut self, heard: Heard) {
        let step = self.detector.step_seconds();
        let reference = self.settings.reference_hz;
        let now = self.taken as f64 / self.rate;
        // Until the next answer, on average.
        let playing = now - self.shifter.delay() / self.rate + 0.5 * step;
        let Some(track) = &mut self.track else { return };
        track.push(now, heard, |period| pitch(period, reference));
        match track.at(playing) {
            Sung::Note { pitch, period } => {
                self.lost_for = 0.0;
                self.period = Some(period * self.rate);
                // A note that starts goes by all that is known of it.
                let meant = if self.chooser.settling() {
                    track.coming(playing).unwrap_or(pitch)
                } else {
                    pitch
                };
                self.pull(pitch, meant, step);
            }
            Sung::Quiet => self.rest(Heard::Quiet, step),
            Sung::Noise => self.rest(Heard::Noise, step),
        }
    }

    /// Moves a voice that is at `sung` towards the note that `meant` is nearest.
    fn pull(&mut self, sung: f64, meant: f64, step: f64) {
        let every = self.settings.notes | self.settings.through;
        let note = self.chooser.choose(every, meant, step);
        let through = note.is_none_or(|note| has(self.settings.through, note));
        let wanted = match note {
            Some(note) if !through => f64::from(self.settings.amount) * (f64::from(note) - sung),
            _ => 0.0,
        };
        // Nine tenths of the way after `speed_ms`.
        let speed = f64::from(self.settings.speed_ms) / 1000.0 / 10f64.ln();
        let share = if speed > step * 0.1 {
            1.0 - (-step / speed).exp()
        } else {
            1.0
        };
        self.moved += share * (wanted - self.moved);
        self.ratio = (self.moved / 12.0).exp2();
        self.reading = Reading {
            state: if through {
                State::Through
            } else {
                State::Tuned
            },
            sung: sung as f32,
            heard: (sung + self.moved) as f32,
            note: note.unwrap_or(sung.round() as i32),
            delay_ms: 0.0,
        };
    }

    /// How far the voice has moved on since the sound the detector describes,
    /// going by its movement so far.
    fn ahead(&mut self, pitch: f64, age: f64, step: f64) -> f64 {
        let last = self.seen[(self.seen_count + WATCHES - 1) % WATCHES];
        if self.seen_count > 0 && (pitch - last).abs() > 0.7 {
            // A new note, not a movement.
            self.seen_count = 0;
        }
        let before = self.seen_count.min(self.watched);
        let old = self.seen[(self.seen_count + WATCHES - before) % WATCHES];
        self.seen[self.seen_count % WATCHES] = pitch;
        // Keep counting without ever wrapping to zero.
        self.seen_count = if self.seen_count >= WATCHES * 2 {
            self.seen_count - WATCHES + 1
        } else {
            self.seen_count + 1
        };
        if before < self.watched {
            return 0.0;
        }
        // What plays now is late too, by as much as the shifter holds back.
        let gap = age - self.shifter.delay() / self.rate;
        let movement = (pitch - old) / (before as f64 * step);
        (movement * gap * TRUST).clamp(-1.0, 1.0)
    }

    fn rest(&mut self, heard: Heard, step: f64) {
        self.lost_for += step;
        self.seen_count = 0;
        // Silence has nothing to disturb: be ready for the next word at once.
        if heard == Heard::Quiet || self.lost_for >= FALTERS {
            self.period = None;
            self.moved = 0.0;
            self.ratio = 1.0;
            self.chooser.rest();
        }
        self.reading = Reading {
            state: if heard == Heard::Quiet {
                State::Quiet
            } else {
                State::Noise
            },
            ..Reading::default()
        };
    }
}
