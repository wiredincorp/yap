//! RNNoise analysis: band gains and voice probability for 10 ms frames of
//! 48 kHz mono audio.
//!
//! Derived from `nnnoiseless` 0.5.2 (<https://github.com/jneem/nnnoiseless>),
//! a Rust port of Xiph's RNNoise. BSD-3-Clause; see
//! `LICENSES/nnnoiseless-BSD-3-Clause.txt`.
//!
//! Copyright (c) 2020, Joe Neeman
//! Copyright (c) 2017, Mozilla
//! Copyright (c) 2007-2017, Jean-Marc Valin
//! Copyright (c) 2005-2017, Xiph.Org Foundation
//! Copyright (c) 2003-2004, Mark Borgerding
//!
//! Changes for yap: only the analysis half is kept (yap applies the gains
//! itself, see [`super::Suppressor`]); the FFT is a `realfft` plan made up
//! front with its own scratch, because the published crate's FFT keeps
//! thread-local caches that allocate on first use, which the audio thread
//! must not do; the shared window and DCT tables use `std::sync::OnceLock`.
// Kept close to the upstream code so it can be compared line by line.
#![allow(
    clippy::assertions_on_constants,
    clippy::chunks_exact_to_as_chunks,
    clippy::excessive_precision,
    clippy::identity_op,
    clippy::manual_div_ceil,
    clippy::manual_memcpy,
    clippy::needless_borrow,
    clippy::needless_range_loop,
    clippy::neg_cmp_op_on_partial_ord,
    clippy::redundant_slicing,
    clippy::too_many_arguments,
    clippy::unreadable_literal
)]

mod pitch;
mod rnn;
mod util;

use std::sync::{Arc, OnceLock};

use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};

/// Samples per frame: 10 ms at 48 kHz.
pub(crate) const FRAME_SIZE: usize = 480;
const FRAME_SIZE_SHIFT: usize = 2;
const WINDOW_SIZE: usize = 2 * FRAME_SIZE;
const FREQ_SIZE: usize = FRAME_SIZE + 1;

const PITCH_MIN_PERIOD: usize = 60;
const PITCH_MAX_PERIOD: usize = 768;
const PITCH_FRAME_SIZE: usize = 960;
const PITCH_BUF_SIZE: usize = PITCH_MAX_PERIOD + PITCH_FRAME_SIZE;

/// Bands RNNoise works in.
pub(crate) const NB_BANDS: usize = 22;
const CEPS_MEM: usize = 8;
const NB_DELTA_CEPS: usize = 6;
const NB_FEATURES: usize = NB_BANDS + 3 * NB_DELTA_CEPS + 2;

/// Band edges in units of 200 Hz (4 bins of a 960-point FFT at 48 kHz):
/// 0 200 400 600 800 1k 1.2 1.4 1.6 2k 2.4 2.8 3.2 4k 4.8 5.6 6.8 8k 9.6 12k 15.6 20k.
/// Gains are for the band centres and interpolated linearly in between.
pub(crate) const EBAND_5MS: [usize; NB_BANDS] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 34, 40, 48, 60, 78, 100,
];

/// Adds `power` at `hz` to the two bands it falls between, weighted by how
/// close it is to each centre, as RNNoise does.
pub(crate) fn add_to_bands(bands: &mut [f32; NB_BANDS], hz: f32, power: f32) {
    let unit = hz / 200.0;
    for band in 0..NB_BANDS - 1 {
        let (low, high) = (EBAND_5MS[band] as f32, EBAND_5MS[band + 1] as f32);
        if unit < high {
            let frac = ((unit - low) / (high - low)).clamp(0.0, 1.0);
            bands[band] += (1.0 - frac) * power;
            bands[band + 1] += frac * power;
            return;
        }
    }
    bands[NB_BANDS - 1] += power;
}

/// The gain at `hz` from band-centre gains, interpolated as RNNoise does.
pub(crate) fn gain_at(gains: &[f32; NB_BANDS], hz: f32) -> f32 {
    let unit = hz / 200.0;
    for band in 0..NB_BANDS - 1 {
        let (low, high) = (EBAND_5MS[band] as f32, EBAND_5MS[band + 1] as f32);
        if unit < high {
            let frac = ((unit - low) / (high - low)).clamp(0.0, 1.0);
            return (1.0 - frac) * gains[band] + frac * gains[band + 1];
        }
    }
    gains[NB_BANDS - 1]
}

struct CommonState {
    window: [f32; WINDOW_SIZE],
    dct_table: [f32; NB_BANDS * NB_BANDS],
    wnorm: f32,
}

static COMMON: OnceLock<CommonState> = OnceLock::new();

