//! Moves the voice up or down in pitch without changing its speed.
//!
//! The input goes into a short ring that is read faster (up) or slower (down)
//! than it is written. Before the read position runs out of room it jumps by a
//! whole number of the voice's own periods, found by comparing the signal with
//! itself, and fades over. That keeps the delay to about 10 ms, where a
//! frequency-domain shifter needs several times that.

use std::f64::consts::PI;

/// The most it moves, in semitones either way.
pub const MAX_SEMITONES: f32 = 24.0;
/// About what it holds the voice back, in milliseconds.
const DELAY_MS: f64 = 10.0;
/// How far a jump goes: at least a period of a low voice fits in.
const SHORTEST_JUMP_MS: f64 = 3.0;
const LONGEST_JUMP_MS: f64 = 15.0;
/// How much signal is compared to find a jump.
const COMPARED_MS: f64 = 10.0;
const FADE_MS: f64 = 5.0;
/// The ring in seconds: the longest delay, the comparison and a safe rest.
const RING_SECONDS: f64 = 0.08;
/// Samples the interpolation needs after the read position.
const AHEAD: f64 = 3.0;

/// The delay the effect adds, in samples.
pub fn delay_samples(sample_rate: u32) -> u32 {
    (DELAY_MS * f64::from(sample_rate) / 1000.0) as u32
}

/// A second-order low-pass; raising the pitch would fold what is above it back.
#[derive(Clone, Copy, Default)]
struct LowPass {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl LowPass {
    fn new(frequency: f64, q: f64, rate: f64) -> Self {
        let (sin, cos) = (2.0 * PI * frequency / rate).sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let side = (1.0 - cos) / 2.0 / a0;
        Self {
            b: [side, 2.0 * side, side],
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            z: [[0.0; 2]; 2],
        }
    }

