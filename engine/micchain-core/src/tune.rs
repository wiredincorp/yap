//! Tune: keeps singing on the right notes.
//!
//! The correction itself is the crate `yap_tune`. This file is what a chain
//! needs around it, and the live reading that the editor shows ([`scope`]).

#[cfg(test)]
use fake as core;
#[cfg(not(test))]
use yap_tune as core;

use self::core::Version;
use serde::{Deserialize, Serialize};

/// The slowest correction, in milliseconds.
pub const SLOWEST_MS: f32 = 200.0;
/// The twelve notes: bit 0 is C, bit 11 is B.
pub const ALL_NOTES: u16 = 0x0fff;

/// What a key is made of. Only a name to the engine: `notes` says which notes
/// count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scale {
    Major,
    Minor,
    MajorPentatonic,
    MinorPentatonic,
    Blues,
    #[default]
    Chromatic,
}

/// The settings of a Tune effect. How much it corrects is the effect's `mix`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct TuneConfig {
    /// How long it takes to pull the voice to the note; 0 is at once.
    pub speed_ms: f32,
    /// The key the notes were chosen from: semitones above C, and its scale.
    pub tonic: u8,
    pub scale: Scale,
    /// The notes it pulls to, one bit each.
    pub notes: u16,
    /// Notes that pass as they are sung.
    pub through: u16,
    /// The user hears a quick version, and everyone else a careful one that
    /// is 20 ms later and surer of every note.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub two_versions: bool,
}

impl Default for TuneConfig {
    fn default() -> Self {
        Self {
            speed_ms: 12.0,
            tonic: 0,
            scale: Scale::Chromatic,
            notes: ALL_NOTES,
            through: 0,
            two_versions: false,
        }
    }
}

impl TuneConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !self.speed_ms.is_finite() || !(0.0..=SLOWEST_MS).contains(&self.speed_ms) {
            return Err(format!("speedMs must be between 0 and {SLOWEST_MS}"));
        }
        if self.tonic > 11 {
            return Err("tonic must be between 0 and 11".into());
        }
        if self.notes > ALL_NOTES || self.through > ALL_NOTES {
            return Err("a set of notes has twelve bits".into());
        }
        Ok(())
    }
}

/// What the voice is doing now. Pitches are in semitones, where A4 is 69.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    pub sung: f32,
    pub heard: f32,
    /// How late the voice comes out now.
    pub delay_ms: f32,
    pub note: i32,
    /// [`QUIET`], [`NO_PITCH`], [`TUNED`] or [`THROUGH`].
    pub state: u32,
}

pub const QUIET: u32 = 0;
/// A breath, an S or a click: left alone.
pub const NO_PITCH: u32 = 1;
pub const TUNED: u32 = 2;
pub const THROUGH: u32 = 3;

fn version(careful: bool) -> Version {
    if careful {
        Version::Careful
    } else {
        Version::Quick
    }
}

/// What Tune always holds the voice back by, in samples. While it moves a
/// note, the quick version adds half a period of the voice on average; see
/// [`usual_delay_ms`]. The careful one goes as much to either side of this.
pub fn fixed_delay_samples(sample_rate: u32, careful: bool) -> u32 {
    core::Tuner::fixed_delay(sample_rate, version(careful))
}

/// One voice being corrected.
pub(crate) struct Tuner {
    voice: Box<core::Tuner>,
    sample_rate: u32,
    config: TuneConfig,
    amount: f32,
}

impl Tuner {
    /// Allocates; not for the audio thread.
    pub fn new(sample_rate: u32, config: TuneConfig, amount: f32) -> Self {
        let voice = core::Tuner::new(sample_rate, version(config.two_versions));
        let mut tuner = Self {
            voice: Box::new(voice),
            sample_rate,
            config,
            amount,
        };
        tuner.set(config, amount);
        tuner
    }

    /// Which of the two it is stays as it was made.
    pub fn is_careful(&self) -> bool {
        self.config.two_versions
    }

