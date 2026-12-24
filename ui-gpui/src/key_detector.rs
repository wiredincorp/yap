//! Names the musical key of what plays, from its live spectrum. It answers
//! after a few seconds, gets surer the longer it listens, and only changes
//! its answer when the music makes a clear case for another.

use std::fmt;
use std::time::Instant;

use crate::ipc::SPECTRUM_BINS;

pub const NOTES: [&str; 12] = [
    "C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B",
];
/// How much of each note a key has, by semitones from its tonic: the profiles
/// of Faraldo (from electronic music) and Sha'ath (KeyFinder), scaled alike
/// and added. Measured on 28 songs, they beat Krumhansl's.
const MAJOR: [f64; 12] = [
    2.99, -1.41, -0.03, -0.90, 0.81, 0.39, -1.07, 1.69, -1.13, -0.09, -0.85, -0.43,
];
const MINOR: [f64; 12] = [
    2.92, -1.11, -0.30, 1.10, -1.11, -0.14, -1.27, 1.59, -0.07, -1.17, 0.38, -0.82,
];

/// Parts of a semitone kept apart, to follow music that is not at 440 Hz.
const FINE: usize = 10;
const SLOTS: usize = 12 * FINE;
type Notes = [f64; SLOTS];

/// Music before the first answer, in seconds.
const FIRST: f64 = 3.0;
/// How long the detector remembers, in seconds.
const MEMORY: f64 = 45.0;
/// The same for the short memory that notices another song.
const RECENT: f64 = 8.0;
/// How alike new and older music are at least while one song plays.
const ALIKE: f64 = 0.4;
/// Seconds they must differ for before the old song is forgotten.
const CHANGED: u32 = 6;
/// How much better another key must fit, and for how many seconds.
const LEAD: f64 = 0.06;
const CONVINCED: u32 = 3;
/// After this much silence, in seconds, what comes next is new music.
const PAUSE: f64 = 3.0;
/// After this much, the answer is old.
const OLD: f64 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    /// Semitones above C.
    tonic: usize,
    minor: bool,
}

impl Key {
    pub fn tonic(self) -> usize {
        self.tonic
    }

    pub fn is_minor(self) -> bool {
        self.minor
    }

    pub fn note(self) -> &'static str {
        NOTES[self.tonic]
    }

    pub fn mode(self) -> &'static str {
        if self.minor { "minor" } else { "major" }
    }

    /// "Am" for A minor, "C" for C major.
    pub fn short(self) -> String {
        format!("{}{}", self.note(), if self.minor { "m" } else { "" })
    }

    /// Its place on the wheel DJs mix by: C major is 8B, a fifth up 9B, and
    /// a minor key has the number of the major one with the same notes.
    pub fn camelot(self) -> String {
        let major = self.tonic + if self.minor { 3 } else { 0 };
        let letter = if self.minor { 'A' } else { 'B' };
        format!("{}{letter}", (major * 7 + 7) % 12 + 1)
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.note(), self.mode())
    }
}

pub struct KeyDetector {
    memory: Notes,
    recent: Notes,
    /// Music heard, in seconds, and up to when it was last looked at.
    heard: f64,
    judged: f64,
    /// Seconds in a row that sounded like another song.
    strange: u32,
    /// The key that fits better than the answer, and for how many seconds.
    rival: Option<(Key, u32)>,
    last_frame: Option<Instant>,
    last_sound: Option<Instant>,
    answer: Option<Key>,
}

impl Default for KeyDetector {
    fn default() -> Self {
        Self {
            memory: [0.0; SLOTS],
            recent: [0.0; SLOTS],
            heard: 0.0,
            judged: 0.0,
            strange: 0,
            rival: None,
            last_frame: None,
            last_sound: None,
            answer: None,
        }
    }
}

impl KeyDetector {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn key(&self) -> Option<Key> {
        self.answer
    }

    pub fn hears_sound(&self) -> bool {
        self.last_sound.is_some()
    }

    /// Nothing plays: forgets the music, and in the end the answer.
    pub fn rest(&mut self, now: Instant) {
        let Some(last) = self.last_sound else { return };
        let quiet = (now - last).as_secs_f64();
        if quiet > OLD {
            self.clear();
        } else if quiet > PAUSE && self.heard > 0.0 {
            *self = Self {
                answer: self.answer,
                last_sound: self.last_sound,
                ..Self::default()
            };
        }
    }