    fn run(&mut self, channel: usize, x: f64) -> f64 {
        let z = &mut self.z[channel];
        let y = self.b[0] * x + z[0];
        z[0] = self.b[1] * x - self.a[0] * y + z[1];
        z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

#[derive(Clone)]
pub struct PitchShifter {
    /// The latest input, in a ring of a power of two frames.
    ring: Box<[[f32; 2]]>,
    /// Frames written so far, wrapping.
    written: usize,
    ratio: f64,
    /// How far behind the newest frame it reads.
    delay: f64,
    /// The position it is leaving, and how much of the fade is left.
    leaving: f64,
    fading: usize,
    fade: usize,
    shortest: usize,
    longest: usize,
    compared: usize,
    /// Every how many frames are compared: enough for a voice's fundamental.
    stride: usize,
    low_pass: Option<[LowPass; 2]>,
}

impl PitchShifter {
    pub fn new(semitones: f32, sample_rate: u32) -> Self {
        let rate = f64::from(sample_rate);
        let frames = |ms: f64| (ms * rate / 1000.0) as usize;
        let ratio = 2f64.powf(f64::from(semitones.clamp(-MAX_SEMITONES, MAX_SEMITONES)) / 12.0);
        // Far up, reading eats the room for a fade quickly.
        let fade = frames(FADE_MS / (ratio - 1.0).max(1.0)).max(1);
        // A jump has to win back more room than its fade uses.
        let used = (fade as f64 * (ratio - 1.0).abs() * 1.25) as usize;
        let mut shifter = Self {
            ring: vec![[0.0; 2]; ((RING_SECONDS * rate) as usize).next_power_of_two()]
                .into_boxed_slice(),
            written: 0,
            ratio,
            delay: 0.0,
            leaving: 0.0,
            fading: 0,
            fade,
            shortest: frames(SHORTEST_JUMP_MS).max(used),
            longest: frames(LONGEST_JUMP_MS),
            compared: frames(COMPARED_MS),
            stride: (sample_rate as usize / 12_000).max(1),
            low_pass: (ratio > 1.02).then(|| {
                let frequency = 0.45 * rate / ratio;
                [
                    LowPass::new(frequency, 0.541, rate),
                    LowPass::new(frequency, 1.307, rate),
                ]
            }),
        };
        shifter.delay = shifter.least() + shifter.longest as f64 / 2.0;
        shifter
    }

    /// Goes on with the sound another one of the same rate has heard.
    pub fn keep_history(&mut self, old: &Self) {
        if self.ring.len() != old.ring.len() {
            return;
        }
        self.ring.copy_from_slice(&old.ring);
        self.written = old.written;
        if let (Some(new), Some(old)) = (&mut self.low_pass, &old.low_pass) {
            for (new, old) in new.iter_mut().zip(old) {
                new.z = old.z;
            }
        }
        self.delay = old
            .delay
            .clamp(self.least(), self.least() + self.longest as f64);
        self.fading = 0;
    }

    /// About how late it is while it runs, in frames: halfway between the
    /// least and the most it can be.
    pub fn typical_delay(&self) -> f64 {
        self.least() + self.longest as f64 / 2.0
    }

    /// Moves on to another pitch without a break, for changes too small to
    /// need the low-pass (up to about a third of a semitone up).
    pub fn retune(&mut self, semitones: f32) {
        self.ratio = 2f64.powf(f64::from(semitones) / 12.0);
        self.delay = self
            .delay
            .clamp(self.least(), self.least() + self.longest as f64);
    }

    /// The least delay that leaves room for a fade.
    fn least(&self) -> f64 {
        AHEAD + self.fade as f64 * (self.ratio - 1.0).max(0.0)
    }

    pub fn process(&mut self, left: &mut [f64], right: &mut [f64]) {
        for (l, r) in left.iter_mut().zip(right) {
            [*l, *r] = self.shift([*l, *r]);
        }
    }

    /// For a single channel; the other one stays silent.
    pub fn process_mono(&mut self, samples: &mut [f64]) {
        for sample in samples {
            [*sample] = self.shift([*sample]);
        }
    }

    #[inline(always)]
    fn shift<const N: usize>(&mut self, mut frame: [f64; N]) -> [f64; N] {
        if let Some(stages) = &mut self.low_pass {
            for stage in stages {
                for (channel, sample) in frame.iter_mut().enumerate() {
                    *sample = stage.run(channel, *sample);
                }
            }
        }
        let mask = self.ring.len() - 1;
        for (kept, sample) in self.ring[self.written & mask].iter_mut().zip(frame) {
            *kept = sample as f32;
        }
        self.written = self.written.wrapping_add(1);

        let mut out = self.read(self.delay);
        if self.fading > 0 {
            let old: [f64; N] = self.read(self.leaving);
            let share = self.fading as f64 / (self.fade + 1) as f64;
            for (out, old) in out.iter_mut().zip(old) {
                *out += (old - *out) * share;
            }
            self.fading -= 1;
            self.leaving += 1.0 - self.ratio;
        }
        self.delay += 1.0 - self.ratio;
        let up = self.ratio > 1.0;
        let least = self.least();
        let out_of_room = if up {
            self.delay <= least
        } else {
            self.delay >= least + self.longest as f64
        };
        if self.fading == 0 && out_of_room {
            let jump = self.best_jump(up) as f64;
            self.leaving = self.delay;
            self.delay += if up { jump } else { -jump };
            self.fading = self.fade;
        }
        out
    }

    /// The frame `delay` behind the newest, between samples by a cubic.
    #[inline(always)]
    fn read<const N: usize>(&self, delay: f64) -> [f64; N] {
        let mask = self.ring.len() - 1;
        // Rounded up. `ceil` is a call into a library on the processors yap
        // is built for.
        let mut whole = delay as usize;
        whole += usize::from(whole as f64 != delay);
        let t = whole as f64 - delay;
        let at = self.written.wrapping_sub(1 + whole);
        let p = [
            self.ring[at.wrapping_sub(1) & mask],
            self.ring[at & mask],
            self.ring[at.wrapping_add(1) & mask],
            self.ring[at.wrapping_add(2) & mask],
        ];
        std::array::from_fn(|channel| {
            let [a, b, c, d] = p.map(|frame| f64::from(frame[channel]));
            b + 0.5
                * t
                * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
        })
    }

    fn mono(&self, delay: usize) -> f32 {
        let frame = self.ring[self.written.wrapping_sub(1 + delay) & (self.ring.len() - 1)];
        frame[0] + frame[1]
    }

    /// The jump, back or forward, after which the signal looks most alike.
    fn best_jump(&self, back: bool) -> usize {
        let from = self.delay as usize;
        let alike = |jump: usize, stride: usize| {
            let to = if back { from + jump } else { from - jump };
            let (mut product, mut energy) = (0.0f32, 1e-9f32);
            for offset in (0..self.compared).step_by(stride) {
                let (a, b) = (self.mono(from + offset), self.mono(to + offset));
                product += a * b;
                energy += b * b;
            }
            product / energy.sqrt()
        };
        let longest = if back {
            self.longest
        } else {
            self.longest.min(from)
        };
        let mut best = (longest, 0.0);
        for jump in (self.shortest..=longest).step_by(self.stride) {
            let score = alike(jump, self.stride);
            if score > best.1 {
                best = (jump, score);
            }
        }
        if self.stride > 1 && best.1 > 0.0 {
            let around = best.0.saturating_sub(self.stride - 1).max(self.shortest)
                ..=(best.0 + self.stride - 1).min(longest);
            best.1 = 0.0;
            for jump in around {
                let score = alike(jump, self.stride);
                if score > best.1 {
                    best = (jump, score);
                }
            }
        }
        best.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// A voice-like tone: a fundamental and falling harmonics.
    fn tone(frequency: f64, frames: usize) -> Vec<f64> {
        (0..frames)
            .map(|i| {
                let t = i as f64 / f64::from(RATE);
                (1..=6)
                    .map(|h| (2.0 * PI * frequency * f64::from(h) * t).sin() / f64::from(h))
                    .sum::<f64>()
                    * 0.2
            })
            .collect()
    }

    fn shifted(semitones: f32, input: &[f64]) -> Vec<f64> {
        let mut shifter = PitchShifter::new(semitones, RATE);
        let (mut left, mut right) = (input.to_vec(), input.to_vec());
        for (l, r) in left.chunks_mut(37).zip(right.chunks_mut(37)) {
            shifter.process(l, r);
        }
        assert_eq!(left, right, "both sides move together");
        left
    }

    /// The period with the strongest autocorrelation, as a frequency.
    fn frequency(signal: &[f64], from: f64, to: f64) -> f64 {
        let rate = f64::from(RATE);
        let mut best = (0, f64::MIN);
        for lag in (rate / to) as usize..=(rate / from) as usize {
            let score: f64 = signal.iter().zip(&signal[lag..]).map(|(a, b)| a * b).sum();
            if score > best.1 {
                best = (lag, score);
            }
        }
        rate / best.0 as f64
    }

    fn rms(signal: &[f64]) -> f64 {
        (signal.iter().map(|s| s * s).sum::<f64>() / signal.len() as f64).sqrt()
    }

    #[test]
    fn a_voice_moves_by_the_semitones_asked_for_and_keeps_its_level() {
        for voice in [95.0, 180.0, 260.0] {
            let input = tone(voice, 24_000);
            for semitones in [-24.0f32, -12.0, -5.0, 3.0, 7.0, 12.0, 24.0] {
                let out = &shifted(semitones, &input)[8_000..20_000];
                let wanted = voice * 2f64.powf(f64::from(semitones) / 12.0);
                let found = frequency(out, wanted * 0.75, wanted * 1.4);
                assert!(
                    (found / wanted - 1.0).abs() < 0.03,
                    "{voice} Hz by {semitones}: {found:.1} instead of {wanted:.1} Hz"
                );
                let level = rms(out) / rms(&input);
                assert!(
                    (0.8..1.2).contains(&level),
                    "{voice} Hz by {semitones}: level {level:.2}"
                );
            }
        }
    }

    #[test]
    fn it_never_clicks_or_reads_what_is_not_there() {
        let input = tone(140.0, 48_000);
        for semitones in [-24.0f32, -12.0, 0.5, 12.0, 24.0] {
            let out = shifted(semitones, &input);
            let steepest = |s: &[f64]| {
                s.windows(2)
                    .fold(0.0, |m, w| f64::max(m, (w[1] - w[0]).abs()))
            };
            let ratio = 2f64.powf(f64::from(semitones) / 12.0).max(1.0);
            assert!(out.iter().all(|s| s.is_finite()));
            assert!(
                steepest(&out[4_000..]) < steepest(&input) * ratio * 1.6,
                "a jump is heard at {semitones}"
            );
        }
    }

    #[test]
    fn the_delay_stays_near_what_is_reported() {
        for semitones in [-24.0f32, -12.0, -1.0, 1.0, 12.0, 24.0] {
            let mut shifter = PitchShifter::new(semitones, RATE);
            let input = tone(120.0, 48_000);
            let (mut sum, mut most) = (0.0, 0.0f64);
            for sample in &input {
                shifter.process(&mut [*sample], &mut [*sample]);
                sum += shifter.delay;
                most = most.max(shifter.delay);
                assert!(shifter.delay >= 0.0);
            }
            let ms = |frames: f64| frames * 1000.0 / f64::from(RATE);
            let mean = ms(sum / input.len() as f64);
            assert!((3.0..14.0).contains(&mean), "{semitones}: {mean:.1} ms");
            assert!(ms(most) < 30.0);
        }
    }

    #[test]
    fn a_change_goes_on_from_what_was_heard() {
        let input = tone(150.0, 9_600);
        let mut old = PitchShifter::new(5.0, RATE);
        old.process(&mut input[..4_800].to_vec(), &mut input[..4_800].to_vec());
        let mut new = PitchShifter::new(6.0, RATE);
        new.keep_history(&old);
        let mut out = input[4_800..].to_vec();
        new.process(&mut out, &mut input[4_800..].to_vec());
        assert!(
            rms(&out[..240]) > 0.5 * rms(&input),
            "no gap after a change"
        );
    }
}
