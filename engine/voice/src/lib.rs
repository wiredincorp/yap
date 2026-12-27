//! What yap can say about a recording of a voice, and what it would do about
//! it. Everything here runs offline on audio the user chose: it opens no
//! device, no network connection and no file.
//!
//! * [`measure`] turns samples into a short list of numbers.
//! * [`catalog`] names every built-in effect setting with its range and unit.
//! * [`advise`] goes from the numbers and a goal to a chain, by fixed rules.
//! * [`render`] plays a chain over the recording and compares both.
//! * [`picture`] draws a spectrogram.

pub mod advise;
pub mod catalog;
pub mod measure;
pub mod picture;
pub mod render;
pub mod synth;

/// Interleaved stereo audio at one rate.
#[derive(Debug, Clone, Default)]
pub struct Clip {
    pub rate: u32,
    pub stereo: Vec<f32>,
}

impl Clip {
    pub fn frames(&self) -> usize {
        self.stereo.len() / 2
    }

    pub fn seconds(&self) -> f64 {
        self.frames() as f64 / f64::from(self.rate.max(1))
    }

    pub fn mono(&self) -> Vec<f32> {
        self.stereo
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[l, r]| 0.5 * (l + r))
            .collect()
    }

    /// The `seconds` with the most sound in them, or all of a shorter clip.
    pub fn busiest(&self, seconds: f64) -> Self {
        let want = (seconds * f64::from(self.rate)) as usize;
        if want == 0 || self.frames() <= want {
            return self.clone();
        }
        // Half a second at a time is close enough to choose by.
        let step = (self.rate as usize / 2).max(1);
        let energy: Vec<f64> = self
            .stereo
            .chunks(step * 2)
            .map(|part| part.iter().map(|x| f64::from(*x) * f64::from(*x)).sum())
            .collect();
        let span = want.div_ceil(step);
        let best = (0..=energy.len().saturating_sub(span))
            .max_by(|a, b| {
                let sum = |at: usize| energy[at..at + span].iter().sum::<f64>();
                // The first of equals.
                sum(*a).total_cmp(&sum(*b)).then(b.cmp(a))
            })
            .unwrap_or(0);
        let from = (best * step).min(self.frames() - want);
        Self {
            rate: self.rate,
            stereo: self.stereo[from * 2..(from + want) * 2].to_vec(),
        }
    }
}

pub(crate) fn db(linear: f64) -> f64 {
    20.0 * linear.max(1e-9).log10()
}

pub(crate) fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}
