//! What the voice did around the moment that plays now.
//!
//! The careful version plays late, so by the time a moment is heard the
//! detector has described it and a little of what follows. A moment's pitch is
//! read from the answers on both sides of it: nothing has to be foreseen, a
//! note is right from its first cycle, and a short mistake is outvoted.

use crate::detect::Heard;

/// Answers kept: a good deal more than it plays late.
const KEPT: usize = 64;
/// Answers this near, in seconds, say what the pitch is.
const NEAR: f64 = 0.0045;
/// An answer further off than this, in semitones, is not of the same note.
const APART: f64 = 0.8;
/// The detector needs two periods of a voice and a moment to be sure. So a
/// note began about a period, and this much, before the first answer.
const SURE: f64 = 0.002;
/// Overtones a voice can be mistaken for, in semitones above it.
const OVERTONES: [f64; 3] = [12.0, 19.02, 24.0];
/// A note this young, in seconds, can have been wrong from the start.
const YOUNG: f64 = 0.035;

#[derive(Clone, Copy)]
struct Answer {
    /// The moment it describes, in seconds.
    at: f64,
    /// In semitones and seconds; `None` for a sound without a note.
    note: Option<(f64, f64)>,
    quiet: bool,
}

pub struct Track {
    answers: [Answer; KEPT],
    count: usize,
}

/// What was sung at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sung {
    Quiet,
    Noise,
    Note { pitch: f64, period: f64 },
}

impl Track {
    pub fn new() -> Self {
        let nothing = Answer {
            at: f64::MIN,
            note: None,
            quiet: true,
        };
        Self {
            answers: [nothing; KEPT],
            count: 0,
        }
    }

    /// Takes the detector's answer at `now`. `pitch` turns a period into
    /// semitones.
    pub fn push(&mut self, now: f64, heard: Heard, pitch: impl Fn(f64) -> f64) {
        let (at, note) = match heard {
            Heard::Note { period, age } => (now - age, Some((pitch(period), period))),
            _ => (now, None),
        };
        if let Some((pitch, _)) = note {
            self.think_again(now, pitch);
        }
        self.answers[self.count % KEPT] = Answer {
            at,
            note,
            quiet: heard == Heard::Quiet,
        };
        self.count = if self.count >= KEPT * 2 {
            self.count - KEPT + 1
        } else {
            self.count + 1
        };
    }

    /// The detector found out that a note it just began to follow is really
    /// its overtone: puts right all it said of it. Later in a note it is as
    /// likely to be wrong now as it was before.
    fn think_again(&mut self, now: f64, pitch: f64) {
        let run = || self.back().map_while(|a| a.note.map(|note| (a.at, note)));
        let Some((_, (last, _))) = run().next() else {
            return;
        };
        let off = last - pitch;
        let length = run().count();
        if !OVERTONES.iter().any(|o| (off - o).abs() < 0.5)
            || run().any(|(at, (pitch, _))| (pitch - last).abs() > APART || now - at > YOUNG)
        {
            return;
        }
        for back in 1..=length {
            if let Some(note) = &mut self.answers[(self.count - back) % KEPT].note {
                *note = (note.0 - off, note.1 * (off / 12.0).exp2());
            }
        }
    }

    /// The answers from the newest to the oldest.
    fn back(&self) -> impl Iterator<Item = &Answer> {
        (1..=self.count.min(KEPT)).map(|back| &self.answers[(self.count - back) % KEPT])
    }

    pub fn at(&self, moment: f64) -> Sung {
        let mut near = [(0.0f64, 0.0f64, 0.0f64); KEPT];
        let mut found = 0;
        // The notes on each side, when none is near.
        let (mut next, mut last) = (None::<(f64, f64, f64)>, None::<(f64, f64, f64)>);
        let mut quiet = true;
        for answer in self.back() {
            let off = answer.at - moment;
            let Some((pitch, period)) = answer.note else {
                if off.abs() < NEAR {
                    quiet &= answer.quiet;
                }
                continue;
            };
            if off.abs() <= NEAR {
                near[found] = (off, pitch, period);
                found += 1;
            } else if off > 0.0 {
                if next.is_none_or(|next| off < next.0) {
                    next = Some((off, pitch, period));
                }
            } else if last.is_none_or(|last| off > last.0) {
                last = Some((off, pitch, period));
            }
        }
        if found > 0 {
            return Self::settle(&mut near[..found]);
        }
        // Its first cycles, or its last.
        for (off, pitch, period) in [next, last].into_iter().flatten() {
            if off.abs() < period + SURE + NEAR {
                return Sung::Note { pitch, period };
            }
        }
        if quiet { Sung::Quiet } else { Sung::Noise }
    }

