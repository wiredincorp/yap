//! What the equalizer on screen does: the sound just before and just after
//! that one effect, as spectra, and how far its dynamic bands move now.
//!
//! There is one, for whichever chain is looked at. The audio thread copies
//! into a ring that never fills; the FFT runs on the control side, in
//! [`EqScope::read`].

use std::f64::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};
use serde::Deserialize;

use crate::analysis::{FLOOR_DB, HIGHEST_HZ, LOWEST_HZ};
use crate::chain::MAX_EQ_BANDS;

/// Display points of each spectrum, log-spaced over the hearing range.
pub const POINTS: usize = 512;
/// Frames the ring keeps: twice the largest FFT, so what is read is not
/// overwritten meanwhile.
const RING: usize = 1 << 14;
/// Left and right, before and after.
const LANES: usize = 4;

/// The chains that can be looked at besides the mixer's channels, which go
/// by their own keys.
pub const MIC: u64 = u64::MAX;
pub const HEADPHONES: u64 = u64::MAX - 1;

struct Probe {
    /// The chain looked at, or 0 for none.
    chain: AtomicU64,
    stage: AtomicUsize,
    rate: AtomicU32,
    /// Frames the audio thread still copies; every [`EqScope::read`] tops it
    /// up, so nothing is copied once nobody looks.
    left: AtomicUsize,
    /// Frames written so far, wrapping.
    written: AtomicUsize,
    samples: [[AtomicU32; RING]; LANES],
    bands: [AtomicU32; MAX_EQ_BANDS],
}

static PROBE: Probe = Probe {
    chain: AtomicU64::new(0),
    stage: AtomicUsize::new(0),
    rate: AtomicU32::new(0),
    left: AtomicUsize::new(0),
    written: AtomicUsize::new(0),
    samples: [const { [const { AtomicU32::new(0) }; RING] }; LANES],
    bands: [const { AtomicU32::new(0) }; MAX_EQ_BANDS],
};

/// The effect of chain `key` that is looked at, if it is one of this chain's.
/// Called on the audio thread, like the functions below.
#[inline]
pub(crate) fn wanted(key: u64) -> Option<usize> {
    (key != 0
        && PROBE.chain.load(Ordering::Relaxed) == key
        && PROBE.left.load(Ordering::Relaxed) > 0)
        .then(|| PROBE.stage.load(Ordering::Relaxed))
}

fn write(lanes: [usize; 2], left: &[f64], right: &[f64]) {
    let start = PROBE.written.load(Ordering::Relaxed);
    for (lane, samples) in lanes.into_iter().zip([left, right]) {
        for (index, sample) in samples.iter().enumerate() {
            let slot = &PROBE.samples[lane][(start + index) % RING];
            slot.store((*sample as f32).to_bits(), Ordering::Relaxed);
        }
    }
}

#[inline]
pub(crate) fn before(left: &[f64], right: &[f64]) {
    write([0, 1], left, right);
}

/// Ends what [`before`] began, with as many samples.
#[inline]
pub(crate) fn after(left: &[f64], right: &[f64], rate: u32) {
    write([2, 3], left, right);
    PROBE.rate.store(rate, Ordering::Relaxed);
    let frames = PROBE.left.load(Ordering::Relaxed);
    PROBE
        .left
        .store(frames.saturating_sub(left.len()), Ordering::Relaxed);
    PROBE.written.fetch_add(left.len(), Ordering::Release);
}

#[inline]
pub(crate) fn band(index: usize, moved_db: f32) {
    if let Some(slot) = PROBE.bands.get(index) {
        slot.store(moved_db.to_bits(), Ordering::Relaxed);
    }
}

/// How many samples one spectrum is made of: more tell low tones apart
/// better and follow the sound more slowly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Detail {
    Low,
    Medium,
    #[default]
    High,
    Maximum,
}

impl Detail {
    fn size(self) -> usize {
        match self {
            Self::Low => 1024,
            Self::Medium => 2048,
            Self::High => 4096,
            Self::Maximum => 8192,
        }
    }
}

/// How fast a spectrum falls back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Speed {
    Slow,
    #[default]
    Medium,
    Fast,
}

impl Speed {
    /// Seconds to fall most of the way.
    fn fall(self) -> f32 {
        match self {
            Self::Slow => 0.7,
            Self::Medium => 0.25,
            Self::Fast => 0.08,
        }
    }
}

/// Seconds to rise most of the way.
const RISE: f32 = 0.025;
/// Without audio for this long, the spectra fall.
const QUIET_S: f32 = 0.15;
/// Taken for the rate of an effect that has not run yet.
const USUAL_RATE: u32 = 48_000;

/// Levels in dB at [`POINTS`] frequencies, 0 dB for a full-scale tone in both
/// channels. No display tilt is applied.
#[derive(Debug, Clone)]
pub struct Reading {
    /// The rate the effect runs at, or 0 while it has not run.
    pub sample_rate: u32,
    pub before: Vec<f32>,
    pub after: Vec<f32>,
    /// How far each band's gain is moved now, in dB.
    pub bands: [f32; MAX_EQ_BANDS],
}

