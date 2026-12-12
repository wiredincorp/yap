//! Low-latency noise suppression.
//!
//! RNNoise decides which frequency bands hold noise, but it works on 10 ms
//! frames with a 20 ms window: run in line, it delays the voice by 20 ms
//! (10 ms of frame plus its overlap). yap keeps the voice path free of that:
//!
//! - **Analysis** runs on a side copy. The mic is converted to 48 kHz mono
//!   and RNNoise returns 22 band gains every 10 ms.
//! - **The voice** goes through a short minimum-phase filter built from those
//!   gains. A minimum-phase filter puts its energy at the start, so it adds
//!   well under a millisecond of delay. The filter is rebuilt when the gains
//!   move and crossfaded in, so changes don't click.
//! - **Word starts**: RNNoise needs two or three frames to open after a word
//!   starts, which would clip the first 20-30 ms of every word. A fast path
//!   looks at the last 5 ms every 2.5 ms and opens a band at once when it
//!   rises well above the noise RNNoise has seen there, and only when several
//!   speech bands rise together. A keyboard click is shorter than the fast
//!   path's reaction, so it is mostly still removed.
//!
//! The cost is that the gains follow the noise a few milliseconds late,
//! which suits steady noise (fans, hum, hiss, traffic) better than sudden
//! sounds.
//!
//! **Inline mode** ([`Suppressor::set_inline`]) trades delay for removal:
//! the voice is held back by [`inline_delay_samples`] (about 20 ms, as
//! inline RNNoise), so each frame's gains reach the audio they were measured
//! on. The fast path is not needed then, and the filter crossfades from one
//! frame's gains to the next over 10 ms, as RNNoise's overlap-add does.
//!
//! Everything is allocated in [`Suppressor::new`]; processing does not
//! allocate, lock or block.

pub mod deep;
mod rnnoise;

use std::f64::consts::PI;
use std::sync::Arc;

use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use deep::HighQuality;
use rnnoise::{Analyzer, FRAME_SIZE, NB_BANDS};

/// Analysis rate RNNoise was trained for.
const ANALYSIS_RATE: f64 = 48_000.0;

/// The fast path opens a band once its level is this many times the noise
/// RNNoise has seen there (about 5 dB).
const FAST_THRESHOLD: f32 = 3.0;

/// ... and only when at least this many speech bands (200 Hz to 4 kHz) do.
const FAST_MIN_BANDS: usize = 3;

/// How much of a fast-path gain is left after each hop once the band falls
/// back: about 7 ms to fall by half.
const FAST_RELEASE: f32 = 0.7;

/// RNNoise gain below which a band is taken to hold only noise.
const NOISE_ONLY: f32 = 0.25;

/// Coefficients are interpolated in steps of this many frames while a new
/// filter fades in.
const COEFF_STEP: usize = 16;

/// Smallest change of any band's gain, in dB, worth a new filter.
const REDESIGN_DB: f32 = 0.5;

/// How far inline mode holds the voice back: one RNNoise frame plus its
/// overlap, so the filter moves from one frame's gains to the next while
/// the audio between those frames' window centres goes through.
const INLINE_DELAY_SECONDS: f64 = 0.020;

/// The delay inline mode adds at `sample_rate`, in samples: 20 ms, plus the
/// few samples the analysis resampler takes at rates above 48 kHz. The chain
/// reports this as the effect's latency.
pub fn inline_delay_samples(sample_rate: u32) -> u32 {
    let rate = f64::from(sample_rate.max(8_000));
    ((rate * INLINE_DELAY_SECONDS).round() as usize + RateConverter::new(rate).delay()) as u32
}

/// The delay high quality mode ([`Suppressor::set_high_quality`]) adds at
/// `sample_rate`, in samples: about 55 ms. The chain reports this as the
/// effect's latency.
pub fn high_quality_delay_samples(sample_rate: u32) -> u32 {
    deep::delay_samples(sample_rate)
}

/// RNNoise voice probability from which a frame counts as a voice. Speech
/// passes it within a frame or two of starting; in our tests a cough peaked
/// at 0.74, a hiss at 0.67 and key clicks at 0.53.
pub const VOICED: f32 = 0.8;

