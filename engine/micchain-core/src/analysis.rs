//! Live analysis for the effect editors: the spectrum going into and coming
//! out of the chain, and what each built-in stage is doing (its input level,
//! its gain reduction, and the gain change of each dynamic EQ band).
//!
//! The audio thread only copies a mono mix into lock-free rings and raises a
//! few atomics. The FFTs run on the control side, in [`Analyzer::update`].
use crate::chain::MAX_EFFECTS;

/// Bands of an EQ whose live gain is reported. Clients map this layout, so it
/// stays when an EQ holds more ([`crate::chain::MAX_EQ_BANDS`]).
pub const REPORTED_EQ_BANDS: usize = 8;
use rtrb::{Consumer, Producer, RingBuffer};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

/// Display points of each spectrum, log-spaced from [`LOWEST_HZ`] to [`HIGHEST_HZ`].
pub const SPECTRUM_BINS: usize = 256;
pub const LOWEST_HZ: f64 = 20.0;
pub const HIGHEST_HZ: f64 = 20_000.0;
/// Level reported for silence, in dB.
pub const FLOOR_DB: f32 = -120.0;

/// 4096 points (4^6): about 12 Hz apart at 48 kHz, enough to separate the low
/// end of a voice while still following it about 30 times a second.
const FFT_SIZE: usize = 4096;
/// Display tilt in dB/octave around 1 kHz. Speech and music fall off with
/// frequency; tilting the display makes them read roughly level, so a dip or
/// peak anywhere stands out.
const TILT_DB_PER_OCTAVE: f64 = 4.5;
/// How fast a display point rises and falls towards a new reading, per update.
const RISE: f32 = 0.7;
const FALL: f32 = 0.25;
/// How far the display falls per update once no audio arrives, in dB.
const IDLE_FALL_DB: f32 = 6.0;

/// Centre frequency of display point `index`.
pub fn bin_frequency(index: usize) -> f64 {
    LOWEST_HZ * (HIGHEST_HZ / LOWEST_HZ).powf(index as f64 / (SPECTRUM_BINS - 1) as f64)
}

/// Stage readings the audio thread raises and the analyzer collects.
#[derive(Default)]
pub struct Telemetry {
    input: [AtomicU32; MAX_EFFECTS],
    reduction: [AtomicU32; MAX_EFFECTS],
    bands: [[AtomicU32; REPORTED_EQ_BANDS]; MAX_EFFECTS],
}

