//! Test signals at 48 kHz and measures of them, shared by the unit tests and
//! `tests/high_quality_service.rs`, which includes this file by its path.

use std::f64::consts::PI;

const RATE: f64 = 48_000.0;

/// The root mean square of `x`.
pub fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}

/// Repeatable white noise in -1 to 1.
pub fn white_noise(frames: usize, seed: u64) -> Vec<f64> {
    let mut state = seed | 1;
    (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
        })
        .collect()
}

/// A sung vowel at 48 kHz: glottal pulses at `pitch_hz` with a little
/// vibrato, through three formant resonators, peaking at `peak`. "Ah" is
/// (730, 1090, 2440) Hz, "ee" (270, 2290, 3010) Hz.
pub fn vowel(frames: usize, pitch_hz: f64, formants: [f64; 3], peak: f64) -> Vec<f64> {
    let rate = RATE;
    let mut phase = 0.0;
    let source: Vec<f64> = (0..frames)
        .map(|i| {
            let t = i as f64 / rate;
            phase += pitch_hz * (1.0 + 0.03 * (2.0 * PI * 5.0 * t).sin()) / rate;
            phase -= phase.floor();
            let pulse = if phase < 0.4 {
                (PI * phase / 0.4).sin()
            } else {
                0.0
            };
            pulse - 0.4
        })
        .collect();
    let mut out = vec![0.0; frames];
    for (formant, bandwidth) in formants.into_iter().zip([90.0, 110.0, 170.0]) {
        let r = (-PI * bandwidth / rate).exp();
        let theta = 2.0 * PI * formant / rate;
        let (a1, a2) = (-2.0 * r * theta.cos(), r * r);
        let (mut y1, mut y2) = (0.0, 0.0);
        for (out, &x) in out.iter_mut().zip(&source) {
            let y = x - a1 * y1 - a2 * y2;
            (y2, y1) = (y1, y);
            *out += y * (1.0 - r);
        }
    }
    let top = out.iter().fold(0.0f64, |a, b| a.max(b.abs()));
    // A 10 ms rise, like a spoken vowel.
    out.iter()
        .enumerate()
        .map(|(i, v)| v / top * peak * (i as f64 / 480.0).min(1.0))
        .collect()
}

/// Vowels in half-second syllables with half-second gaps, at 48 kHz,
/// starting with a gap.
pub fn syllables(seconds: usize, peak: f64) -> Vec<f64> {
    let half = RATE as usize / 2;
    let ah = vowel(half, 140.0, [730.0, 1_090.0, 2_440.0], peak);
    (0..seconds * 2)
        .flat_map(|index| {
            if index % 2 == 0 {
                vec![0.0; half]
            } else {
                ah.clone()
            }
        })
        .collect()
}

/// The lag of `output` against `input`, up to `max_lag`, with the highest
/// cross-correlation over `range` of the input.
pub fn lag(input: &[f64], output: &[f64], range: std::ops::Range<usize>, max_lag: usize) -> usize {
    (0..max_lag)
        .max_by(|&a, &b| {
            let corr =
                |lag: usize| -> f64 { range.clone().map(|i| input[i] * output[i + lag]).sum() };
            corr(a).total_cmp(&corr(b))
        })
        .unwrap()
}
