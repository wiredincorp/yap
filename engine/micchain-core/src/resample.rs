//! Small clock-drift corrections around unity ratio, using a windowed-sinc
//! interpolator. This is not a general sample-rate converter; Windows performs
//! nominal-rate conversion. The coefficient table is built once, off the audio
//! thread; processing allocates nothing.
//!
//! Why not something cheaper: the fraction of a sample between two clocks
//! sweeps slowly and never stops. The 4-point cubic this replaced lost 2.5 dB
//! at 15 kHz and 5 dB at 18 kHz half-way between samples and nothing on them,
//! so a voice kept getting duller and brighter again. These 32 taps stay flat
//! to 18 kHz at every position (see the tests) and add 15 frames (0.31 ms at
//! 48 kHz) of delay.

use std::f64::consts::PI;
use std::sync::OnceLock;

/// Input frames needed for one output frame.
pub const TAPS: usize = 32;

/// Input frames before the one being played that the interpolator needs.
const BEFORE: usize = TAPS / 2 - 1;

/// Table resolution. Coefficients between two phases are interpolated.
const PHASES: usize = 512;

/// Kaiser window shape: about 80 dB of image rejection.
const KAISER_BETA: f64 = 8.0;

struct SincTable {
    /// Base coefficients for each phase `0..PHASES`.
    low: Box<[[f32; TAPS]]>,
    /// Precomputed `table[row + 1] - table[row]` so inner loops need one FMA per tap.
    delta: Box<[[f32; TAPS]]>,
}

static SHARED_TABLE: OnceLock<SincTable> = OnceLock::new();

pub struct DriftResampler {
    phase: f64,
    ratio: f64,
    table: &'static SincTable,
}

/// Zeroth-order modified Bessel function, for the Kaiser window.
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-17 {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

fn build_table() -> SincTable {
    let inv_i0_beta = 1.0 / bessel_i0(KAISER_BETA);
    let rows: Vec<[f32; TAPS]> = (0..=PHASES)
        .map(|row| {
            let fraction = row as f64 / PHASES as f64;
            let mut taps = [0.0f64; TAPS];
            for (index, tap) in taps.iter_mut().enumerate() {
                let x = index as f64 - BEFORE as f64 - fraction;
                let sinc = if x.abs() < 1e-9 {
                    1.0
                } else {
                    (PI * x).sin() / (PI * x)
                };
                let edge = x / (TAPS / 2) as f64;
                let window =
                    bessel_i0(KAISER_BETA * (1.0 - edge * edge).max(0.0).sqrt()) * inv_i0_beta;
                *tap = sinc * window;
            }
            // Exact unity gain at DC for every phase.
            let sum: f64 = taps.iter().sum();
            let inv_sum = 1.0 / sum;
            taps.map(|tap| (tap * inv_sum) as f32)
        })
        .collect();

    let mut low = Vec::with_capacity(PHASES);
    let mut delta = Vec::with_capacity(PHASES);
    for row in 0..PHASES {
        let a = rows[row];
        let b = rows[row + 1];
        let mut d = [0.0f32; TAPS];
        for k in 0..TAPS {
            d[k] = b[k] - a[k];
        }
        low.push(a);
        delta.push(d);
    }

    SincTable {
        low: low.into_boxed_slice(),
        delta: delta.into_boxed_slice(),
    }
}

fn shared_table() -> &'static SincTable {
    SHARED_TABLE.get_or_init(build_table)
}

impl Default for DriftResampler {
    fn default() -> Self {
        Self::new()
    }
}

impl DriftResampler {
    /// Returns a resampler backed by the process-wide cached coefficient table.
    /// First call builds the table off the audio thread; subsequent calls are O(1).
    pub fn new() -> Self {
        Self {
            phase: 0.0,
            ratio: 1.0,
            table: shared_table(),
        }
    }

    /// Input frames consumed per output frame.
    pub fn set_ratio(&mut self, ratio: f64) {
        self.ratio = ratio.clamp(0.998, 1.002);
    }

    pub fn ratio(&self) -> f64 {
        self.ratio
    }