impl Telemetry {
    /// Keeps the highest input peak and deepest reduction since the last read.
    pub(crate) fn note(&self, stage: usize, input: f32, reduction_db: f32) {
        // Both are non-negative, and non-negative f32 bit patterns order like
        // their values, so an integer maximum is a float maximum.
        self.input[stage].fetch_max(input.max(0.0).to_bits(), Ordering::Relaxed);
        self.reduction[stage].fetch_max(reduction_db.max(0.0).to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn set_band(&self, stage: usize, band: usize, delta_db: f32) {
        if let Some(slot) = self.bands[stage].get(band) {
            slot.store(delta_db.to_bits(), Ordering::Relaxed);
        }
    }
}

/// The audio thread's end: copies blocks into the analyzer's rings.
pub struct AnalysisTap {
    input: Producer<f32>,
    output: Producer<f32>,
    telemetry: Arc<Telemetry>,
}

impl AnalysisTap {
    pub fn input(&mut self, stereo: &[f32]) {
        push(&mut self.input, stereo);
    }

    pub(crate) fn output(&mut self, stereo: &[f32]) {
        push(&mut self.output, stereo);
    }

    pub(crate) fn telemetry(&self) -> &Telemetry {
        &self.telemetry
    }
}

/// Adds a block's mono mix, or nothing when the analyzer has fallen behind:
/// it only needs recent audio, and the audio thread must never wait.
fn push(ring: &mut Producer<f32>, stereo: &[f32]) {
    let frames = stereo.len() / 2;
    if let Ok(chunk) = ring.write_chunk_uninit(frames) {
        chunk.fill_from_iter(
            stereo
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[left, right]| (left + right) * 0.5),
        );
    }
}

/// One reading for the editors.
#[derive(Debug, Clone)]
pub struct AnalysisFrame {
    pub sample_rate: u32,
    /// Spectrum entering the chain, in dB with the display tilt applied.
    pub input: [f32; SPECTRUM_BINS],
    /// Spectrum leaving the chain.
    pub output: [f32; SPECTRUM_BINS],
    /// Highest input sample of each stage, in dBFS.
    pub stage_input_db: [f32; MAX_EFFECTS],
    /// Deepest gain reduction of each stage, in dB (0 or negative).
    pub stage_reduction_db: [f32; MAX_EFFECTS],
    /// Gain change of each dynamic EQ band, in dB.
    pub band_delta_db: [[f32; REPORTED_EQ_BANDS]; MAX_EFFECTS],
}

/// How one display point reads the FFT.
#[derive(Clone, Copy, Debug)]
enum Pick {
    /// Interpolates between FFT bin `.0` and the next, `.1` of the way.
    Between(usize, f32),
    /// The strongest FFT bin in this inclusive range.
    Span(usize, usize),
}

struct Channel {
    ring: Consumer<f32>,
    history: Vec<f32>,
    write: usize,
    display: [f32; SPECTRUM_BINS],
}

/// Shared immutable tables for the fixed 4096-point Hann-windowed radix-4 FFT.
struct StaticTables {
    window: Box<[f32; FFT_SIZE]>,
    norm_sq: f32,
    quarter_norm_sq: f32,
    tilt: [f32; SPECTRUM_BINS],
    fft: Radix4Fft,
}

static TABLES: OnceLock<StaticTables> = OnceLock::new();

fn tables() -> &'static StaticTables {
    TABLES.get_or_init(|| {
        let mut window = Box::new([0.0f32; FFT_SIZE]);
        let mut sum = 0.0f64;
        for (i, slot) in window.iter_mut().enumerate() {
            let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / FFT_SIZE as f64).cos();
            sum += w;
            *slot = w as f32;
        }
        let norm = (2.0 / sum) as f32;
        let norm_sq = norm * norm;
        let mut tilt = [0.0f32; SPECTRUM_BINS];
        for (index, slot) in tilt.iter_mut().enumerate() {
            *slot = (TILT_DB_PER_OCTAVE * (bin_frequency(index) / 1000.0).log2()) as f32;
        }
        StaticTables {
            window,
            norm_sq,
            quarter_norm_sq: norm_sq * 0.25,
            tilt,
            fft: Radix4Fft::new(FFT_SIZE),
        }
    })
}

/// The microphone as it enters the chain, mono, kept for a while by the
/// control side. The audio thread copies it for the spectra anyway, so keeping
/// it costs that thread nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct DrySample {
    pub samples: Vec<f32>,
    pub wanted: usize,
    /// The loudest sample, linear.
    pub peak: f32,
}

impl DrySample {
    pub fn is_full(&self) -> bool {
        self.samples.len() >= self.wanted
    }

    fn keep(&mut self, new: &[f32]) {
        let room = self.wanted - self.samples.len();
        let new = &new[..new.len().min(room)];
        self.samples.extend_from_slice(new);
        self.peak = new.iter().fold(self.peak, |peak, s| peak.max(s.abs()));
    }
}

/// The control side's end: turns the rings into spectra on demand.
pub struct Analyzer {
    /// Kept from [`Analyzer::update`] to the next while it is wanted.
    dry: Option<DrySample>,
    input: Channel,
    output: Channel,
    telemetry: Arc<Telemetry>,
    tables: &'static StaticTables,
    picks: Vec<Pick>,
    real: Box<[f32; FFT_SIZE]>,
    imaginary: Box<[f32; FFT_SIZE]>,
    power_in: Box<[f32; FFT_SIZE / 2 + 1]>,
    power_out: Box<[f32; FFT_SIZE / 2 + 1]>,
    frame: AnalysisFrame,
}

