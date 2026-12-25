//! A singer made of numbers, and an ear that is slow but exact.
#![allow(dead_code)]

use std::f64::consts::PI;

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

pub fn hz(note: f64) -> f64 {
    440.0 * 2f64.powf((note - 69.0) / 12.0)
}
pub fn note(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// Formants of ah, ee and oo.
pub const VOWELS: [[(f64, f64); 4]; 3] = [
    [
        (700.0, 90.0),
        (1150.0, 100.0),
        (2500.0, 140.0),
        (3500.0, 200.0),
    ],
    [
        (290.0, 60.0),
        (2250.0, 120.0),
        (3000.0, 160.0),
        (3600.0, 200.0),
    ],
    [
        (330.0, 60.0),
        (800.0, 90.0),
        (2300.0, 140.0),
        (3400.0, 200.0),
    ],
];

/// Sings `pitch(t)` (in semitones; NaN is a pause) on a vowel, with a little
/// breath and unsteadiness.
pub fn sing(rate: f64, seconds: f64, vowel: usize, pitch: impl Fn(f64) -> f64) -> Vec<f32> {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let frames = (rate * seconds) as usize;
    let mut phase = 0.0;
    let mut wobble = 0.0;
    let mut loud: f64 = 0.0;
    let mut flow_before = 0.0;
    let mut z = [[0.0f64; 2]; 4];
    let mut out = Vec::with_capacity(frames);
    for i in 0..frames {
        let p = pitch(i as f64 / rate);
        let on = !p.is_nan();
        loud += (f64::from(u8::from(on)) - loud) * (1.0 / (0.004 * rate));
        if on {
            wobble += (rng.next() * 0.15 - wobble) * (60.0 / rate);
            phase += hz(p + wobble) / rate;
            if phase >= 1.0 {
                phase -= 1.0;
            }
        }
        // A Rosenberg pulse: opens, closes faster, rests.
        let flow = if phase < 0.4 {
            0.5 * (1.0 - (PI * phase / 0.4).cos())
        } else if phase < 0.56 {
            (0.5 * PI * (phase - 0.4) / 0.16).cos()
        } else {
            0.0
        };
        let mut x = (flow - flow_before) * rate / 8000.0 + 0.004 * rng.next();
        flow_before = flow;
        for ((f, width), z) in VOWELS[vowel].iter().zip(&mut z) {
            let r = (-PI * width / rate).exp();
            let a1 = -2.0 * r * (2.0 * PI * f / rate).cos();
            let y = (1.0 + a1 + r * r) * x - a1 * z[0] - r * r * z[1];
            z[1] = z[0];
            z[0] = y;
            x = y;
        }
        out.push((x * loud * 0.8) as f32);
    }
    out
}

/// Runs a mono voice through a tuner in blocks of `block`.
pub fn tuned(tuner: &mut yap_tune::Tuner, voice: &[f32], block: usize) -> Vec<f32> {
    let mut out = voice.to_vec();
    for part in out.chunks_mut(block) {
        tuner.process(part, None);
    }
    out
}

/// The pitch around `at` seconds, in semitones, near `about`: the best match
/// of a 60 ms stretch with itself at the full rate.
pub fn listen(sound: &[f32], rate: f64, at: f64, about: f64) -> f64 {
    let middle = (at * rate) as usize;
    let half = (0.030 * rate) as usize;
    let expected = rate / hz(about);
    let (low, high) = ((expected * 0.92) as usize, (expected * 1.08) as usize + 1);
    let from = middle - half - high / 2;
    let fit = |lag: usize| -> f64 {
        let (mut both, mut energy) = (0.0, 1e-12);
        for i in from..from + 2 * half {
            let (a, b) = (f64::from(sound[i]), f64::from(sound[i + lag]));
            both += a * b;
            energy += a * a + b * b;
        }
        2.0 * both / energy
    };
    let fits: Vec<f64> = (low - 1..=high + 1).map(fit).collect();
    let best = (1..fits.len() - 1)
        .max_by(|a, b| fits[*a].total_cmp(&fits[*b]))
        .unwrap();
    let (a, b, c) = (fits[best - 1], fits[best], fits[best + 1]);
    let off = 0.5 * (a - c) / (a - 2.0 * b + c);
    note(rate / ((low - 1 + best) as f64 + off))
}

/// The biggest step between neighbouring samples, for clicks.
pub fn roughest(sound: &[f32]) -> f32 {
    sound
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}