/// Removes steady background noise from a voice with almost no delay.
#[derive(Clone)]
pub struct Suppressor {
    /// Lowest gain any band may reach: the most the effect may take away.
    floor: f32,
    /// The floor changed; build a new filter at the next hop.
    floor_changed: bool,
    /// Only the filter runs, unchanged; see [`Suppressor::freeze_from`].
    frozen: bool,
    /// RNNoise inline: the voice waits for the gains; see [`Suppressor::set_inline`].
    /// On when inline mode or high quality mode asks for it.
    inline: bool,
    /// Inline mode was asked for.
    inline_asked: bool,
    /// DeepFilterNet runs; see [`Suppressor::set_high_quality`].
    high_quality: bool,
    /// The high quality path, once [`Suppressor::prepare_high_quality`] made it.
    deep: Option<Box<HighQuality>>,
    sample_rate: u32,
    /// The last `delay[0].len()` inputs per channel, oldest at `delay_pos`.
    /// Always written, so switching to inline mode needs no warm-up.
    delay: [Box<[f32]>; 2],
    delay_pos: usize,
    /// Samples between RNNoise frames at the device rate, the inline crossfade.
    frame_len: usize,

    // Analysis on a 48 kHz side copy.
    detector: VoiceDetector,
    /// Voice probability of the last block; see [`Suppressor::voice`].
    voice: f32,

    // Fast path at the device rate.
    hop: usize,
    since_hop: usize,
    recent: Box<[f32]>,
    recent_pos: usize,
    window: Box<[f32]>,
    fast_in: Box<[f32]>,
    fast_out: Box<[Complex32]>,
    fast_scratch: Box<[Complex32]>,
    fast_fft: Arc<dyn RealToComplex<f32>>,
    bin_hz: f32,
    noise: [f32; NB_BANDS],
    hops_seen: u32,
    fast_gains: [f32; NB_BANDS],

    // The filter on the voice.
    designer: MinPhase,
    /// Gains the target filter was built from.
    designed: [f32; NB_BANDS],
    taps: usize,
    coeffs: Box<[f32]>,
    from: Box<[f32]>,
    to: Box<[f32]>,
    fade_pos: usize,
    fade_len: usize,
    /// Two copies of the last `taps` inputs per channel, newest first, so
    /// the convolution reads one contiguous slice.
    history: [Box<[f32]>; 2],
    history_pos: usize,

    reduction_db: f32,
}