/// A connected tap and analyzer for a chain running at `sample_rate`.
pub fn analysis(sample_rate: u32) -> (AnalysisTap, Analyzer) {
    let (input, input_ring) = RingBuffer::new(FFT_SIZE * 4);
    let (output, output_ring) = RingBuffer::new(FFT_SIZE * 4);
    let telemetry = Arc::new(Telemetry::default());
    let static_tables = tables();
    let spacing = f64::from(sample_rate.max(1)) / FFT_SIZE as f64;
    let half_step = (HIGHEST_HZ / LOWEST_HZ).powf(0.5 / (SPECTRUM_BINS - 1) as f64);
    let last = FFT_SIZE / 2;
    let picks = (0..SPECTRUM_BINS)
        .map(|index| {
            let centre = bin_frequency(index);
            let low = (centre / half_step / spacing).ceil() as usize;
            let high = ((centre * half_step / spacing).floor() as usize).min(last);
            if low <= high {
                Pick::Span(low, high)
            } else {
                let position = (centre / spacing).min((last - 1) as f64);
                Pick::Between(position as usize, position.fract() as f32)
            }
        })
        .collect();
    let channel = |ring| Channel {
        ring,
        history: vec![0.0; FFT_SIZE],
        write: 0,
        display: [FLOOR_DB; SPECTRUM_BINS],
    };
    let analyzer = Analyzer {
        dry: None,
        input: channel(input_ring),
        output: channel(output_ring),
        telemetry: telemetry.clone(),
        tables: static_tables,
        picks,
        real: Box::new([0.0; FFT_SIZE]),
        imaginary: Box::new([0.0; FFT_SIZE]),
        power_in: Box::new([0.0; FFT_SIZE / 2 + 1]),
        power_out: Box::new([0.0; FFT_SIZE / 2 + 1]),
        frame: AnalysisFrame {
            sample_rate,
            input: [FLOOR_DB; SPECTRUM_BINS],
            output: [FLOOR_DB; SPECTRUM_BINS],
            stage_input_db: [FLOOR_DB; MAX_EFFECTS],
            stage_reduction_db: [0.0; MAX_EFFECTS],
            band_delta_db: [[0.0; REPORTED_EQ_BANDS]; MAX_EFFECTS],
        },
    };
    (
        AnalysisTap {
            input,
            output,
            telemetry,
        },
        analyzer,
    )
}

impl Analyzer {
    /// Keeps the next `frames` of the microphone before its effects, in place
    /// of what was kept. Sound that waits from before now is left out.
    pub fn keep_dry(&mut self, frames: usize) {
        read_channel(&mut self.input, None);
        self.dry = Some(DrySample {
            samples: Vec::with_capacity(frames),
            wanted: frames,
            peak: 0.0,
        });
    }

    /// The rate of the chain it listens to.
    pub fn rate(&self) -> u32 {
        self.frame.sample_rate
    }

    /// What was kept so far.
    pub fn dry(&self) -> Option<&DrySample> {
        self.dry.as_ref()
    }

    /// Gives what was kept away, and keeps no more.
    pub fn take_dry(&mut self) -> Option<DrySample> {
        self.dry.take()
    }