    /// Where the next output frame sits, in frames after the start of the
    /// unread input.
    pub fn offset(&self) -> f64 {
        self.phase + BEFORE as f64
    }

    /// Input frames that must be readable to produce `output_frames`.
    pub fn input_frames(&self, output_frames: usize) -> usize {
        (self.phase + output_frames as f64 * self.ratio).floor() as usize + TAPS
    }

    /// Output frames that can safely be produced from `input_frames`.
    pub fn available_output_frames(&self, input_frames: usize) -> usize {
        let usable = input_frames.saturating_sub(TAPS) as f64 - self.phase;
        (usable / self.ratio).floor().max(0.0) as usize
    }

    /// Returns input frames consumed. The caller must retain the unconsumed
    /// input for the next block.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> usize {
        let frames = output.len() / 2;
        assert!(input.len() / 2 >= self.input_frames(frames));

        // Exact unity ratio at phase 0 is a pure delay of `BEFORE` frames.
        if self.ratio == 1.0 && self.phase == 0.0 {
            let count = frames * 2;
            let start = BEFORE * 2;
            output[..count].copy_from_slice(&input[start..start + count]);
            return frames;
        }

        let input_pairs = input.as_chunks::<2>().0;
        let output_pairs = output.as_chunks_mut::<2>().0;

        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("avx2")
                && std::arch::is_x86_feature_detected!("fma")
            {
                // SAFETY: AVX2+FMA detected above; `input_pairs` length checked by assert.
                unsafe {
                    process_avx2_fma(
                        self.table,
                        self.phase,
                        self.ratio,
                        input_pairs,
                        output_pairs,
                    );
                }
            } else {
                // SAFETY: SSE2 is guaranteed on x86_64; `input_pairs` length checked by assert.
                unsafe {
                    process_sse2(
                        self.table,
                        self.phase,
                        self.ratio,
                        input_pairs,
                        output_pairs,
                    );
                }
            }
        }

        #[cfg(not(target_arch = "x86_64"))]
        process_scalar(
            self.table,
            self.phase,
            self.ratio,
            input_pairs,
            output_pairs,
        );

        let end = self.phase + frames as f64 * self.ratio;
        let consumed = end.floor() as usize;
        self.phase = end - consumed as f64;
        consumed
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn process_scalar(
    table: &SincTable,
    start: f64,
    ratio: f64,
    input: &[[f32; 2]],
    output: &mut [[f32; 2]],
) {
    for (n, out) in output.iter_mut().enumerate() {
        let position = start + n as f64 * ratio;
        let index = position.floor() as usize;
        let row = (position - index as f64) * PHASES as f64;
        let whole = (row as usize).min(PHASES - 1);
        let part = (row - whole as f64) as f32;
        let low = &table.low[whole];
        let delta = &table.delta[whole];
        let mut sum = [0.0f32; 2];
        for ((frame, &l), &d) in input[index..index + TAPS].iter().zip(low).zip(delta) {
            let tap = l + d * part;
            sum[0] += frame[0] * tap;
            sum[1] += frame[1] * tap;
        }
        *out = sum;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn process_avx2_fma(
    table: &SincTable,
    start: f64,
    ratio: f64,
    input: &[[f32; 2]],
    output: &mut [[f32; 2]],
) {
    use std::arch::x86_64::*;

    let low_rows = table.low.as_ptr();
    let delta_rows = table.delta.as_ptr();
    let in_base = input.as_ptr().cast::<f32>();

    for (n, out) in output.iter_mut().enumerate() {
        let position = start + n as f64 * ratio;
        let index = position.floor() as usize;
        let row = (position - index as f64) * PHASES as f64;
        let whole = (row as usize).min(PHASES - 1);
        let part = (row - whole as f64) as f32;

        // SAFETY: `whole < PHASES`, `index + TAPS <= input.len()`, `TAPS == 32`.
        unsafe {
            let low_ptr = (*low_rows.add(whole)).as_ptr();
            let delta_ptr = (*delta_rows.add(whole)).as_ptr();
            let src = in_base.add(index * 2);

            let v_part = _mm_set1_ps(part);
            let mut acc0 = _mm256_setzero_ps();
            let mut acc1 = _mm256_setzero_ps();

            // 32 taps = 4 unrolled iterations of 8 taps (16 stereo floats per iter).
            let mut k = 0usize;
            while k < TAPS {
                // First 4 taps -> 8 stereo floats.
                let t0 = _mm_fmadd_ps(
                    _mm_loadu_ps(delta_ptr.add(k)),
                    v_part,
                    _mm_loadu_ps(low_ptr.add(k)),
                );
                let t0_lo = _mm_unpacklo_ps(t0, t0);
                let t0_hi = _mm_unpackhi_ps(t0, t0);
                let w0 = _mm256_set_m128(t0_hi, t0_lo);
                let s0 = _mm256_loadu_ps(src.add(k * 2));
                acc0 = _mm256_fmadd_ps(s0, w0, acc0);

                // Next 4 taps -> 8 stereo floats.
                let t1 = _mm_fmadd_ps(
                    _mm_loadu_ps(delta_ptr.add(k + 4)),
                    v_part,
                    _mm_loadu_ps(low_ptr.add(k + 4)),
                );
                let t1_lo = _mm_unpacklo_ps(t1, t1);
                let t1_hi = _mm_unpackhi_ps(t1, t1);
                let w1 = _mm256_set_m128(t1_hi, t1_lo);
                let s1 = _mm256_loadu_ps(src.add((k + 4) * 2));
                acc1 = _mm256_fmadd_ps(s1, w1, acc1);

                k += 8;
            }

            let sum8 = _mm256_add_ps(acc0, acc1);
            let lo4 = _mm256_castps256_ps128(sum8);
            let hi4 = _mm256_extractf128_ps(sum8, 1);
            let sum4 = _mm_add_ps(lo4, hi4); // [L0+L2, R0+R2, L1+L3, R1+R3]
            let hi2 = _mm_movehl_ps(sum4, sum4); // [L1+L3, R1+R3, ...]
            let sum2 = _mm_add_ps(sum4, hi2); // [L, R, ...]
            out[0] = _mm_cvtss_f32(sum2);
            out[1] = _mm_cvtss_f32(_mm_shuffle_ps(sum2, sum2, 1));
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn process_sse2(
    table: &SincTable,
    start: f64,
    ratio: f64,
    input: &[[f32; 2]],
    output: &mut [[f32; 2]],
) {
    use std::arch::x86_64::*;

    let low_rows = table.low.as_ptr();
    let delta_rows = table.delta.as_ptr();
    let in_base = input.as_ptr().cast::<f32>();

    for (n, out) in output.iter_mut().enumerate() {
        let position = start + n as f64 * ratio;
        let index = position.floor() as usize;
        let row = (position - index as f64) * PHASES as f64;
        let whole = (row as usize).min(PHASES - 1);
        let part = (row - whole as f64) as f32;

        // SAFETY: `whole < PHASES`, `index + TAPS <= input.len()`, `TAPS == 32`.
        unsafe {
            let low_ptr = (*low_rows.add(whole)).as_ptr();
            let delta_ptr = (*delta_rows.add(whole)).as_ptr();
            let src = in_base.add(index * 2);

            let v_part = _mm_set1_ps(part);
            let mut acc0 = _mm_setzero_ps();
            let mut acc1 = _mm_setzero_ps();

            let mut k = 0usize;
            while k < TAPS {
                let l = _mm_loadu_ps(low_ptr.add(k));
                let d = _mm_loadu_ps(delta_ptr.add(k));
                let t = _mm_add_ps(l, _mm_mul_ps(d, v_part));
                let w0 = _mm_unpacklo_ps(t, t);
                let w1 = _mm_unpackhi_ps(t, t);
                let s0 = _mm_loadu_ps(src.add(k * 2));
                let s1 = _mm_loadu_ps(src.add(k * 2 + 4));
                acc0 = _mm_add_ps(acc0, _mm_mul_ps(s0, w0));
                acc1 = _mm_add_ps(acc1, _mm_mul_ps(s1, w1));
                k += 4;
            }

            let sum4 = _mm_add_ps(acc0, acc1);
            let hi2 = _mm_movehl_ps(sum4, sum4);
            let sum2 = _mm_add_ps(sum4, hi2);
            out[0] = _mm_cvtss_f32(sum2);
            out[1] = _mm_cvtss_f32(_mm_shuffle_ps(sum2, sum2, 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo(frames: usize, value: impl Fn(usize) -> f64) -> Vec<f32> {
        (0..frames)
            .flat_map(|n| {
                let v = value(n) as f32;
                [v, v]
            })
            .collect()
    }

    #[test]
    fn interpolation_state_is_continuous_across_block_boundaries() {
        let input = stereo(1200, |n| (n as f64 * 0.03).sin());
        let (mut whole, mut chunked) = (DriftResampler::new(), DriftResampler::new());
        whole.set_ratio(1.0011);
        chunked.set_ratio(1.0011);
        let mut reference = [0.0; 1600];
        let consumed = whole.process(&input, &mut reference);
        let mut actual = [0.0; 1600];
        let mut cursor = 0;
        for block in actual.chunks_mut(64) {
            cursor += chunked.process(&input[cursor * 2..], block);
        }
        assert_eq!(cursor, consumed);
        assert!(
            actual
                .iter()
                .zip(reference)
                .all(|(a, b)| (a - b).abs() < 1e-5)
        );
    }

    #[test]
    fn unity_ratio_is_a_pure_delay() {
        let mut resampler = DriftResampler::new();
        let input = stereo(100 + TAPS, |n| ((n * 7919) % 1000) as f64 / 1000.0 - 0.5);
        let mut output = [0.0; 200];
        assert_eq!(resampler.process(&input, &mut output), 100);
        for (out, expected) in output.iter().zip(&input[BEFORE * 2..]) {
            assert!((out - expected).abs() < 1e-6, "{out} != {expected}");
        }
        assert_eq!(resampler.offset(), BEFORE as f64);
    }

    #[test]
    fn every_position_between_samples_is_flat_and_accurate_to_18_khz() {
        for hz in [100.0, 1_000.0, 5_000.0, 10_000.0, 15_000.0, 18_000.0] {
            let step = 2.0 * PI * hz / 48_000.0;
            for eighth in 0..8 {
                let mut resampler = DriftResampler::new();
                resampler.phase = f64::from(eighth) / 8.0 + 0.0007;
                let offset = resampler.offset();
                let input = stereo(2000 + TAPS, |n| (n as f64 * step).sin());
                let mut output = vec![0.0f32; 4000];
                resampler.process(&input, &mut output);
                let (mut error, mut power) = (0.0, 0.0);
                for (n, frame) in output.as_chunks::<2>().0.iter().enumerate() {
                    let ideal = ((n as f64 + offset) * step).sin();
                    error += (f64::from(frame[0]) - ideal).powi(2);
                    power += ideal * ideal;
                }
                // Level and timing errors both count, so -50 dB also bounds
                // the response to within 0.03 dB of flat.
                let db = 10.0 * (error / power).log10();
                let limit = if hz > 15_000.0 { -50.0 } else { -70.0 };
                assert!(db < limit, "{hz} Hz at {eighth}/8: error {db:.1} dB");
            }
        }
    }

    #[test]
    fn the_reported_read_sizes_are_enough_and_agree_with_each_other() {
        let mut resampler = DriftResampler::new();
        for ratio in [0.998, 0.9999, 1.0, 1.0001, 1.002] {
            resampler.set_ratio(ratio);
            for buffered in [TAPS + 3, 144 + TAPS, 480 + TAPS, 1056] {
                let available = resampler.available_output_frames(buffered);
                assert!(available > 0);
                assert!(resampler.input_frames(available) <= buffered);
                let mut output = vec![0.0; available * 2];
                let used = resampler.process(&vec![0.5; buffered * 2], &mut output);
                assert!(used + TAPS <= buffered);
                assert!(output.iter().all(|v| (v - 0.5).abs() < 1e-5));
            }
        }
        assert_eq!(resampler.available_output_frames(0), 0);
        assert_eq!(resampler.available_output_frames(TAPS), 0);
    }
}