    /// The usual pitch of everything already known to follow `moment`, or
    /// `None` when that is nothing yet.
    pub fn coming(&self, moment: f64) -> Option<f64> {
        let mut pitches = [0.0f64; KEPT];
        let mut found = 0;
        for answer in self.back().filter(|answer| answer.at > moment) {
            if let Some((pitch, _)) = answer.note {
                pitches[found] = pitch;
                found += 1;
            }
        }
        let pitches = &mut pitches[..found];
        pitches.sort_unstable_by(f64::total_cmp);
        pitches.get(found / 2).copied()
    }

    /// The pitch in the middle of the answers near a moment: a straight line
    /// through those that agree with most.
    fn settle(near: &mut [(f64, f64, f64)]) -> Sung {
        near.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        let (_, usual, period) = near[near.len() / 2];
        let (mut n, mut x, mut y, mut xx, mut xy) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (off, pitch, _) in near.iter().filter(|(_, p, _)| (p - usual).abs() < APART) {
            n += 1.0;
            x += off;
            y += pitch;
            xx += off * off;
            xy += off * pitch;
        }
        let spread = n * xx - x * x;
        // Too close together to tell which way it goes.
        let pitch = if n < 4.0 || spread < n * n * 1e-6 {
            y / n
        } else {
            (y * xx - x * xy) / spread
        };
        Sung::Note {
            pitch,
            period: period * ((usual - pitch) / 12.0).exp2(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers every millisecond, each about the moment 10 ms before.
    fn track(pitch: impl Fn(f64) -> f64, until: f64) -> Track {
        let mut track = Track::new();
        for ms in 0..(until * 1000.0) as usize {
            let now = ms as f64 / 1000.0;
            let p = pitch(now - 0.010);
            let heard = if p.is_nan() {
                Heard::Noise
            } else {
                Heard::Note {
                    period: 0.01,
                    age: 0.010,
                }
            };
            track.push(now, heard, |_| p);
        }
        track
    }

    fn pitch(sung: Sung) -> f64 {
        match sung {
            Sung::Note { pitch, .. } => pitch,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_moving_voice_is_read_where_it_plays() {
        let track = track(|t| 57.0 + 20.0 * t, 0.2);
        for moment in [0.17, 0.175, 0.18, 0.185] {
            assert!((pitch(track.at(moment)) - (57.0 + 20.0 * moment)).abs() < 1e-6);
        }
    }

    #[test]
    fn a_short_mistake_is_outvoted() {
        let track = track(
            |t| {
                if (0.150..0.153).contains(&t) {
                    69.0
                } else {
                    57.0
                }
            },
            0.2,
        );
        for ms in 140..165 {
            assert!((pitch(track.at(f64::from(ms) / 1000.0)) - 57.0).abs() < 1e-9);
        }
    }

    #[test]
    fn a_note_that_starts_on_an_overtone_is_put_right() {
        let start = |t: f64| match t {
            t if t < 0.150 => f64::NAN,
            t if t < 0.162 => 69.0,
            _ => 57.0,
        };
        let begun = track(start, 0.18);
        for ms in 145..170 {
            assert!((pitch(begun.at(f64::from(ms) / 1000.0)) - 57.0).abs() < 1e-9);
        }
        // Not one that was there for longer.
        let leapt = track(|t| if t < 0.16 { 69.0 } else { 57.0 }, 0.18);
        assert!((pitch(leapt.at(0.15)) - 69.0).abs() < 1e-9);
    }

    #[test]
    fn a_note_reaches_back_to_its_first_cycle_and_no_further() {
        let track = track(|t| if t < 0.15 { f64::NAN } else { 57.0 }, 0.18);
        assert_eq!(pitch(track.at(0.141)), 57.0);
        assert_eq!(track.at(0.125), Sung::Noise);
    }
}