impl Suppressor {
    /// A suppressor for audio at `sample_rate`.
    pub fn new(sample_rate: u32) -> Box<Self> {
        let rate = f64::from(sample_rate.max(8_000));
        // About 5 ms of taps (187 Hz resolution) and 2.5 ms hops, in powers
        // of two of the 48 kHz sizes. Very high rates keep 1024 taps.
        let scale = ((rate / ANALYSIS_RATE).round() as usize)
            .max(1)
            .next_power_of_two()
            .min(4);
        let taps = 256 * scale;
        let hop = (rate * 0.0025).round() as usize;
        let mut planner = RealFftPlanner::<f32>::new();
        let fast_fft = planner.plan_fft_forward(taps);
        let fast_scratch = fast_fft.make_scratch_vec().into_boxed_slice();
        let window = (0..taps)
            .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / taps as f64).cos()) as f32)
            .collect();
        let mut coeffs = vec![0.0; taps].into_boxed_slice();
        coeffs[0] = 1.0;
        let delay = inline_delay_samples(sample_rate) as usize;
        Box::new(Self {
            floor: 0.0,
            floor_changed: false,
            frozen: false,
            inline: false,
            inline_asked: false,
            high_quality: false,
            deep: None,
            sample_rate,
            delay: [
                vec![0.0; delay].into_boxed_slice(),
                vec![0.0; delay].into_boxed_slice(),
            ],
            delay_pos: 0,
            frame_len: (rate * FRAME_SIZE as f64 / ANALYSIS_RATE).round() as usize,
            detector: VoiceDetector::build(rate),
            voice: 0.0,
            hop,
            since_hop: 0,
            recent: vec![0.0; taps].into_boxed_slice(),
            recent_pos: 0,
            window,
            fast_in: vec![0.0; taps].into_boxed_slice(),
            fast_out: vec![Complex32::default(); taps / 2 + 1].into_boxed_slice(),
            fast_scratch,
            fast_fft,
            bin_hz: (rate / taps as f64) as f32,
            noise: [0.0; NB_BANDS],
            hops_seen: 0,
            fast_gains: [0.0; NB_BANDS],
            designer: MinPhase::new(&mut planner, taps * 4, rate as f32),
            designed: [1.0; NB_BANDS],
            taps,
            from: coeffs.clone(),
            to: coeffs.clone(),
            coeffs,
            fade_pos: 0,
            fade_len: hop,
            history: [
                vec![0.0; 2 * taps].into_boxed_slice(),
                vec![0.0; 2 * taps].into_boxed_slice(),
            ],
            history_pos: 0,
            reduction_db: 0.0,
        })
    }

    /// Sets the most the effect may take away, in dB below the input
    /// (negative); -100 or lower removes everything it can.
    pub fn set_range_db(&mut self, range_db: f32) {
        let floor = if range_db <= -100.0 {
            0.0
        } else {
            10f32.powf(range_db.min(0.0) / 20.0)
        };
        if floor != self.floor {
            self.floor = floor;
            self.floor_changed = true;
        }
        if let Some(deep) = &mut self.deep {
            deep.set_range_db(range_db);
        }
    }

    /// Runs RNNoise inline: the voice is delayed by [`inline_delay_samples`]
    /// so the gains line up with it, which removes more noise between words
    /// and keeps word starts without the fast path. Off by default: no delay.
    /// Switching takes effect at once; the chain crossfades the change.
    pub fn set_inline(&mut self, inline: bool) {
        self.inline_asked = inline;
        self.update_inline();
    }

    /// Whether inline mode was asked for.
    pub fn is_inline(&self) -> bool {
        self.inline_asked
    }

    /// Runs DeepFilterNet3 in place of RNNoise's filter: better removal of
    /// noise that overlaps the voice, for [`high_quality_delay_samples`] of
    /// delay and a service thread's CPU (see [`deep`]). RNNoise keeps running
    /// inline, held back by the same delay, and plays while the model loads
    /// or when the service falls behind. Needs
    /// [`Suppressor::prepare_high_quality`] first; without it, inline RNNoise
    /// plays. Off by default.
    pub fn set_high_quality(&mut self, high_quality: bool) {
        self.high_quality = high_quality;
        self.update_inline();
    }

    /// Whether high quality mode is on.
    pub fn is_high_quality(&self) -> bool {
        self.high_quality
    }

    /// Makes the high quality path, if there is none yet: its delay lines
    /// and its link to the service thread. The model itself loads on the
    /// service thread once the suppressor first runs. Control side only: it
    /// allocates.
    pub fn prepare_high_quality(&mut self) {
        if self.deep.is_none() {
            let mut deep = HighQuality::new(
                self.sample_rate,
                inline_delay_samples(self.sample_rate) as usize,
            );
            let range_db = if self.floor <= 0.0 {
                -100.0
            } else {
                20.0 * self.floor.log10()
            };
            deep.set_range_db(range_db);
            self.deep = Some(deep);
        }
    }

    /// Whether this suppressor has a high quality path.
    pub fn has_high_quality(&self) -> bool {
        self.deep.is_some()
    }

    /// Swaps high quality paths with `other`. Moves pointers only, so the
    /// audio thread can hand a running path to a new chain.
    pub fn swap_high_quality(&mut self, other: &mut Self) {
        std::mem::swap(&mut self.deep, &mut other.deep);
    }

    /// The high quality path, for its status.
    pub fn high_quality_path(&self) -> Option<&HighQuality> {
        self.deep.as_deref()
    }

    fn update_inline(&mut self) {
        let inline = self.inline_asked || self.high_quality;
        if inline != self.inline {
            self.inline = inline;
            // Rebuild the filter for the new mode's gains at the next update.
            self.floor_changed = true;
        }
    }

    /// Takes `live`'s current filter and recent input, and from then on only
    /// runs that filter. An outgoing chain uses this for the few
    /// milliseconds it fades out, after its own suppressor moved to the new
    /// chain, so the noise stays down during the fade. Copies only.
    pub fn freeze_from(&mut self, live: &Self) {
        if self.taps != live.taps {
            return;
        }
        self.coeffs.copy_from_slice(&live.coeffs);
        for (mine, theirs) in self.history.iter_mut().zip(&live.history) {
            mine.copy_from_slice(theirs);
        }
        self.history_pos = live.history_pos;
        for (mine, theirs) in self.delay.iter_mut().zip(&live.delay) {
            mine.copy_from_slice(theirs);
        }
        self.delay_pos = live.delay_pos;
        self.inline = live.inline;
        self.inline_asked = live.inline_asked;
        self.high_quality = live.high_quality;
        if let (Some(mine), Some(theirs)) = (&mut self.deep, &live.deep) {
            mine.freeze_from(theirs);
        }
        self.reduction_db = live.reduction_db;
        self.voice = live.voice;
        self.frozen = true;
    }

    /// How much the speech bands are turned down now, in dB (positive).
    pub fn reduction_db(&self) -> f32 {
        match &self.deep {
            Some(deep) if self.high_quality => deep.reduction_db(),
            _ => self.reduction_db,
        }
    }

    /// How likely the last block held a voice, 0 to 1: RNNoise's voice
    /// probability, the highest of the 10 ms frames that ended in the block,
    /// or the last frame's when none did. A voice-aware gate after this
    /// effect reads it (see [`crate::chain`]).
    pub fn voice(&self) -> f32 {
        self.voice
    }

    /// Processes planar stereo in place. When both sides are the same, as
    /// with a mono mic, the filter runs once.
    pub fn process(&mut self, left: &mut [f64], right: &mut [f64]) {
        if self.high_quality && self.deep.is_some() {
            self.run_high_quality(left, right, None);
        } else {
            self.run(left, right, None);
        }
    }

    /// As [`Suppressor::process`], and writes the untouched voice the filter
    /// was given to `dry`: the input, or in inline mode the input from
    /// [`inline_delay_samples`] ago. Blending that back keeps the two in
    /// line, where the undelayed input would comb-filter.
    pub fn process_keeping_dry(
        &mut self,
        left: &mut [f64],
        right: &mut [f64],
        dry_left: &mut [f64],
        dry_right: &mut [f64],
    ) {
        if self.high_quality && self.deep.is_some() {
            self.run_high_quality(left, right, Some((dry_left, dry_right)));
        } else {
            self.run(left, right, Some((dry_left, dry_right)));
        }
    }

    /// High quality mode: inline RNNoise runs first, then the high quality
    /// path holds its output back by the rest of the delay and mixes in the
    /// model's voice. In blocks the path's buffers fit.
    fn run_high_quality(
        &mut self,
        left: &mut [f64],
        right: &mut [f64],
        mut dry: Option<(&mut [f64], &mut [f64])>,
    ) {
        let Some(mut deep) = self.deep.take() else {
            return;
        };
        let mut scratch = deep.take_scratch();
        let frames = left.len().min(right.len());
        let step = deep.block_frames();
        let mut start = 0;
        while start < frames {
            let end = (start + step).min(frames);
            let count = end - start;
            let (left, right) = (&mut left[start..end], &mut right[start..end]);
            for ((mono, &l), &r) in deep.mono_mut(count).iter_mut().zip(&*left).zip(&*right) {
                *mono = (0.5 * (l + r)) as f32;
            }
            let [dry_left, dry_right] = &mut scratch;
            let (dry_left, dry_right) = (&mut dry_left[..count], &mut dry_right[..count]);
            self.run(left, right, Some((&mut *dry_left, &mut *dry_right)));
            deep.process(
                left,
                right,
                dry_left,
                dry_right,
                self.frozen,
                self.reduction_db,
            );
            if let Some((out_left, out_right)) = dry.as_mut() {
                out_left[start..end].copy_from_slice(dry_left);
                out_right[start..end].copy_from_slice(dry_right);
            }
            start = end;
        }
        deep.put_scratch(scratch);
        self.deep = Some(deep);
    }

    fn run(
        &mut self,
        left: &mut [f64],
        right: &mut [f64],
        mut dry: Option<(&mut [f64], &mut [f64])>,
    ) {
        let same = left == right;
        let mut heard: Option<f32> = None;
        for index in 0..left.len().min(right.len()) {
            let mono = if same {
                left[index] as f32
            } else {
                (0.5 * (left[index] + right[index])) as f32
            };
            if !self.frozen {
                if self.detector.push(mono) {
                    let p = self.detector.probability();
                    heard = Some(heard.map_or(p, |v| v.max(p)));
                    if self.inline {
                        self.follow_frame();
                    }
                }
                if !self.inline {
                    self.fast_path(mono);
                }
                self.advance_fade();
            }

            // The voice, or in inline mode the voice from the delay ago.
            let live = [left[index] as f32, right[index] as f32];
            let pos = self.delay_pos;
            let delayed = [self.delay[0][pos], self.delay[1][pos]];
            self.delay[0][pos] = live[0];
            self.delay[1][pos] = live[1];
            self.delay_pos = if pos + 1 == self.delay[0].len() {
                0
            } else {
                pos + 1
            };
            let voice = if self.inline { delayed } else { live };
            if let Some((dry_left, dry_right)) = dry.as_mut() {
                let inline = self.inline;
                dry_left[index] = if inline {
                    f64::from(delayed[0])
                } else {
                    left[index]
                };
                dry_right[index] = if inline {
                    f64::from(delayed[1])
                } else {
                    right[index]
                };
            }

            let taps = self.taps;
            self.history_pos = if self.history_pos == 0 {
                taps - 1
            } else {
                self.history_pos - 1
            };
            let pos = self.history_pos;
            let channels = if same { 1 } else { 2 };
            for (channel, &input) in voice.iter().enumerate().take(channels) {
                let history = &mut self.history[channel];
                history[pos] = input;
                history[pos + taps] = input;
                let out = f64::from(dot(&self.coeffs, &history[pos..pos + taps]));
                if channel == 0 {
                    left[index] = out;
                } else {
                    right[index] = out;
                }
            }
            if same {
                right[index] = left[index];
            }
        }
        if let Some(heard) = heard {
            self.voice = heard;
        }
    }

    /// Inline mode, after each RNNoise frame: crossfade to a filter with the
    /// new gains over one frame, so each part of the delayed voice gets a
    /// blend of the two frames whose windows cover it.
    fn follow_frame(&mut self) {
        let floor = self.floor;
        let gains = self.detector.gains.map(|gain| gain.max(floor));
        // The audio between this frame's window centre and the last one's
        // is going through now; finish the previous fade at once first.
        if self.fade_pos < self.fade_len {
            self.coeffs.copy_from_slice(&self.to);
        }
        let moved = gains
            .iter()
            .zip(&self.designed)
            .any(|(&new, &old)| (db(new) - db(old)).abs() > REDESIGN_DB);
        if moved || self.floor_changed {
            self.floor_changed = false;
            self.designed = gains;
            self.from.copy_from_slice(&self.coeffs);
            self.designer
                .design(|hz| rnnoise::gain_at(&gains, hz).max(floor), &mut self.to);
            self.fade_pos = 0;
            self.fade_len = self.frame_len;
        }
        self.reduction_db = speech_reduction_db(&self.designed);
    }

    /// Every hop: band levels of the last 5 ms, the fast gains, and a new
    /// filter when the combined gains moved.
    fn fast_path(&mut self, mono: f32) {
        let taps = self.taps;
        self.recent[self.recent_pos] = mono;
        self.recent_pos = (self.recent_pos + 1) % taps;
        self.since_hop += 1;
        if self.since_hop < self.hop {
            return;
        }
        self.since_hop = 0;

        // Oldest first, windowed.
        for i in 0..taps {
            let sample = self.recent[(self.recent_pos + i) % taps];
            self.fast_in[i] = sample * self.window[i];
        }
        let _ = self.fast_fft.process_with_scratch(
            &mut self.fast_in,
            &mut self.fast_out,
            &mut self.fast_scratch,
        );
        let mut level = [1e-12f32; NB_BANDS];
        for (bin, value) in self.fast_out.iter().enumerate() {
            rnnoise::add_to_bands(&mut level, bin as f32 * self.bin_hz, value.norm_sqr());
        }

        self.hops_seen = self.hops_seen.saturating_add(1);
        let mut over = [false; NB_BANDS];
        for band in 0..NB_BANDS {
            let noise = &mut self.noise[band];
            if self.hops_seen <= 20 {
                // Start from the first 50 ms.
                *noise = if self.hops_seen == 1 {
                    level[band]
                } else {
                    0.9 * *noise + 0.1 * level[band]
                };
            } else if self.detector.gains[band] < NOISE_ONLY {
                // An unbiased average: tracking dips faster than rises would
                // put the estimate under the mean, and ordinary swings of the
                // noise would then look like speech.
                *noise = 0.95 * *noise + 0.05 * level[band];
            }
            over[band] = level[band] > FAST_THRESHOLD * *noise;
        }
        let speech_bands = (1..14).filter(|&band| over[band]).count();
        let voiced = speech_bands >= FAST_MIN_BANDS;
        let mut gains = [0.0f32; NB_BANDS];
        for band in 0..NB_BANDS {
            let fresh = if voiced && over[band] {
                (1.0 - self.noise[band] / level[band]).clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.fast_gains[band] = fresh.max(self.fast_gains[band] * FAST_RELEASE);
            gains[band] = self.detector.gains[band]
                .max(self.fast_gains[band])
                .max(self.floor);
        }

        let moved = gains
            .iter()
            .zip(&self.designed)
            .any(|(&new, &old)| (db(new) - db(old)).abs() > REDESIGN_DB);
        if moved || self.floor_changed {
            self.floor_changed = false;
            self.designed = gains;
            self.from.copy_from_slice(&self.coeffs);
            let floor = self.floor;
            self.designer
                .design(|hz| rnnoise::gain_at(&gains, hz).max(floor), &mut self.to);
            self.fade_pos = 0;
            self.fade_len = self.hop;
        }
        self.reduction_db = speech_reduction_db(&gains);
    }

    fn advance_fade(&mut self) {
        if self.fade_pos >= self.fade_len {
            return;
        }
        if self.fade_pos.is_multiple_of(COEFF_STEP) {
            let mix = (self.fade_pos + COEFF_STEP).min(self.fade_len) as f32 / self.fade_len as f32;
            for ((c, &a), &b) in self.coeffs.iter_mut().zip(&*self.from).zip(&*self.to) {
                *c = a + (b - a) * mix;
            }
        }
        self.fade_pos += 1;
    }
}