    /// Reads what arrived since the last call. Meant to be called at the
    /// display rate, around 30 times a second.
    pub fn update(&mut self) -> &AnalysisFrame {
        let has_in = read_channel(&mut self.input, self.dry.as_mut());
        let has_out = read_channel(&mut self.output, None);

        if has_in || has_out {
            // Pack both real signals into one complex FFT: z[n] = in[n] + i*out[n].
            if has_in {
                window_into(&self.input, &self.tables.window, &mut self.real);
            } else {
                self.real.fill(0.0);
            }
            if has_out {
                window_into(&self.output, &self.tables.window, &mut self.imaginary);
            } else {
                self.imaginary.fill(0.0);
            }

            self.tables.fft.run(&mut *self.real, &mut *self.imaginary);

            let half = FFT_SIZE / 2;
            let norm_sq = self.tables.norm_sq;
            let q_norm_sq = self.tables.quarter_norm_sq;

            if has_in && has_out {
                self.power_in[0] = self.real[0] * self.real[0] * norm_sq;
                self.power_out[0] = self.imaginary[0] * self.imaginary[0] * norm_sq;
                self.power_in[half] = self.real[half] * self.real[half] * norm_sq;
                self.power_out[half] = self.imaginary[half] * self.imaginary[half] * norm_sq;

                for k in 1..half {
                    let m = FFT_SIZE - k;
                    let zr = self.real[k];
                    let zi = self.imaginary[k];
                    let mr = self.real[m];
                    let mi = self.imaginary[m];

                    let xr = zr + mr;
                    let xi = zi - mi;
                    self.power_in[k] = (xr * xr + xi * xi) * q_norm_sq;

                    let yr = zi + mi;
                    let yi = mr - zr;
                    self.power_out[k] = (yr * yr + yi * yi) * q_norm_sq;
                }
                update_display(
                    &self.picks,
                    &self.tables.tilt,
                    &self.power_in,
                    &mut self.input.display,
                );
                update_display(
                    &self.picks,
                    &self.tables.tilt,
                    &self.power_out,
                    &mut self.output.display,
                );
            } else if has_in {
                for k in 0..=half {
                    let r = self.real[k];
                    let im = self.imaginary[k];
                    self.power_in[k] = (r * r + im * im) * norm_sq;
                }
                update_display(
                    &self.picks,
                    &self.tables.tilt,
                    &self.power_in,
                    &mut self.input.display,
                );
                decay_idle(&mut self.output.display);
            } else {
                for k in 0..=half {
                    let r = self.real[k];
                    let im = self.imaginary[k];
                    self.power_out[k] = (r * r + im * im) * norm_sq;
                }
                decay_idle(&mut self.input.display);
                update_display(
                    &self.picks,
                    &self.tables.tilt,
                    &self.power_out,
                    &mut self.output.display,
                );
            }
        } else {
            decay_idle(&mut self.input.display);
            decay_idle(&mut self.output.display);
        }

        self.frame.input = self.input.display;
        self.frame.output = self.output.display;
        for stage in 0..MAX_EFFECTS {
            let peak = f32::from_bits(self.telemetry.input[stage].swap(0, Ordering::Relaxed));
            self.frame.stage_input_db[stage] = (20.0 * peak.max(1e-6).log10()).max(FLOOR_DB);
            let reduction =
                f32::from_bits(self.telemetry.reduction[stage].swap(0, Ordering::Relaxed));
            self.frame.stage_reduction_db[stage] = -reduction;
            for band in 0..REPORTED_EQ_BANDS {
                self.frame.band_delta_db[stage][band] =
                    f32::from_bits(self.telemetry.bands[stage][band].load(Ordering::Relaxed));
            }
        }
        &self.frame
    }
}

#[inline]
fn decay_idle(display: &mut [f32; SPECTRUM_BINS]) {
    for value in display {
        *value = (*value - IDLE_FALL_DB).max(FLOOR_DB);
    }
}

/// Copies a slice into `channel.history` circularly using contiguous `copy_from_slice`.
#[inline]
fn push_slice_circular(history: &mut [f32], write: &mut usize, mut src: &[f32]) {
    if src.len() >= FFT_SIZE {
        // Only the last `FFT_SIZE` samples matter.
        src = &src[src.len() - FFT_SIZE..];
        history.copy_from_slice(src);
        *write = 0;
        return;
    }
    let first_space = FFT_SIZE - *write;
    if src.len() <= first_space {
        history[*write..*write + src.len()].copy_from_slice(src);
        *write = (*write + src.len()) & (FFT_SIZE - 1);
    } else {
        history[*write..FFT_SIZE].copy_from_slice(&src[..first_space]);
        let rest = src.len() - first_space;
        history[..rest].copy_from_slice(&src[first_space..]);
        *write = rest;
    }
}

/// Moves new samples into the channel's history, and into `keep`; false when
/// none came.
fn read_channel(channel: &mut Channel, keep: Option<&mut DrySample>) -> bool {
    let available = channel.ring.slots();
    if available == 0 {
        return false;
    }
    let Ok(chunk) = channel.ring.read_chunk(available) else {
        return false;
    };
    let (first, second) = chunk.as_slices();
    if let Some(keep) = keep {
        keep.keep(first);
        keep.keep(second);
    }
    if !first.is_empty() {
        push_slice_circular(&mut channel.history, &mut channel.write, first);
    }
    if !second.is_empty() {
        push_slice_circular(&mut channel.history, &mut channel.write, second);
    }
    chunk.commit_all();
    true
}

