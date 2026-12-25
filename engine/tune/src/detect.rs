//! Finds the pitch of a voice, one sample at a time.
//!
//! The voice is low-passed and thinned out to about 12 kHz. For every period
//! a voice can have, a running sum compares the newest stretch of sound with
//! the one a period earlier. Each new sample updates every sum with two
//! products, so the work is the same in every block, however small.
//!
//! The samples are whole numbers, and so are the sums: they stay exact and
//! never drift, however long it runs.

use crate::filter::Biquad;

/// The pitches it looks for.
pub const LOWEST_HZ: f64 = 65.0;
pub const HIGHEST_HZ: f64 = 1100.0;
/// The rate it works at, about.
const RATE: f64 = 12_000.0;
/// The shortest stretch compared. A period of a high voice is so short that
/// the ringing of a low one would pass for it.
const COMPARED_MS: f64 = 5.0;
/// How often it answers.
const STEP_MS: f64 = 1.0;
/// Whole-number steps in a full-scale sample, and the loudest one it takes.
/// The largest sum, 2^42 times 200, still fits in the 53 bits of an `f64`.
const SCALE: f64 = (1 << 20) as f64;
const LOUDEST: f64 = 2.0;
/// The history kept: twice the longest period and a little.
const RING: usize = 512;

/// How periodic a sound must be, from 0 to 1, to become a note and to stay one.
const STARTS: f64 = 0.82;
const STAYS: f64 = 0.55;
/// The quietest note, as a mean square after the low-pass: -62 dB.
const QUIET: f64 = 6.3e-7;
/// A shorter period wins over the best one if it fits almost as well: sound
/// that repeats every period also repeats every two.
const NEARLY: f64 = 0.94;
/// The period followed so far wins over others that fit a little better.
const LOYAL: f64 = 0.85;
/// Answers in a row before a loyal period gives in, and before a sound
/// becomes a note.
const PERSUADED: u32 = 8;
const AGREED: u32 = 2;
/// Answers without a note before it is over.
const OVER: u32 = 3;

/// History with the newest sample first, readable as one slice.
struct Past {
    samples: Box<[f64; RING * 2]>,
    at: usize,
}

impl Past {
    fn new() -> Self {
        Self {
            samples: Box::new([0.0; RING * 2]),
            at: 0,
        }
    }

    #[inline]
    fn push(&mut self, sample: f64) {
        self.at = (self.at + RING - 1) % RING;
        self.samples[self.at] = sample;
        self.samples[self.at + RING] = sample;
    }

    #[inline]
    fn newest(&self) -> &[f64] {
        &self.samples[self.at..self.at + RING]
    }
}

/// What it hears now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Heard {
    /// Nothing worth looking at.
    Quiet,
    /// Sound without a pitch: a breath, an S, a click.
    Noise,
    Note {
        /// In seconds.
        period: f64,
        /// How old the sound this describes is, in seconds.
        age: f64,
    },
}

pub struct Detector {
    keep: usize,
    skipped: usize,
    high_pass: Biquad,
    low_pass: [Biquad; 2],
    rate: f64,
    past: Past,
    /// The same, split into the samples of even and odd number, so every
    /// second one can be read as one slice too.
    halves: [Past; 2],
    odd: usize,
    /// Running total of the energy, by age; it wraps.
    energy: Box<[u64; RING * 2]>,
    /// One sum for each period from `shortest` on.
    sums: Vec<f64>,
    fits: Vec<f64>,
    shortest: usize,
    /// Samples compared for every period up to as many; longer periods are
    /// compared whole.
    compared: usize,
    step: usize,
    until: usize,
    /// In samples of `rate`.
    followed: Option<f64>,
    rival: Option<f64>,
    rival_for: u32,
    lost_for: u32,
}

impl Detector {
    pub fn new(sample_rate: f64) -> Self {
        let keep = (sample_rate / RATE).round().max(1.0) as usize;
        let rate = sample_rate / keep as f64;
        let shortest = (rate / HIGHEST_HZ) as usize - 1;
        let longest = (rate / LOWEST_HZ).ceil() as usize + 1;
        debug_assert!(longest * 2 + 1 < RING);
        let periods = longest - shortest + 1;
        Self {
            keep,
            skipped: 0,
            high_pass: Biquad::high_pass(55.0, 0.707, sample_rate),
            low_pass: [
                Biquad::low_pass(2200.0, 0.541, sample_rate),
                Biquad::low_pass(2200.0, 1.307, sample_rate),
            ],
            rate,
            past: Past::new(),
            halves: [Past::new(), Past::new()],
            odd: 0,
            energy: Box::new([0; RING * 2]),
            sums: vec![0.0; periods],
            fits: vec![0.0; periods],
            shortest,
            compared: (COMPARED_MS * rate / 1000.0) as usize,
            step: (STEP_MS * rate / 1000.0) as usize,
            until: 0,
            followed: None,
            rival: None,
            rival_for: 0,
            lost_for: 0,
        }
    }

    /// Seconds between answers.
    pub fn step_seconds(&self) -> f64 {
        self.step as f64 / self.rate
    }