/// The frequency of point `index`.
pub fn point_hz(index: usize) -> f64 {
    LOWEST_HZ * (HIGHEST_HZ / LOWEST_HZ).powf(index as f64 / (POINTS - 1) as f64)
}

struct Plan {
    detail: Detail,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// Makes a full-scale tone 1.
    norm: f32,
    input: Vec<f32>,
    output: Vec<Complex32>,
    /// Power of each FFT bin, in dB.
    levels: Vec<f32>,
}

impl Plan {
    fn new(detail: Detail) -> Self {
        let size = detail.size();
        let fft = RealFftPlanner::new().plan_fft_forward(size);
        let window: Vec<f32> = (0..size)
            .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / size as f64).cos()) as f32)
            .collect();
        Self {
            detail,
            norm: 2.0 / window.iter().sum::<f32>(),
            window,
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            levels: vec![FLOOR_DB; size / 2 + 1],
            fft,
        }
    }

    /// The levels of two lanes of the ring together, up to `end`, with what
    /// is older than `since` taken as silence.
    fn measure(&mut self, lanes: [usize; 2], since: usize, end: usize) {
        self.levels.fill(0.0);
        let size = self.input.len();
        let fresh = end.wrapping_sub(since).min(size);
        for lane in lanes {
            for (index, (slot, window)) in self.input.iter_mut().zip(&self.window).enumerate() {
                *slot = if index < size - fresh {
                    0.0
                } else {
                    let at = end.wrapping_sub(size - index) % RING;
                    f32::from_bits(PROBE.samples[lane][at].load(Ordering::Relaxed)) * window
                };
            }
            if self.fft.process(&mut self.input, &mut self.output).is_ok() {
                for (level, bin) in self.levels.iter_mut().zip(&self.output) {
                    *level += 0.5 * bin.norm_sqr() * self.norm * self.norm;
                }
            }
        }
        for level in &mut self.levels {
            *level = (10.0 * level.max(1e-14).log10()).max(FLOOR_DB);
        }
    }

    /// The level at `hz`: the loudest of the bins a display point covers, or
    /// on a smooth curve through them where they are further apart.
    fn level(&self, hz: f64, rate: f64) -> f32 {
        let last = self.levels.len() - 1;
        let spacing = rate / self.input.len() as f64;
        let half = (HIGHEST_HZ / LOWEST_HZ).powf(0.5 / (POINTS - 1) as f64);
        let (low, high) = (
            (hz / half / spacing).ceil() as usize,
            (hz * half / spacing).floor() as usize,
        );
        if low > last {
            return FLOOR_DB;
        }
        if low <= high {
            let bins = &self.levels[low..=high.min(last)];
            return bins.iter().copied().fold(FLOOR_DB, f32::max);
        }
        let at = hz / spacing;
        let (index, part) = (at as usize, at.fract() as f32);
        let bin = |back: usize, on: usize| self.levels[(index + on).saturating_sub(back).min(last)];
        let [a, b, c, d] = [bin(1, 0), bin(0, 0), bin(0, 1), bin(0, 2)];
        b + 0.5
            * part
            * (c - a + part * (2.0 * a - 5.0 * b + 4.0 * c - d + part * (3.0 * (b - c) + d - a)))
    }
}

/// The control side: turns what the audio thread copied into spectra.
pub struct EqScope {
    plan: Plan,
    looked_at: (u64, usize),
    /// Where the ring stood when this effect was first looked at.
    since: usize,
    /// Where it stood at the last reading that found something new.
    end: usize,
    at: Instant,
    heard_at: Instant,
    before: Vec<f32>,
    after: Vec<f32>,
}

impl Default for EqScope {
    fn default() -> Self {
        Self {
            plan: Plan::new(Detail::default()),
            looked_at: (0, 0),
            since: 0,
            end: 0,
            at: Instant::now(),
            heard_at: Instant::now(),
            before: vec![FLOOR_DB; POINTS],
            after: vec![FLOOR_DB; POINTS],
        }
    }
}