/// Average cut across the speech bands, 200 Hz to 4 kHz, in dB (positive).
fn speech_reduction_db(gains: &[f32; NB_BANDS]) -> f32 {
    -gains[1..14].iter().map(|&g| db(g)).sum::<f32>() / 13.0
}

/// RNNoise's analysis on its own: a 48 kHz side copy of the input, its band
/// gains and its voice probability, updated every 10 ms. The suppressor runs
/// one; a voice-aware gate with no noise suppression before it runs its own.
/// Everything is allocated in [`VoiceDetector::new`]; [`VoiceDetector::push`]
/// does not allocate, lock or block.
#[derive(Clone)]
pub struct VoiceDetector {
    converter: RateConverter,
    frame: Box<[f32; FRAME_SIZE]>,
    fill: usize,
    analyzer: Box<Analyzer>,
    gains: [f32; NB_BANDS],
    probability: f32,
}

impl VoiceDetector {
    /// A detector for audio at `sample_rate`.
    pub fn new(sample_rate: u32) -> Box<Self> {
        Box::new(Self::build(f64::from(sample_rate.max(8_000))))
    }

    fn build(rate: f64) -> Self {
        Self {
            converter: RateConverter::new(rate),
            frame: Box::new([0.0; FRAME_SIZE]),
            fill: 0,
            analyzer: Box::new(Analyzer::new()),
            gains: [1.0; NB_BANDS],
            probability: 0.0,
        }
    }