    /// `amount` goes from 0 to 1.
    pub fn set(&mut self, config: TuneConfig, amount: f32) {
        (self.config, self.amount) = (config, amount);
        self.voice.set(core::Settings {
            speed_ms: config.speed_ms,
            amount,
            notes: config.notes,
            through: config.through,
            reference_hz: 440.0,
        });
    }

    /// Goes on as another one was, with this one's settings: what an edit of
    /// the chain does, so the voice never restarts.
    pub fn take_over(&mut self, running: &mut Self) {
        if self.sample_rate != running.sample_rate || self.is_careful() != running.is_careful() {
            return;
        }
        std::mem::swap(&mut self.voice, &mut running.voice);
        self.set(self.config, self.amount);
    }

    pub fn process(&mut self, stereo: &mut [f32]) {
        self.voice.process_interleaved(stereo);
    }

    pub fn reading(&self) -> Reading {
        let now = self.voice.reading();
        Reading {
            sung: now.sung,
            heard: now.heard,
            delay_ms: now.delay_ms,
            note: now.note,
            state: match now.state {
                core::State::Quiet => QUIET,
                core::State::Noise => NO_PITCH,
                core::State::Tuned => TUNED,
                core::State::Through => THROUGH,
            },
        }
    }
}

impl Clone for Tuner {
    /// Another one with the same settings and no history.
    fn clone(&self) -> Self {
        Self::new(self.sample_rate, self.config, self.amount)
    }
}

pub mod scope {
    //! What the editor on screen shows of one Tune effect: a few points for
    //! each tenth of a second. Like [`crate::eq_scope`], there is one, and the
    //! audio thread writes only while someone looks.

    use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

    use super::{Reading, TUNED};

    /// What the chain of the user's own quick version is called here.
    pub(crate) const HEARD: u64 = u64::MAX - 2;

    /// How far apart the points are, in milliseconds.
    pub const EVERY_MS: u32 = 30;
    /// The points kept: more than are ever asked for at once.
    const RING: usize = 256;
    /// Points still written after someone looked: about a second.
    const KEEPS_ON: usize = 34;

    struct Probe {
        chain: AtomicU64,
        stage: AtomicUsize,
        left: AtomicUsize,
        /// Frames since the last point.
        since: AtomicU32,
        written: AtomicU32,
        /// State, note, what was sung and what came out.
        points: [[AtomicU32; 4]; RING],
        /// How late the microphone's voice usually is for others, and in the
        /// quick version for the user, in milliseconds.
        usual: [AtomicU32; 2],
    }

    static PROBE: Probe = Probe {
        chain: AtomicU64::new(0),
        stage: AtomicUsize::new(0),
        left: AtomicUsize::new(0),
        since: AtomicU32::new(0),
        written: AtomicU32::new(0),
        points: [const { [const { AtomicU32::new(0) }; 4] }; RING],
        usual: [const { AtomicU32::new(0) }; 2],
    };

    /// Called on the audio thread after every block.
    #[inline]
    pub(crate) fn note(key: u64, stage: usize, reading: Reading, frames: usize, rate: u32) {
        let whose = match key {
            crate::eq_scope::MIC => Some(&PROBE.usual[0]),
            HEARD => Some(&PROBE.usual[1]),
            _ => None,
        };
        if let Some(slot) = whose
            && reading.state == TUNED
        {
            let usual = f32::from_bits(slot.load(Ordering::Relaxed));
            // Two seconds of singing settle it.
            let share = (frames as f32 / rate as f32 / 2.0).min(1.0);
            // So far off, it is the other version now.
            let next = if usual == 0.0 || (usual - reading.delay_ms).abs() > 12.0 {
                reading.delay_ms
            } else {
                usual + (reading.delay_ms - usual) * share
            };
            slot.store(next.to_bits(), Ordering::Relaxed);
        }
        let left = PROBE.left.load(Ordering::Relaxed);
        if left == 0
            || PROBE.chain.load(Ordering::Relaxed) != key
            || PROBE.stage.load(Ordering::Relaxed) != stage
        {
            return;
        }
        let every = rate * EVERY_MS / 1000;
        let since = PROBE.since.load(Ordering::Relaxed) + frames as u32;
        if since < every {
            PROBE.since.store(since, Ordering::Relaxed);
            return;
        }
        PROBE
            .since
            .store((since - every).min(every), Ordering::Relaxed);
        PROBE.left.store(left - 1, Ordering::Relaxed);
        let at = PROBE.written.load(Ordering::Relaxed);
        let point = &PROBE.points[at as usize % RING];
        for (slot, value) in point.iter().zip([
            reading.state,
            reading.note as u32,
            reading.sung.to_bits(),
            reading.heard.to_bits(),
        ]) {
            slot.store(value, Ordering::Relaxed);
        }
        PROBE.written.store(at.wrapping_add(1), Ordering::Release);
    }

