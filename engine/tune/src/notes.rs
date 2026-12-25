//! Decides which note was meant.

/// A set of the twelve notes: bit 0 is C, bit 11 is B.
pub type Notes = u16;
pub const ALL_NOTES: Notes = 0x0fff;

/// How much nearer another note must be before it takes over at once, in
/// semitones. A wide vibrato or a slightly flat note stays where it is.
const CLEARLY: f64 = 0.3;
/// How long the voice may stay nearer another note, in seconds, before that
/// one takes over anyway.
const PATIENCE: f64 = 0.08;
/// The first readings of a note are the least sure. Until it has lasted this
/// long, in seconds, the nearest note simply wins.
const SETTLES: f64 = 0.012;

#[derive(Default)]
pub struct Chooser {
    note: Option<i32>,
    nearer_for: f64,
    /// Since the voice started, in seconds.
    lasted: f64,
}

pub fn has(notes: Notes, note: i32) -> bool {
    notes >> note.rem_euclid(12) & 1 != 0
}

fn nearest(notes: Notes, pitch: f64) -> Option<i32> {
    let around = pitch.round() as i32;
    (around - 7..=around + 7)
        .filter(|note| has(notes, *note))
        .min_by(|a, b| {
            let far = |note: &i32| (f64::from(*note) - pitch).abs();
            far(a).total_cmp(&far(b))
        })
}

impl Chooser {
    /// The note a voice at `pitch` means, in semitones where A4 is 69, or
    /// `None` when every note is left out.
    pub fn choose(&mut self, notes: Notes, pitch: f64, seconds: f64) -> Option<i32> {
        let nearest = nearest(notes, pitch);
        let far = |note: i32| (f64::from(note) - pitch).abs();
        self.lasted += seconds;
        match (self.note, nearest) {
            (Some(now), Some(new)) if now != new && has(notes, now) && self.lasted > SETTLES => {
                self.nearer_for += seconds;
                if far(now) - far(new) > CLEARLY || self.nearer_for >= PATIENCE {
                    self.note = Some(new);
                    self.nearer_for = 0.0;
                }
            }
            _ => {
                self.note = nearest;
                self.nearer_for = 0.0;
            }
        }
        self.note
    }

    /// It hasn't made up its mind about this note yet.
    pub fn settling(&self) -> bool {
        self.lasted <= SETTLES
    }

    /// The voice stopped: the next note starts afresh.
    pub fn rest(&mut self) {
        *self = Self::default();
    }
}