/// Applies the Hann window in two contiguous passes (zero per-sample modulo).
#[inline]
fn window_into(channel: &Channel, window: &[f32; FFT_SIZE], dst: &mut [f32; FFT_SIZE]) {
    let write = channel.write;
    let tail_len = FFT_SIZE - write;
    let tail = &channel.history[write..FFT_SIZE];
    let head = &channel.history[..write];
    for ((d, &s), &w) in dst[..tail_len]
        .iter_mut()
        .zip(tail)
        .zip(&window[..tail_len])
    {
        *d = s * w;
    }
    for ((d, &s), &w) in dst[tail_len..]
        .iter_mut()
        .zip(head)
        .zip(&window[tail_len..])
    {
        *d = s * w;
    }
}

#[inline]
fn update_display(
    picks: &[Pick],
    tilt: &[f32; SPECTRUM_BINS],
    power: &[f32; FFT_SIZE / 2 + 1],
    display: &mut [f32; SPECTRUM_BINS],
) {
    for ((pick, &tilt_db), shown) in picks.iter().zip(tilt).zip(display.iter_mut()) {
        let p = match *pick {
            Pick::Between(bin, fraction) => power[bin] + (power[bin + 1] - power[bin]) * fraction,
            Pick::Span(low, high) => {
                let mut best = 0.0f32;
                for &val in &power[low..=high] {
                    if val > best {
                        best = val;
                    }
                }
                best
            }
        };
        let db = (10.0 * p.max(1e-14).log10() + tilt_db).max(FLOOR_DB);
        *shown += (db - *shown) * if db > *shown { RISE } else { FALL };
    }
}

/// Precomputed contiguous twiddle factors for one radix-4 stage (quarter >= 4).
struct StageTwiddles {
    quarter: usize,
    w1_r: Box<[f32]>,
    w1_i: Box<[f32]>,
    w2_r: Box<[f32]>,
    w2_i: Box<[f32]>,
    w3_r: Box<[f32]>,
    w3_i: Box<[f32]>,
}

/// In-place radix-4 complex `f32` FFT for power-of-four sizes (4096 = 4^6).
struct Radix4Fft {
    size: usize,
    /// Pairs `(i, j)` with `j > i` to swap for base-4 digit reversal.
    swaps: Box<[(u16, u16)]>,
    /// Stages with `quarter = 4, 16, 64, 256, 1024` (stage 0 with `quarter = 1`
    /// has unity twiddles and runs specialized).
    stages: Vec<StageTwiddles>,
}

impl Radix4Fft {
    fn new(size: usize) -> Self {
        assert!(size.is_power_of_two() && size.trailing_zeros().is_multiple_of(2));
        let digits = size.trailing_zeros() / 2;
        let mut swaps = Vec::new();
        for i in 0..size {
            let mut rev = 0usize;
            for d in 0..digits {
                rev = (rev << 2) | ((i >> (2 * d)) & 3);
            }
            if rev > i {
                swaps.push((i as u16, rev as u16));
            }
        }

        let mut stages = Vec::new();
        let mut quarter = 4;
        while quarter * 4 <= size {
            let length = quarter * 4;
            let mut w1_r = Vec::with_capacity(quarter);
            let mut w1_i = Vec::with_capacity(quarter);
            let mut w2_r = Vec::with_capacity(quarter);
            let mut w2_i = Vec::with_capacity(quarter);
            let mut w3_r = Vec::with_capacity(quarter);
            let mut w3_i = Vec::with_capacity(quarter);
            for k in 0..quarter {
                let base = -2.0 * PI * k as f64 / length as f64;
                let (s1, c1) = base.sin_cos();
                let (s2, c2) = (2.0 * base).sin_cos();
                let (s3, c3) = (3.0 * base).sin_cos();
                w1_r.push(c1 as f32);
                w1_i.push(s1 as f32);
                w2_r.push(c2 as f32);
                w2_i.push(s2 as f32);
                w3_r.push(c3 as f32);
                w3_i.push(s3 as f32);
            }
            stages.push(StageTwiddles {
                quarter,
                w1_r: w1_r.into_boxed_slice(),
                w1_i: w1_i.into_boxed_slice(),
                w2_r: w2_r.into_boxed_slice(),
                w2_i: w2_i.into_boxed_slice(),
                w3_r: w3_r.into_boxed_slice(),
                w3_i: w3_i.into_boxed_slice(),
            });
            quarter *= 4;
        }

        Self {
            size,
            swaps: swaps.into_boxed_slice(),
            stages,
        }
    }