    /// Takes one mono sample at the device rate. Returns true when a 10 ms
    /// frame finished, so the gains and [`VoiceDetector::probability`] are new.
    #[inline]
    pub fn push(&mut self, mono: f32) -> bool {
        let mut out = [0.0f32; MAX_CONVERTED];
        let produced = self.converter.push(mono, &mut out);
        let mut analyzed = false;
        for &sample in &out[..produced] {
            // RNNoise expects 16-bit PCM levels.
            self.frame[self.fill] = sample * 32768.0;
            self.fill += 1;
            if self.fill == FRAME_SIZE {
                self.fill = 0;
                self.probability = self.analyzer.analyze(&self.frame, &mut self.gains);
                analyzed = true;
            }
        }
        analyzed
    }

    /// How likely the last 10 ms frame held a voice, 0 to 1. A near-silent
    /// frame counts as no voice.
    pub fn probability(&self) -> f32 {
        self.probability
    }
}

fn db(gain: f32) -> f32 {
    20.0 * gain.max(1e-5).log10()
}

/// Dot product in eight lanes, which the compiler vectorizes. Both slices
/// are a multiple of eight long.
#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut lanes = [0.0f32; 8];
    for (x, y) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for lane in 0..8 {
            lanes[lane] += x[lane] * y[lane];
        }
    }
    lanes.iter().sum()
}

