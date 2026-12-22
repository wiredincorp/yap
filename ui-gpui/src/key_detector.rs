//! Estimates the musical key of what plays through the headphone path, from
//! its spectrum before any EQ. A port of the WinUI app's `PlaybackKey`.

use std::time::Instant;

use crate::ipc::SPECTRUM_BINS;

pub const NOTES: [&str; 12] = [
    "C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B",
];
// Krumhansl-Kessler profiles, by semitones from the tonic.
const MAJOR: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const MINOR: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];

#[derive(Default)]
pub struct KeyDetector {
    chroma: [f64; 12],
    last_frame: Option<Instant>,
    last_tone: Option<Instant>,
    seconds: f64,
    frames: u32,
    pub estimate: Option<String>,
    pub hears_sound: bool,
}

impl KeyDetector {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Each note's share of the strongest one, 0 to 1.
    pub fn levels(&self) -> [f32; 12] {
        let top = self.chroma.iter().copied().fold(1e-9, f64::max);
        self.chroma.map(|value| (value / top) as f32)
    }

    pub fn observe(&mut self, spectrum: &[f32], now: Instant) {
        if spectrum.len() != SPECTRUM_BINS {
            return self.clear();
        }
        let elapsed = self
            .last_frame
            .map_or(0.0, |last| (now - last).as_secs_f64());
        if elapsed > 0.75 {
            self.clear();
        }
        self.last_frame = Some(now);
        let loudest = spectrum
            .iter()
            .copied()
            .filter(|db| db.is_finite())
            .fold(-200.0, f32::max);
        if loudest < -65.0 {
            return self.clear();
        }
        self.hears_sound = true;
        let mut notes = [0.0f64; 12];
        for i in 3..SPECTRUM_BINS - 3 {
            let hz = 20.0 * 1000f64.powf(i as f64 / (SPECTRUM_BINS - 1) as f64);
            // The FFT cannot separate semitones in the low bass.
            if !(150.0..=2500.0).contains(&hz) {
                continue;
            }
            let (left, db, right) = (spectrum[i - 1], spectrum[i], spectrum[i + 1]);
            let prominence = db - spectrum[i - 3].max(spectrum[i + 3]);
            if !(db > left && db >= right && db >= loudest - 32.0 && prominence >= 4.0) {
                continue;
            }
            let offset = 0.5 * f64::from(left - right) / f64::from(left - 2.0 * db + right);
            let semitone = 69.0
                + 12.0 * (hz / 440.0).log2()
                + offset * 12.0 * 1000f64.log2() / (SPECTRUM_BINS - 1) as f64;
            if !semitone.is_finite() {
                continue;
            }
            let note = semitone.round();
            notes[(note as i32).rem_euclid(12) as usize] += 10f64
                .powf(f64::from(db - loudest) / 40.0)
                * f64::from(prominence / 12.0).min(1.0)
                * (1.0 - (semitone - note).abs())
                * (800.0 / hz).min(1.0);
        }
        let total: f64 = notes.iter().sum();
        if total < 0.1 {
            if self
                .last_tone
                .is_none_or(|last| (now - last).as_secs_f64() > 0.5)
            {
                *self = Self {
                    last_frame: Some(now),
                    hears_sound: true,
                    ..Self::default()
                };
            }
            return;
        }
        self.last_tone = Some(now);
        let dt = if self.frames == 0 {
            0.0
        } else {
            elapsed.min(0.125)
        };
        let decay = (-dt / 3.0).exp();
        for (sum, note) in self.chroma.iter_mut().zip(notes) {
            *sum = *sum * decay + note / total;
        }
        self.seconds += dt;
        self.frames += 1;
        if self.seconds >= 1.8 && self.frames >= 18 {
            self.estimate = self.best_match();
        }
    }

    fn best_match(&self) -> Option<String> {
        let sum: f64 = self.chroma.iter().sum();
        let squares: f64 = self.chroma.iter().map(|v| v * v).sum();
        let strong = self.chroma.iter().filter(|v| **v > sum * 0.075).count();
        let norm = (squares - sum * sum / 12.0).max(0.0).sqrt();
        if strong < 3 || norm < sum * 0.1 {
            return None;
        }
        let mut scores: Vec<(f64, usize, &str)> = Vec::with_capacity(24);
        for (profile, mode) in [(MAJOR, "major"), (MINOR, "minor")] {
            let mean = profile.iter().sum::<f64>() / 12.0;
            let size = profile
                .iter()
                .map(|v| (v - mean).powi(2))
                .sum::<f64>()
                .sqrt();
            for key in 0..12 {
                let score = (0..12)
                    .map(|j| self.chroma[(key + j) % 12] * (profile[j] - mean) / size)
                    .sum::<f64>();
                scores.push((score / norm, key, mode));
            }
        }
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (best, key, mode) = scores[0];
        (best >= 0.66 && best - scores[1].0 >= 0.07).then(|| format!("{} {mode}", NOTES[key]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn hears_c_major_and_forgets_it_in_silence() {
        let mut spectrum = vec![-90.0f32; SPECTRUM_BINS];
        // C, D, E, F, G, A and B, the tonic triad louder.
        for (midi, db) in [
            (60, -10.0),
            (62, -22.0),
            (64, -12.0),
            (65, -20.0),
            (67, -10.0),
            (69, -20.0),
            (71, -24.0),
            (72, -10.0),
        ] {
            let hz = 440.0 * 2f64.powf(f64::from(midi - 69) / 12.0);
            let bin = ((hz / 20.0).log2() / 1000f64.log2() * (SPECTRUM_BINS - 1) as f64).round();
            spectrum[bin as usize] = db;
        }
        let mut detector = KeyDetector::default();
        let start = Instant::now();
        for i in 0..80 {
            detector.observe(&spectrum, start + Duration::from_millis(33 * i));
        }
        assert_eq!(detector.estimate.as_deref(), Some("C major"));
        detector.observe(
            &vec![-120.0; SPECTRUM_BINS],
            start + Duration::from_millis(33 * 81),
        );
        assert!(detector.estimate.is_none() && !detector.hears_sound);
    }
}