    pub fn observe(&mut self, spectrum: &[f32], now: Instant) {
        if spectrum.len() != SPECTRUM_BINS {
            return self.clear();
        }
        let since = self
            .last_frame
            .map_or(0.0, |last| (now - last).as_secs_f64());
        self.last_frame = Some(now);
        let loudest = spectrum
            .iter()
            .copied()
            .filter(|db| db.is_finite())
            .fold(-200.0, f32::max);
        if loudest < -65.0 {
            return self.rest(now);
        }
        // Time this page was not open does not count as listening.
        let dt = since.min(0.125);
        self.rest(now);
        self.last_sound = Some(now);
        let Some(notes) = notes_in(spectrum, loudest) else {
            return;
        };
        for (sum, lasts) in [(&mut self.memory, MEMORY), (&mut self.recent, RECENT)] {
            let keep = (-dt / lasts).exp();
            for (sum, note) in sum.iter_mut().zip(&notes) {
                *sum = *sum * keep + note * dt;
            }
        }
        self.heard += dt;
        if self.heard - self.judged >= 1.0 {
            self.judged = self.heard;
            self.judge();
        }
    }

    /// Looks at the answer again, once a second.
    fn judge(&mut self) {
        let recent = shape(&self.recent);
        // What the long memory holds beyond the short one is older music.
        let mut before = self.memory;
        for (sum, new) in before.iter_mut().zip(&self.recent) {
            *sum = (*sum - new).max(0.0);
        }
        let alike: f64 = recent.iter().zip(shape(&before)).map(|(a, b)| a * b).sum();
        self.strange = if self.heard > 12.0 && alike < ALIKE {
            self.strange + 1
        } else {
            0
        };
        if self.strange >= CHANGED {
            (self.memory, self.strange) = (self.recent, 0);
        }
        if self.heard < FIRST {
            return;
        }
        let notes = shape(&self.memory);
        let best = every_key()
            .max_by(|a, b| fit(&notes, *a).total_cmp(&fit(&notes, *b)))
            .expect("there are 24");
        let Some(answer) = self.answer else {
            self.answer = Some(best);
            return;
        };
        if best == answer || fit(&notes, best) - fit(&notes, answer) <= LEAD {
            self.rival = None;
            return;
        }
        let seconds = match self.rival {
            Some((rival, seconds)) if rival == best => seconds + 1,
            _ => 1,
        };
        self.rival = Some((best, seconds));
        if seconds >= CONVINCED {
            (self.answer, self.rival) = (Some(best), None);
        }
    }
}

fn every_key() -> impl Iterator<Item = Key> {
    (0..24).map(|i| Key {
        tonic: i % 12,
        minor: i >= 12,
    })
}

/// The notes one spectrum has, adding up to 1; `None` for noise and drums.
fn notes_in(spectrum: &[f32], loudest: f32) -> Option<Notes> {
    let mut notes = [0.0; SLOTS];
    for i in 3..SPECTRUM_BINS - 3 {
        let hz = 20.0 * 1000f64.powf(i as f64 / (SPECTRUM_BINS - 1) as f64);
        // The FFT cannot separate semitones in the bass.
        if !(200.0..=2000.0).contains(&hz) {
            continue;
        }
        let (left, db, right) = (spectrum[i - 1], spectrum[i], spectrum[i + 1]);
        let prominence = db - spectrum[i - 3].max(spectrum[i + 3]);
        if !(db > left && db >= right && db >= loudest - 36.0 && prominence >= 3.0) {
            continue;
        }
        let offset = 0.5 * f64::from(left - right) / f64::from(left - 2.0 * db + right);
        let semitone = 69.0
            + 12.0 * (hz / 440.0).log2()
            + offset * 12.0 * 1000f64.log2() / (SPECTRUM_BINS - 1) as f64;
        if !semitone.is_finite() {
            continue;
        }
        let slot = (semitone * FINE as f64).round() as i64;
        notes[slot.rem_euclid(SLOTS as i64) as usize] += 10f64.powf(f64::from(db - loudest) / 60.0)
            * f64::from(prominence / 12.0).min(1.0)
            * (800.0 / hz).min(1.0);
    }
    let total: f64 = notes.iter().sum();
    (total >= 0.1).then(|| notes.map(|note| note / total))
}

/// The twelve notes at the tuning that suits them best, centred on 0 and
/// with a length of 1.
fn shape(fine: &Notes) -> [f64; 12] {
    let near = |note: usize, tuning: i64, weights: &[(i64, f64)]| -> f64 {
        weights
            .iter()
            .map(|(off, weight)| {
                let slot = (note * FINE) as i64 + tuning + off;
                fine[slot.rem_euclid(SLOTS as i64) as usize] * weight
            })
            .sum()
    };
    const ON_NOTE: [(i64, f64); 5] = [(0, 1.0), (1, 0.7), (-1, 0.7), (2, 0.3), (-2, 0.3)];
    const COUNTED: [(i64, f64); 5] = [(0, 1.0), (1, 0.8), (-1, 0.8), (2, 0.4), (-2, 0.4)];
    let in_tune = |tuning: i64| -> f64 { (0..12).map(|n| near(n, tuning, &ON_NOTE)).sum() };
    let half = FINE as i64 / 2;
    let tuning = (-half..half)
        .max_by(|a, b| in_tune(*a).total_cmp(&in_tune(*b)))
        .unwrap_or(0);
    let mut notes = [0.0; 12];
    for (note, amount) in notes.iter_mut().enumerate() {
        *amount = near(note, tuning, &COUNTED);
    }
    unit(notes)
}