    fn run(&self, real: &mut [f32], imag: &mut [f32]) {
        debug_assert_eq!(real.len(), self.size);
        debug_assert_eq!(imag.len(), self.size);

        for &(i, j) in &self.swaps {
            real.swap(usize::from(i), usize::from(j));
            imag.swap(usize::from(i), usize::from(j));
        }

        // Stage 0 (quarter = 1): all twiddles are 1, zero multiplies.
        for (r, im) in real
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(imag.as_chunks_mut::<4>().0.iter_mut())
        {
            let (r0, r1, r2, r3) = (r[0], r[1], r[2], r[3]);
            let (i0, i1, i2, i3) = (im[0], im[1], im[2], im[3]);

            let t0r = r0 + r2;
            let t0i = i0 + i2;
            let t1r = r0 - r2;
            let t1i = i0 - i2;
            let t2r = r1 + r3;
            let t2i = i1 + i3;
            let t3r = r1 - r3;
            let t3i = i1 - i3;

            r[0] = t0r + t2r;
            im[0] = t0i + t2i;
            r[2] = t0r - t2r;
            im[2] = t0i - t2i;
            r[1] = t1r + t3i;
            im[1] = t1i - t3r;
            r[3] = t1r - t3i;
            im[3] = t1i + t3r;
        }

        // Stages 1..5: contiguous twiddle loads, clean auto-vectorization.
        for stage in &self.stages {
            let q = stage.quarter;
            let len = q * 4;
            let w1_r = &stage.w1_r;
            let w1_i = &stage.w1_i;
            let w2_r = &stage.w2_r;
            let w2_i = &stage.w2_i;
            let w3_r = &stage.w3_r;
            let w3_i = &stage.w3_i;

            for (r_blk, i_blk) in real.chunks_exact_mut(len).zip(imag.chunks_exact_mut(len)) {
                let (r0s, rest_r) = r_blk.split_at_mut(q);
                let (r1s, rest_r) = rest_r.split_at_mut(q);
                let (r2s, r3s) = rest_r.split_at_mut(q);

                let (i0s, rest_i) = i_blk.split_at_mut(q);
                let (i1s, rest_i) = rest_i.split_at_mut(q);
                let (i2s, i3s) = rest_i.split_at_mut(q);

                for k in 0..q {
                    let a0r = r0s[k];
                    let a0i = i0s[k];

                    let b1r = r1s[k];
                    let b1i = i1s[k];
                    let a1r = b1r * w1_r[k] - b1i * w1_i[k];
                    let a1i = b1r * w1_i[k] + b1i * w1_r[k];

                    let b2r = r2s[k];
                    let b2i = i2s[k];
                    let a2r = b2r * w2_r[k] - b2i * w2_i[k];
                    let a2i = b2r * w2_i[k] + b2i * w2_r[k];

                    let b3r = r3s[k];
                    let b3i = i3s[k];
                    let a3r = b3r * w3_r[k] - b3i * w3_i[k];
                    let a3i = b3r * w3_i[k] + b3i * w3_r[k];

                    let t0r = a0r + a2r;
                    let t0i = a0i + a2i;
                    let t1r = a0r - a2r;
                    let t1i = a0i - a2i;
                    let t2r = a1r + a3r;
                    let t2i = a1i + a3i;
                    let t3r = a1r - a3r;
                    let t3i = a1i - a3i;

                    r0s[k] = t0r + t2r;
                    i0s[k] = t0i + t2i;
                    r2s[k] = t0r - t2r;
                    i2s[k] = t0i - t2i;
                    r1s[k] = t1r + t3i;
                    i1s[k] = t1i - t3r;
                    r3s[k] = t1r - t3i;
                    i3s[k] = t1i + t3r;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::{ChainConfig, ChainProcessor, EffectConfig, EffectKind};

    fn nearest_bin(hz: f64) -> usize {
        (0..SPECTRUM_BINS)
            .min_by(|&a, &b| {
                (bin_frequency(a) / hz)
                    .ln()
                    .abs()
                    .total_cmp(&(bin_frequency(b) / hz).ln().abs())
            })
            .unwrap()
    }

    #[test]
    fn a_sine_reads_at_its_level_and_frequency() {
        let (mut tap, mut analyzer) = analysis(48_000);
        let mut phase = 0usize;
        let mut frame = None;
        for _ in 0..10 {
            let block: Vec<f32> = (0..1600)
                .flat_map(|_| {
                    phase += 1;
                    let v = (phase as f64 * 2.0 * PI * 1000.0 / 48_000.0).sin() as f32 * 0.5;
                    [v, v]
                })
                .collect();
            tap.input(&block);
            tap.output(&block);
            frame = Some(analyzer.update().clone());
        }
        let frame = frame.unwrap();
        let at = nearest_bin(1000.0);
        // 0.5 is -6 dBFS; the tilt is 0 at 1 kHz.
        assert!((frame.input[at] + 6.0).abs() < 1.5, "{}", frame.input[at]);
        assert!(frame.input[nearest_bin(200.0)] < -60.0);
        assert!(frame.input[nearest_bin(5000.0)] < -60.0);
        assert_eq!(frame.input, frame.output);
    }

    #[test]
    fn silence_falls_to_the_floor() {
        let (_tap, mut analyzer) = analysis(48_000);
        for _ in 0..30 {
            analyzer.update();
        }
        assert!(analyzer.update().output.iter().all(|&v| v == FLOOR_DB));
    }

    #[test]
    fn the_chain_reports_its_spectra_and_stage_meters() {
        let config = ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                kind: EffectKind::Compressor,
                threshold_db: -20.0,
                ratio: 4.0,
                ..Default::default()
            }],
        };
        let (tap, mut analyzer) = analysis(48_000);
        let mut processor =
            ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000).with_analysis(tap);
        let mut phase = 0usize;
        let mut frame = None;
        for _ in 0..10 {
            let mut block: Vec<f32> = (0..1600)
                .flat_map(|_| {
                    phase += 1;
                    let v = (phase as f64 * 2.0 * PI * 1000.0 / 48_000.0).sin() as f32 * 0.5;
                    [v, v]
                })
                .collect();
            processor.process(&mut block);
            frame = Some(analyzer.update().clone());
        }
        let frame = frame.unwrap();
        assert!(
            (frame.stage_input_db[0] + 6.0).abs() < 0.1,
            "{}",
            frame.stage_input_db[0]
        );
        // 14 dB over a -20 dB threshold at 4:1 is 10.5 dB of reduction.
        assert!(
            (frame.stage_reduction_db[0] + 10.5).abs() < 1.0,
            "{}",
            frame.stage_reduction_db[0]
        );
        let at = nearest_bin(1000.0);
        assert!(
            frame.output[at] < frame.input[at] - 8.0,
            "{} {}",
            frame.input[at],
            frame.output[at]
        );
        // Read once, the meters start again from nothing.
        assert_eq!(analyzer.update().stage_reduction_db[0], 0.0);
    }

    #[test]
    fn a_dry_sample_is_the_sound_before_the_effects_and_no_longer_than_asked() {
        let (mut tap, mut analyzer) = analysis(48_000);
        tap.input(&[0.9; 2_000]);
        analyzer.keep_dry(1_500);
        for part in 0..4 {
            let block: Vec<f32> = (0..500)
                .flat_map(|n| [(part * 500 + n) as f32 / 4_000.0; 2])
                .collect();
            tap.input(&block);
            tap.output(&[0.7; 1_000]);
            analyzer.update();
        }
        let sample = analyzer.take_dry().unwrap();
        assert!(sample.is_full());
        assert_eq!(sample.samples.len(), 1_500);
        assert_eq!(sample.samples[0], 0.0, "nothing from before");
        assert_eq!(sample.samples[1_499], 1_499.0 / 4_000.0, "in order, no gap");
        assert_eq!(sample.peak, 1_499.0 / 4_000.0);
        assert!(analyzer.dry().is_none());
        tap.input(&[0.5; 100]);
        analyzer.update();
        assert!(analyzer.dry().is_none(), "nothing is kept unasked");
    }
}