/// Builds minimum-phase FIR filters from a magnitude response through the
/// real cepstrum.
#[derive(Clone)]
struct MinPhase {
    size: usize,
    rate: f32,
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    real: Box<[f32]>,
    spectrum: Box<[Complex32]>,
    scratch: Box<[Complex32]>,
}

impl MinPhase {
    fn new(planner: &mut RealFftPlanner<f32>, size: usize, rate: f32) -> Self {
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch_len = forward.get_scratch_len().max(inverse.get_scratch_len());
        Self {
            size,
            rate,
            forward,
            inverse,
            real: vec![0.0; size].into_boxed_slice(),
            spectrum: vec![Complex32::default(); size / 2 + 1].into_boxed_slice(),
            scratch: vec![Complex32::default(); scratch_len].into_boxed_slice(),
        }
    }

    /// Writes the first `out.len()` taps of the minimum-phase filter whose
    /// magnitude at each frequency is `magnitude(hz)`, tapered at the end.
    fn design(&mut self, magnitude: impl Fn(f32) -> f32, out: &mut [f32]) {
        let n = self.size;
        let scale = 1.0 / n as f32;
        for (bin, value) in self.spectrum.iter_mut().enumerate() {
            let hz = bin as f32 * self.rate / n as f32;
            *value = Complex32::new(magnitude(hz).max(1e-4).ln(), 0.0);
        }
        // Real cepstrum of the log magnitude.
        let _ = self.inverse.process_with_scratch(
            &mut self.spectrum,
            &mut self.real,
            &mut self.scratch,
        );
        // Fold it onto positive quefrencies: the cepstrum of the
        // minimum-phase filter with the same magnitude.
        for (index, value) in self.real.iter_mut().enumerate() {
            let fold = match index {
                0 => 1.0,
                i if i == n / 2 => 1.0,
                i if i < n / 2 => 2.0,
                _ => 0.0,
            };
            *value *= fold * scale;
        }
        let _ = self.forward.process_with_scratch(
            &mut self.real,
            &mut self.spectrum,
            &mut self.scratch,
        );
        let last = self.spectrum.len() - 1;
        for (bin, value) in self.spectrum.iter_mut().enumerate() {
            *value = value.exp();
            if bin == 0 || bin == last {
                value.im = 0.0;
            }
        }
        let _ = self.inverse.process_with_scratch(
            &mut self.spectrum,
            &mut self.real,
            &mut self.scratch,
        );
        let taps = out.len();
        let taper = taps / 4;
        for (index, tap) in out.iter_mut().enumerate() {
            let mut value = self.real[index] * scale;
            if index >= taps - taper {
                let t = (index - (taps - taper)) as f32 / taper as f32;
                value *= 0.5 * (1.0 + (std::f32::consts::PI * t).cos());
            }
            *tap = value;
        }
    }
}

