//! A made-up voice for tests and the demo: nobody's recording. Pulses at a
//! gliding pitch through three formants, S sounds, pauses and a steady hiss.

use crate::Clip;

#[derive(Debug, Clone, Copy)]
pub struct Voice {
    pub pitch_hz: f64,
    /// Loudest samples of the voice, in dBFS.
    pub peak_db: f64,
    /// RMS of the room, in dBFS.
    pub noise_db: f64,
    /// S sounds against their usual level.
    pub s_db: f64,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            pitch_hz: 140.0,
            peak_db: -5.0,
            noise_db: -84.0,
            s_db: -14.0,
        }
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

/// A band-pass with unity gain at its middle.
struct Resonance {
    b0: f64,
    a: [f64; 2],
    z: [f64; 2],
}

impl Resonance {
    fn new(hz: f64, q: f64, rate: f64) -> Self {
        let (sin, cos) = (std::f64::consts::TAU * hz / rate).sin_cos();
        let alpha = sin / (2.0 * q);
        Self {
            b0: alpha / (1.0 + alpha),
            a: [-2.0 * cos / (1.0 + alpha), (1.0 - alpha) / (1.0 + alpha)],
            z: [0.0; 2],
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z[0];
        self.z[0] = self.z[1] - self.a[0] * y;
        self.z[1] = -self.b0 * x - self.a[1] * y;
        y
    }
}

pub fn noise(rate: u32, seconds: f64, rms: f64) -> Clip {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    // Uniform noise from -1 to 1 has an RMS of 1/√3.
    let gain = rms * 3f64.sqrt();
    let stereo = (0..(f64::from(rate) * seconds) as usize)
        .flat_map(|_| [(random.next() * gain) as f32; 2])
        .collect();
    Clip { rate, stereo }
}

pub fn voice(rate: u32, seconds: f64, voice: &Voice) -> Clip {
    let hz = f64::from(rate);
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut formants = [(480.0, 0.0), (1450.0, -7.0), (2700.0, -11.0)]
        .map(|(f, gain): (f64, f64)| (Resonance::new(f, 5.0, hz), 10f64.powf(gain / 20.0)));
    let mut hiss = Resonance::new(6800.0f64.min(hz * 0.4), 1.6, hz);
    let s_gain = 10f64.powf(voice.s_db / 20.0);
    let mut phase = 0.0;
    let mut peak = 1e-9f64;
    let samples: Vec<f64> = (0..(hz * seconds) as usize)
        .map(|index| {
            let t = index as f64 / hz;
            // Four syllables a second, the fourth of which begins with an S;
            // the last 0.8 s of every four are a pause.
            let place = t * 4.0;
            let (syllable, number) = (place.fract(), place as u64);
            let paused = t % 4.0 > 3.2;
            let is_s = number % 4 == 3 && syllable < 0.4 && !paused;
            let loud = 0.65 + 0.35 * (t * 1.7).sin();
            let bump = |x: f64| (x * std::f64::consts::PI).sin().powi(2);
            let open = if paused || is_s {
                0.0
            } else {
                bump(syllable) * loud
            };
            phase += voice.pitch_hz * (1.0 + 0.12 * (t * 2.3).sin()) / hz;
            let pulse = if phase >= 1.0 {
                phase -= 1.0;
                hz / voice.pitch_hz * 0.05
            } else {
                0.0
            };
            let white = random.next();
            let source = (pulse + 0.05 * white) * open;
            let sung: f64 = formants
                .iter_mut()
                .map(|(f, gain)| f.run(source) * *gain)
                .sum();
            peak = peak.max(sung.abs());
            let s = hiss.run(if is_s {
                white * bump(syllable / 0.4)
            } else {
                0.0
            });
            sung + s * 0.5 * s_gain
        })
        .collect();
    // Turned to its level by the voice alone, so louder S sounds stay louder.
    let gain = 10f64.powf(voice.peak_db / 20.0) / peak;
    let room = 10f64.powf(voice.noise_db / 20.0) * 3f64.sqrt();
    let stereo = samples
        .iter()
        .flat_map(|x| [(x * gain + random.next() * room) as f32; 2])
        .collect();
    Clip { rate, stereo }
}