    /// The points written since `after`, oldest first, and what to pass next
    /// time. Another effect than last time starts afresh.
    pub fn read(chain: u64, stage: usize, after: Option<u32>) -> (Vec<Reading>, u32) {
        let another = PROBE.chain.swap(chain, Ordering::Relaxed) != chain
            || PROBE.stage.swap(stage, Ordering::Relaxed) != stage;
        PROBE.left.store(KEEPS_ON, Ordering::Relaxed);
        let end = PROBE.written.load(Ordering::Acquire);
        let new = match after {
            Some(after) if !another => end.wrapping_sub(after),
            _ => 0,
        };
        // Half of the ring is far from where the audio thread writes.
        let new = if new as usize > RING {
            0
        } else {
            new.min(RING as u32 / 2)
        };
        let points = (0..new).map(|back| {
            let point = &PROBE.points[end.wrapping_sub(new - back) as usize % RING];
            let [state, note, sung, heard] =
                [0, 1, 2, 3].map(|i: usize| point[i].load(Ordering::Relaxed));
            Reading {
                state,
                note: note as i32,
                sung: f32::from_bits(sung),
                heard: f32::from_bits(heard),
                delay_ms: 0.0,
            }
        });
        (points.collect(), end)
    }

    /// How late the microphone's voice usually comes out of Tune, from what
    /// was sung lately; 0 until something was.
    pub fn usual_delay_ms() -> f32 {
        f32::from_bits(PROBE.usual[0].load(Ordering::Relaxed))
    }

    /// The same for the quick version the user hears of two.
    pub fn usual_heard_ms() -> f32 {
        f32::from_bits(PROBE.usual[1].load(Ordering::Relaxed))
    }
}
pub use scope::{usual_delay_ms, usual_heard_ms};

/// Stands in for the correction in this crate's tests: turns the voice around
/// and counts the blocks it has heard, so a restart shows.
#[cfg(test)]
mod fake {
    pub use yap_tune::{Reading, Settings, State, Version};

    pub struct Tuner {
        /// The careful one is twice as loud, so a test can tell.
        loud: f32,
        amount: f32,
        blocks: i32,
    }

    impl Tuner {
        pub fn new(_: u32, version: Version) -> Self {
            Self {
                loud: if version == Version::Careful {
                    2.0
                } else {
                    1.0
                },
                amount: 0.0,
                blocks: 0,
            }
        }

        pub fn fixed_delay(sample_rate: u32, version: Version) -> u32 {
            match version {
                Version::Quick => 6,
                Version::Careful => sample_rate / 50,
            }
        }

        pub fn set(&mut self, settings: Settings) {
            self.amount = settings.amount;
        }

        pub fn process_interleaved(&mut self, stereo: &mut [f32]) {
            self.blocks += 1;
            for sample in stereo {
                *sample *= -self.amount * self.loud;
            }
        }

        pub fn reading(&self) -> Reading {
            Reading {
                sung: 57.4,
                heard: 57.0,
                delay_ms: 3.0,
                note: self.blocks,
                state: State::Tuned,
            }
        }
    }
}