fn unit(notes: [f64; 12]) -> [f64; 12] {
    let mean = notes.iter().sum::<f64>() / 12.0;
    let size = notes
        .iter()
        .map(|v| (v - mean).powi(2))
        .sum::<f64>()
        .sqrt()
        .max(1e-9);
    notes.map(|v| (v - mean) / size)
}

/// How well a key suits the notes, up to 1.
fn fit(notes: &[f64; 12], key: Key) -> f64 {
    let profile = unit(if key.minor { MINOR } else { MAJOR });
    (0..12)
        .map(|step| notes[(key.tonic + step) % 12] * profile[step])
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const FRAME: Duration = Duration::from_millis(33);

    /// A spectrum with these MIDI notes, `cents` out of tune.
    fn playing(notes: &[(i32, f32)], cents: f64) -> Vec<f32> {
        let mut spectrum = vec![-90.0f32; SPECTRUM_BINS];
        for (midi, db) in notes {
            let hz = 440.0 * 2f64.powf((f64::from(midi - 69) + cents / 100.0) / 12.0);
            let at = (hz / 20.0).log2() / 1000f64.log2() * (SPECTRUM_BINS - 1) as f64;
            for (bin, level) in spectrum.iter_mut().enumerate() {
                let away = (bin as f64 - at) as f32;
                *level = level.max(db - 6.0 * away * away);
            }
        }
        spectrum
    }

    fn c_major() -> Vec<(i32, f32)> {
        [60, 62, 64, 65, 67, 69, 71, 72]
            .into_iter()
            .zip([-10.0, -22.0, -12.0, -20.0, -10.0, -20.0, -24.0, -10.0])
            .collect()
    }

    /// Plays for some seconds and returns when it ended.
    fn play(detector: &mut KeyDetector, spectrum: &[f32], from: Instant, seconds: u32) -> Instant {
        let mut now = from;
        for _ in 0..seconds * 30 {
            now += FRAME;
            detector.observe(spectrum, now);
        }
        now
    }

    fn name(detector: &KeyDetector) -> String {
        detector.key().map_or("none".into(), |key| key.to_string())
    }

    #[test]
    fn answers_in_a_few_seconds_also_out_of_tune() {
        for cents in [0.0, 30.0, -40.0] {
            let mut detector = KeyDetector::default();
            let now = play(
                &mut detector,
                &playing(&c_major(), cents),
                Instant::now(),
                2,
            );
            assert_eq!(name(&detector), "none");
            play(&mut detector, &playing(&c_major(), cents), now, 2);
            assert_eq!(name(&detector), "C major", "{cents} cents");
        }
    }

    #[test]
    fn a_short_break_or_a_few_odd_notes_change_nothing() {
        let mut detector = KeyDetector::default();
        let now = play(&mut detector, &playing(&c_major(), 0.0), Instant::now(), 20);
        let odd: Vec<(i32, f32)> = c_major().iter().map(|(n, db)| (n + 6, *db)).collect();
        let now = play(&mut detector, &playing(&odd, 0.0), now, 2);
        assert_eq!(name(&detector), "C major");
        play(&mut detector, &[-120.0; SPECTRUM_BINS], now, 5);
        assert_eq!(name(&detector), "C major");
        assert!(detector.hears_sound());
    }

    #[test]
    fn follows_the_next_song_and_forgets_after_silence() {
        let mut detector = KeyDetector::default();
        let now = play(&mut detector, &playing(&c_major(), 0.0), Instant::now(), 60);
        let next: Vec<(i32, f32)> = c_major().iter().map(|(n, db)| (n + 6, *db)).collect();
        let now = play(&mut detector, &playing(&next, 0.0), now, 25);
        assert_eq!(name(&detector), "F♯ major");
        play(&mut detector, &[-120.0; SPECTRUM_BINS], now, 14);
        assert!(detector.key().is_none() && !detector.hears_sound());
    }

    #[test]
    fn keys_have_short_names() {
        let key = |tonic, minor| Key { tonic, minor };
        let names = [
            (key(0, false), "C", "8B"),
            (key(7, false), "G", "9B"),
            (key(5, false), "F", "7B"),
            (key(11, false), "B", "1B"),
            (key(9, true), "Am", "8A"),
            (key(6, true), "F♯m", "11A"),
        ];
        for (key, short, camelot) in names {
            assert_eq!(
                (key.short().as_str(), key.camelot().as_str()),
                (short, camelot)
            );
        }
    }
}