/// Most 48 kHz samples one input sample can produce (8 kHz input gives 6).
const MAX_CONVERTED: usize = 8;

/// Converts the mic to 48 kHz for analysis only: a low-pass when coming
/// down from a higher rate, then cubic interpolation. Its delay (well under
/// a millisecond) only makes the gains a little later.
#[derive(Clone)]
struct RateConverter {
    /// Input samples per output sample; 1 passes audio straight through.
    step: f64,
    lowpass: Box<[f32]>,
    lowpass_history: Box<[f32]>,
    lowpass_pos: usize,
    recent: [f32; 4],
    /// Position of the next output between `recent[1]` and `recent[2]`.
    position: f64,
}

impl RateConverter {
    fn new(rate: f64) -> Self {
        let step = rate / ANALYSIS_RATE;
        let lowpass: Box<[f32]> = if step > 1.0 {
            windowed_sinc(64, 20_000.0 / rate)
        } else {
            Box::new([])
        };
        let len = lowpass.len();
        Self {
            step,
            lowpass,
            lowpass_history: vec![0.0; 2 * len].into_boxed_slice(),
            lowpass_pos: 0,
            recent: [0.0; 4],
            position: 1.0,
        }
    }

    /// Roughly how many input samples late the converted copy is: half the
    /// low-pass, and one for the interpolation.
    fn delay(&self) -> usize {
        if self.step == 1.0 {
            0
        } else {
            self.lowpass.len() / 2 + 1
        }
    }