fn common() -> &'static CommonState {
    COMMON.get_or_init(|| {
        let pi = std::f64::consts::PI;
        let mut window = [0.0; WINDOW_SIZE];
        for i in 0..FRAME_SIZE {
            let sin = (0.5 * pi * (i as f64 + 0.5) / FRAME_SIZE as f64).sin();
            window[i] = (0.5 * pi * sin * sin).sin() as f32;
            window[WINDOW_SIZE - i - 1] = (0.5 * pi * sin * sin).sin() as f32;
        }
        let wnorm = 1_f32 / window.iter().map(|x| x * x).sum::<f32>();

        let mut dct_table = [0.0; NB_BANDS * NB_BANDS];
        for i in 0..NB_BANDS {
            for j in 0..NB_BANDS {
                dct_table[i * NB_BANDS + j] =
                    ((i as f64 + 0.5) * j as f64 * pi / NB_BANDS as f64).cos() as f32;
                if j == 0 {
                    dct_table[i * NB_BANDS + j] *= 0.5f32.sqrt();
                }
            }
        }
        CommonState {
            window,
            dct_table,
            wnorm,
        }
    })
}

fn compute_band_corr(out: &mut [f32], x: &[Complex32], p: &[Complex32]) {
    for y in out.iter_mut() {
        *y = 0.0;
    }
    for i in 0..(NB_BANDS - 1) {
        let band_size = (EBAND_5MS[i + 1] - EBAND_5MS[i]) << FRAME_SIZE_SHIFT;
        for j in 0..band_size {
            let frac = j as f32 / band_size as f32;
            let idx = (EBAND_5MS[i] << FRAME_SIZE_SHIFT) + j;
            let corr = x[idx].re * p[idx].re + x[idx].im * p[idx].im;
            out[i] += (1.0 - frac) * corr;
            out[i + 1] += frac * corr;
        }
    }
    out[0] *= 2.0;
    out[NB_BANDS - 1] *= 2.0;
}

/// A brute-force DCT of size `NB_BANDS`.
fn dct(out: &mut [f32], x: &[f32]) {
    let c = common();
    for i in 0..NB_BANDS {
        let mut sum = 0.0;
        for j in 0..NB_BANDS {
            sum += x[j] * c.dct_table[j * NB_BANDS + i];
        }
        out[i] = (sum as f64 * (2.0 / NB_BANDS as f64).sqrt()) as f32;
    }
}

/// The trained model, parsed once from the weights compiled into the engine.
fn model() -> &'static rnn::RnnModel {
    static MODEL: OnceLock<rnn::RnnModel> = OnceLock::new();
    MODEL.get_or_init(|| {
        rnn::RnnModel::from_static_bytes(include_bytes!("weights.rnn"))
            .expect("the built-in RNNoise model is valid")
    })
}

/// Runs RNNoise's feature extraction and network on 10 ms frames and returns
/// its band gains. Everything is allocated in [`Analyzer::new`]; `analyze`
/// does not allocate, lock or block.
#[derive(Clone)]
pub(crate) struct Analyzer {
    /// Recent input, oldest first; long enough for the pitch search.
    input_mem: [f32; PITCH_BUF_SIZE],
    cepstral_mem: [[f32; NB_BANDS]; CEPS_MEM],
    mem_id: usize,
    mem_hp_x: [f32; 2],
    window_buf: Box<[f32]>,
    x: Box<[Complex32]>,
    p: Box<[Complex32]>,
    scratch: Box<[Complex32]>,
    fft: Arc<dyn RealToComplex<f32>>,
    ex: [f32; NB_BANDS],
    ep: [f32; NB_BANDS],
    exp: [f32; NB_BANDS],
    features: [f32; NB_FEATURES],
    pitch: pitch::PitchFinder,
    rnn: rnn::RnnState,
    last_gains: [f32; NB_BANDS],
}

impl Analyzer {
    pub(crate) fn new() -> Self {
        // Build the shared tables here, off the audio thread.
        common();
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(WINDOW_SIZE);
        let scratch = fft.make_scratch_vec().into_boxed_slice();
        Self {
            input_mem: [0.0; PITCH_BUF_SIZE],
            cepstral_mem: [[0.0; NB_BANDS]; CEPS_MEM],
            mem_id: 0,
            mem_hp_x: [0.0; 2],
            window_buf: vec![0.0; WINDOW_SIZE].into_boxed_slice(),
            x: vec![Complex32::default(); FREQ_SIZE].into_boxed_slice(),
            p: vec![Complex32::default(); FREQ_SIZE].into_boxed_slice(),
            scratch,
            fft,
            ex: [0.0; NB_BANDS],
            ep: [0.0; NB_BANDS],
            exp: [0.0; NB_BANDS],
            features: [0.0; NB_FEATURES],
            pitch: pitch::PitchFinder::new(),
            rnn: rnn::RnnState::new(model()),
            last_gains: [1.0; NB_BANDS],
        }
    }

    /// Analyzes one frame of 48 kHz mono audio scaled like 16-bit PCM
    /// (±32768). Writes the band gains (0 removes, 1 keeps) and returns the
    /// voice probability. A near-silent frame keeps the previous gains.
    pub(crate) fn analyze(
        &mut self,
        frame: &[f32; FRAME_SIZE],
        gains: &mut [f32; NB_BANDS],
    ) -> f32 {
        let new_idx = self.input_mem.len() - FRAME_SIZE;
        self.input_mem.copy_within(FRAME_SIZE.., 0);
        util::BIQUAD_HP.filter(&mut self.input_mem[new_idx..], &mut self.mem_hp_x, frame);

        if self.compute_frame_features() {
            *gains = self.last_gains;
            return 0.0;
        }
        let mut g = [0.0; NB_BANDS];
        let mut vad = [0.0];
        self.rnn.compute(&mut g, &mut vad, &self.features);
        for i in 0..NB_BANDS {
            // RNNoise's own limit on how fast a gain may fall.
            g[i] = g[i].max(0.6 * self.last_gains[i]);
            self.last_gains[i] = g[i];
        }
        *gains = g;
        vad[0]
    }