impl EqScope {
    /// What effect `stage` of chain `chain` does now. Ask at the display
    /// rate; the audio thread stops copying about a second after the last.
    pub fn read(&mut self, chain: u64, stage: usize, detail: Detail, speed: Speed) -> Reading {
        let now = Instant::now();
        if self.looked_at != (chain, stage) {
            if self.looked_at.0 != chain {
                PROBE.rate.store(0, Ordering::Relaxed);
            }
            self.looked_at = (chain, stage);
            PROBE.stage.store(stage, Ordering::Relaxed);
            PROBE.chain.store(chain, Ordering::Relaxed);
            for band in &PROBE.bands {
                band.store(0, Ordering::Relaxed);
            }
            self.since = PROBE.written.load(Ordering::Acquire);
            self.end = self.since;
            self.before.fill(FLOOR_DB);
            self.after.fill(FLOOR_DB);
        }
        if self.plan.detail != detail {
            self.plan = Plan::new(detail);
        }
        let sample_rate = PROBE.rate.load(Ordering::Relaxed);
        let rate = if sample_rate == 0 {
            USUAL_RATE
        } else {
            sample_rate
        };
        PROBE.left.store(rate as usize, Ordering::Relaxed);
        let end = PROBE.written.load(Ordering::Acquire);
        let passed = now.duration_since(self.at).as_secs_f32().min(1.0);
        self.at = now;
        if end != self.end {
            self.end = end;
            self.heard_at = now;
        }
        let quiet = now.duration_since(self.heard_at).as_secs_f32() > QUIET_S;
        let ease = |seconds: f32| 1.0 - (-passed / seconds).exp();
        let (rise, fall) = (ease(RISE), ease(speed.fall()));
        for (lanes, shown) in [([0, 1], &mut self.before), ([2, 3], &mut self.after)] {
            if !quiet {
                self.plan.measure(lanes, self.since, end);
            }
            for (index, shown) in shown.iter_mut().enumerate() {
                let level = if quiet {
                    FLOOR_DB
                } else {
                    self.plan.level(point_hz(index), f64::from(rate))
                };
                *shown += (level - *shown) * if level > *shown { rise } else { fall };
            }
        }
        Reading {
            sample_rate,
            before: self.before.clone(),
            after: self.after.clone(),
            bands: std::array::from_fn(|band| {
                f32::from_bits(PROBE.bands[band].load(Ordering::Relaxed))
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::{ChainConfig, ChainProcessor, EffectConfig, EffectKind, EqBand};

    /// The one test: the probe is shared by the whole process.
    #[test]
    fn it_shows_the_sound_around_one_equalizer() {
        const RATE: u32 = 48_000;
        let gain = EffectConfig {
            gain_db: 6.0,
            ..EffectConfig::default()
        };
        let band = |frequency_hz, gain_db| EqBand {
            frequency_hz,
            gain_db,
            // Narrow, so that neither reaches the other's tone.
            q: 6.0,
            ..EqBand::default()
        };
        let mut second = band(4000.0, 0.0);
        (second.range_db, second.threshold_db) = (-9.0, -60.0);
        let eq = EffectConfig {
            kind: EffectKind::Equalizer,
            bands: Some(vec![band(1000.0, -12.0), second]),
            ..EffectConfig::default()
        };
        let config = ChainConfig {
            bypassed: false,
            effects: vec![gain.clone(), eq, gain],
        };
        let mut chain = ChainProcessor::new(config.prepare(RATE).unwrap(), RATE).with_scope(77);
        let mut scope = EqScope::default();
        let mut phase = 0usize;
        let mut reading = scope.read(77, 1, Detail::High, Speed::Fast);
        assert!(reading.before.iter().all(|level| *level <= FLOOR_DB + 1.0));
        // Nothing has run, so nothing is known of its rate.
        assert_eq!(reading.sample_rate, 0);
        for _ in 0..90 {
            let mut block: Vec<f32> = (0..RATE as usize / 50)
                .flat_map(|_| {
                    let t = phase as f64 / f64::from(RATE);
                    phase += 1;
                    let tone = |hz: f64| (2.0 * PI * hz * t).sin() * 0.1;
                    [(tone(1000.0) + tone(4000.0)) as f32; 2]
                })
                .collect();
            chain.process(&mut block);
            std::thread::sleep(std::time::Duration::from_millis(5));
            reading = scope.read(77, 1, Detail::High, Speed::Fast);
        }
        let at = |levels: &[f32], hz: f64| {
            let near = |i: &usize| (point_hz(*i) / hz).ln().abs() < 0.03;
            let points = (0..POINTS).filter(near);
            points.map(|i| levels[i]).fold(FLOOR_DB, f32::max)
        };
        // 0.1 is -20 dB, and the gain before the EQ adds 6. The one after it
        // must not show.
        let about = |levels: &[f32], hz: f64, want: f32| {
            let level = at(levels, hz);
            assert!((level - want).abs() < 1.0, "{hz} Hz: {level}, not {want}");
        };
        assert_eq!(reading.sample_rate, RATE);
        about(&reading.before, 1000.0, -14.0);
        about(&reading.after, 1000.0, -26.0);
        about(&reading.after, 4000.0, -23.0);
        assert!((reading.bands[1] + 9.0).abs() < 0.2, "{:?}", reading.bands);
        assert_eq!(reading.bands[0], 0.0);

        // Another chain does not write into it.
        let mut other = ChainProcessor::new(config.prepare(RATE).unwrap(), RATE).with_scope(78);
        let written = PROBE.written.load(Ordering::Relaxed);
        other.process(&mut [0.5; 512]);
        assert_eq!(PROBE.written.load(Ordering::Relaxed), written);
        // Nor does this one, long after the last question.
        for _ in 0..60 {
            chain.process(&mut vec![0.0; 2 * RATE as usize / 50]);
        }
        let written = PROBE.written.load(Ordering::Relaxed);
        chain.process(&mut [0.5; 512]);
        assert_eq!(PROBE.written.load(Ordering::Relaxed), written);
        // The rate of one chain is not taken for that of the next.
        let next = scope.read(79, 0, Detail::High, Speed::Fast);
        assert_eq!(next.sample_rate, 0);
    }
}