    /// Takes one input sample; writes the 48 kHz samples now due and
    /// returns how many.
    fn push(&mut self, sample: f32, out: &mut [f32; MAX_CONVERTED]) -> usize {
        if self.step == 1.0 {
            out[0] = sample;
            return 1;
        }
        let filtered = if self.lowpass.is_empty() {
            sample
        } else {
            let len = self.lowpass.len();
            self.lowpass_pos = if self.lowpass_pos == 0 {
                len - 1
            } else {
                self.lowpass_pos - 1
            };
            let pos = self.lowpass_pos;
            self.lowpass_history[pos] = sample;
            self.lowpass_history[pos + len] = sample;
            dot(&self.lowpass, &self.lowpass_history[pos..pos + len])
        };
        self.recent = [self.recent[1], self.recent[2], self.recent[3], filtered];
        self.position -= 1.0;
        let mut produced = 0;
        while self.position < 1.0 && produced < MAX_CONVERTED {
            let t = self.position.max(0.0) as f32;
            let [y0, y1, y2, y3] = self.recent;
            // Catmull-Rom between y1 and y2.
            out[produced] = y1
                + 0.5
                    * t
                    * (y2 - y0
                        + t * (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3
                            + t * (3.0 * (y1 - y2) + y3 - y0)));
            produced += 1;
            self.position += self.step;
        }
        produced
    }
}

/// A Kaiser-windowed low-pass FIR with `taps` taps (a multiple of eight)
/// and cutoff `cutoff` in cycles per sample.
fn windowed_sinc(taps: usize, cutoff: f64) -> Box<[f32]> {
    let beta = 8.0;
    let i0 = |x: f64| {
        let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
        while term > sum * 1e-12 {
            term *= (x / (2.0 * k)) * (x / (2.0 * k));
            sum += term;
            k += 1.0;
        }
        sum
    };
    let middle = (taps - 1) as f64 / 2.0;
    let mut coeffs: Vec<f64> = (0..taps)
        .map(|i| {
            let x = i as f64 - middle;
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * x).sin() / (PI * x)
            };
            let ratio = x / middle;
            sinc * i0(beta * (1.0 - ratio * ratio).max(0.0).sqrt()) / i0(beta)
        })
        .collect();
    let sum: f64 = coeffs.iter().sum();
    for c in &mut coeffs {
        *c /= sum;
    }
    coeffs.into_iter().map(|c| c as f32).collect()
}

#[cfg(test)]
pub(crate) mod test_signals;
#[cfg(test)]
pub(crate) mod tests;