    fn transform(&mut self, lag: usize, pitched: bool) {
        let c = common();
        let start = self.input_mem.len() - WINDOW_SIZE - lag;
        let input = &self.input_mem[start..start + WINDOW_SIZE];
        for ((out, &sample), &w) in self.window_buf.iter_mut().zip(input).zip(&c.window) {
            *out = sample * w;
        }
        let (spectrum, energy) = if pitched {
            (&mut self.p, &mut self.ep)
        } else {
            (&mut self.x, &mut self.ex)
        };
        // Sizes are fixed at construction, so this cannot fail.
        let _ = self
            .fft
            .process_with_scratch(&mut self.window_buf, spectrum, &mut self.scratch);
        // RNNoise normalizes the forward transform.
        for bin in spectrum.iter_mut() {
            *bin *= c.wnorm;
        }
        compute_band_corr(energy, &spectrum[..], &spectrum[..]);
    }

    /// Returns `true` when the input is near silent.
    fn compute_frame_features(&mut self) -> bool {
        let mut ly = [0.0; NB_BANDS];
        let mut tmp = [0.0; NB_BANDS];

        self.transform(0, false);
        let pitch_input = &self.input_mem[self.input_mem.len() - PITCH_BUF_SIZE..];
        let (pitch_idx, _gain) = self.pitch.process(pitch_input);
        self.transform(pitch_idx, true);

        compute_band_corr(&mut self.exp, &self.x, &self.p);
        for i in 0..NB_BANDS {
            self.exp[i] /= (0.001 + self.ex[i] * self.ep[i]).sqrt();
        }
        dct(&mut tmp, &self.exp);
        for i in 0..NB_DELTA_CEPS {
            self.features[NB_BANDS + 2 * NB_DELTA_CEPS + i] = tmp[i];
        }

        self.features[NB_BANDS + 2 * NB_DELTA_CEPS] -= 1.3;
        self.features[NB_BANDS + 2 * NB_DELTA_CEPS + 1] -= 0.9;
        self.features[NB_BANDS + 3 * NB_DELTA_CEPS] = 0.01 * (pitch_idx as f32 - 300.0);
        let mut log_max = -2.0;
        let mut follow = -2.0;
        let mut e = 0.0;
        for i in 0..NB_BANDS {
            ly[i] = (1e-2 + self.ex[i])
                .log10()
                .max(log_max - 7.0)
                .max(follow - 1.5);
            log_max = f32::max(log_max, ly[i]);
            follow = f32::max(follow - 1.5, ly[i]);
            e += self.ex[i];
        }

        if e < 0.04 {
            // No audio: leave the state alone.
            self.features = [0.0; NB_FEATURES];
            return true;
        }
        dct(&mut self.features, &ly);
        self.features[0] -= 12.0;
        self.features[1] -= 4.0;
        let ceps_0_idx = self.mem_id;
        let ceps_1_idx = (self.mem_id + CEPS_MEM - 1) % CEPS_MEM;
        let ceps_2_idx = (self.mem_id + CEPS_MEM - 2) % CEPS_MEM;

        self.cepstral_mem[ceps_0_idx].copy_from_slice(&self.features[..NB_BANDS]);
        self.mem_id += 1;

        let ceps_0 = &self.cepstral_mem[ceps_0_idx];
        let ceps_1 = &self.cepstral_mem[ceps_1_idx];
        let ceps_2 = &self.cepstral_mem[ceps_2_idx];
        for i in 0..NB_DELTA_CEPS {
            self.features[i] = ceps_0[i] + ceps_1[i] + ceps_2[i];
            self.features[NB_BANDS + i] = ceps_0[i] - ceps_2[i];
            self.features[NB_BANDS + NB_DELTA_CEPS + i] = ceps_0[i] - 2.0 * ceps_1[i] + ceps_2[i];
        }

        // Spectral variability.
        let mut spec_variability = 0.0;
        if self.mem_id == CEPS_MEM {
            self.mem_id = 0;
        }
        for i in 0..CEPS_MEM {
            let mut min_dist = 1e15f32;
            for j in 0..CEPS_MEM {
                let mut dist = 0.0;
                for k in 0..NB_BANDS {
                    let tmp = self.cepstral_mem[i][k] - self.cepstral_mem[j][k];
                    dist += tmp * tmp;
                }
                if j != i {
                    min_dist = min_dist.min(dist);
                }
            }
            spec_variability += min_dist;
        }
        self.features[NB_BANDS + 3 * NB_DELTA_CEPS + 1] = spec_variability / CEPS_MEM as f32 - 2.1;
        false
    }
}