    /// Takes a sample, and answers about every millisecond.
    #[inline]
    pub fn push(&mut self, sample: f64) -> Option<Heard> {
        let mut x = self.high_pass.run(sample);
        for filter in &mut self.low_pass {
            x = filter.run(x);
        }
        self.skipped += 1;
        if self.skipped < self.keep {
            return None;
        }
        self.skipped = 0;
        self.update((x.clamp(-LOUDEST, LOUDEST) * SCALE).round());
        self.until += 1;
        if self.until < self.step {
            return None;
        }
        self.until = 0;
        Some(self.answer())
    }

    fn update(&mut self, x: f64) {
        self.past.push(x);
        self.odd ^= 1;
        self.halves[self.odd].push(x);
        // `past.at` moves with it, so the totals share its positions.
        let at = self.past.at;
        let before = self.energy[at + 1];
        let total = before.wrapping_add((x * x) as u64);
        self.energy[at] = total;
        self.energy[at + RING] = total;

        let past = self.past.newest();
        let first = self.shortest;
        let same = (self.compared + 1)
            .saturating_sub(first)
            .min(self.sums.len());
        let (short, long) = self.sums.split_at_mut(same);
        // Up to `compared`, the stretch has one length for every period.
        let leaving = past[self.compared];
        let new = &past[first..first + short.len()];
        let old = &past[self.compared + first..self.compared + first + short.len()];
        for ((sum, new), old) in short.iter_mut().zip(new).zip(old) {
            *sum += x * new - leaving * old;
        }
        // From there it is the period itself: what leaves is one period old,
        // and is compared with what is two periods old.
        let first = first + short.len();
        let new = &past[first..first + long.len()];
        let old = &self.halves[self.odd].newest()[first..first + long.len()];
        for ((sum, new), old) in long.iter_mut().zip(new).zip(old) {
            *sum += new * (x - old);
        }
    }

    fn length(&self, period: usize) -> usize {
        self.compared.max(period)
    }

    /// The energy of `length` samples that end `age` samples ago.
    #[inline]
    fn energy(&self, age: usize, length: usize) -> f64 {
        let at = self.past.at;
        self.energy[at + age].wrapping_sub(self.energy[at + age + length]) as f64
    }

    /// Where the fits peak near `index`, and how high.
    fn peak(&self, index: usize) -> (f64, f64) {
        let [a, b, c] = [self.fits[index - 1], self.fits[index], self.fits[index + 1]];
        let bend = a - 2.0 * b + c;
        let off = if bend < 0.0 {
            (0.5 * (a - c) / bend).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        (
            (self.shortest + index) as f64 + off,
            b - 0.25 * (a - c) * off,
        )
    }

    fn answer(&mut self) -> Heard {
        let level = self.energy(0, self.compared) / (self.compared as f64 * SCALE * SCALE);
        if level < QUIET {
            self.forget();
            return Heard::Quiet;
        }
        for index in 0..self.sums.len() {
            let period = self.shortest + index;
            let length = self.length(period);
            let both = self.energy(0, length) + self.energy(period, length);
            // The small part keeps silence from fitting itself.
            self.fits[index] = 2.0 * self.sums[index] / (both + SCALE * SCALE * 1e-6);
        }
        let is_peak = |fits: &[f64], i: usize| fits[i] > fits[i - 1] && fits[i] >= fits[i + 1];
        let inner = 1..self.fits.len() - 1;
        let best = inner
            .clone()
            .filter(|i| is_peak(&self.fits, *i))
            .map(|i| self.fits[i])
            .fold(0.0, f64::max);
        let enough = if self.followed.is_some() {
            STAYS
        } else {
            STARTS
        };
        if best < enough {
            return self.no_note();
        }
        let mut choice = None;
        let mut near = None;
        for i in inner.filter(|i| is_peak(&self.fits, *i)) {
            let (period, fit) = self.peak(i);
            if choice.is_none() && fit >= best * NEARLY {
                choice = Some(period);
            }
            if let Some(followed) = self.followed
                && fit >= best * LOYAL
                && (period / followed - 1.0).abs() < 0.08
            {
                near = Some(period);
            }
        }
        let Some(choice) = choice else {
            return self.no_note();
        };
        self.lost_for = 0;
        let agrees = self
            .rival
            .is_some_and(|rival| (choice / rival - 1.0).abs() < 0.06);
        self.rival_for = if agrees { self.rival_for + 1 } else { 1 };
        self.rival = Some(choice);
        let period = match (self.followed, near) {
            (Some(_), Some(near))
                if (choice / near - 1.0).abs() < 0.01 || self.rival_for < PERSUADED =>
            {
                near
            }
            // Another note: once it is seen twice, there is nothing to wait for.
            _ if self.rival_for >= AGREED => choice,
            (Some(followed), None) => followed,
            _ => return Heard::Noise,
        };
        self.followed = Some(period);
        let length = self.compared as f64;
        Heard::Note {
            period: period / self.rate,
            age: 0.5 * (period + length.max(period)) / self.rate,
        }
    }

    fn no_note(&mut self) -> Heard {
        self.lost_for += 1;
        self.rival = None;
        self.rival_for = 0;
        match self.followed {
            Some(period) if self.lost_for < OVER => Heard::Note {
                period: period / self.rate,
                age: period / self.rate,
            },
            _ => {
                self.followed = None;
                Heard::Noise
            }
        }
    }

    fn forget(&mut self) {
        self.followed = None;
        self.rival = None;
        self.rival_for = 0;
        self.lost_for = 0;
    }
}
