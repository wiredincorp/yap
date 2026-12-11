//! **High quality** noise suppression with DeepFilterNet3.
//!
//! DeepFilterNet3 ([`deep_filter_rt`], MIT or Apache-2.0, with the model
//! embedded) removes noise that overlaps the voice better than RNNoise. Its
//! model runs through tract, which allocates, and takes a few hundred
//! microseconds per 10 ms frame, so it never runs on the audio thread:
//!
//! - The audio thread ([`HighQuality`]) pushes a mono copy of the mic into a
//!   lock-free ring and pops the cleaned voice from a second ring,
//!   [`delay_samples`] after it went in.
//! - One service thread for the whole process runs the model for every
//!   high-quality suppressor, converting to and from 48 kHz on the way.
//! - The delay is the model's 30 ms (10 ms of STFT overlap and two frames of
//!   look-ahead) plus a 25 ms margin. The margin covers the 10 ms frame the
//!   service waits to fill, an audio block of up to about 13 ms and the time
//!   the model takes.
//! - Until the model is loaded (once per process, a fraction of a second), and
//!   whenever the service falls behind, the voice comes from inline RNNoise
//!   held back by the same delay, so there is never a gap. The two crossfade
//!   over 10 ms; after a fall-behind the service starts afresh.
//!
//! The model gets the mono mix of the input, and both sides get its output.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::{ArrayView2, ArrayViewMut2};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::chain::MAX_BLOCK_FRAMES;

/// The rate the model runs at.
const MODEL_RATE: u64 = 48_000;

/// The model's delay at 48 kHz: 10 ms of STFT overlap plus two 10 ms frames
/// of look-ahead ([`DfTract::delay`]).
const MODEL_DELAY: u64 = 1_440;

/// Samples per model frame at 48 kHz.
const HOP: usize = 480;

/// Room between the model's output and when the audio thread plays it.
const MARGIN_SECONDS: f64 = 0.025;

/// After a start, the model's voice is used from this long after its first
/// valid sample, once its normalisation has settled.
const WARMUP_SECONDS: f64 = 0.25;

/// The crossfade between the model's voice and inline RNNoise.
const FADE_SECONDS: f64 = 0.010;

/// Each ring holds this long of audio.
const RING_SECONDS: f64 = 1.0;

fn clamp_rate(sample_rate: u32) -> u32 {
    sample_rate.max(8_000)
}

/// The model's delay at `sample_rate`, in samples.
fn model_delay(sample_rate: u32) -> usize {
    let rate = u64::from(clamp_rate(sample_rate));
    ((MODEL_DELAY * rate + MODEL_RATE / 2) / MODEL_RATE) as usize
}

/// The margin at `sample_rate`, in samples.
fn margin(sample_rate: u32) -> usize {
    (f64::from(clamp_rate(sample_rate)) * MARGIN_SECONDS).round() as usize
}

/// The delay high quality mode adds at `sample_rate`, in samples: the
/// model's 30 ms plus the 25 ms margin, 55 ms in all. The chain reports this
/// as the effect's latency.
pub fn delay_samples(sample_rate: u32) -> u32 {
    (model_delay(sample_rate) + margin(sample_rate)) as u32
}

/// The model's attenuation limit for a range in dB below the input: -100 or
/// lower doesn't limit it.
fn attenuation_limit(range_db: f32) -> f32 {
    if range_db <= -100.0 {
        100.0
    } else {
        -range_db.min(0.0)
    }
}

/// What the audio side and the service share about one suppressor.
struct Shared {
    /// The start the audio side asks for; it counts up on each fall-behind.
    restart: AtomicU32,
    /// The start the service has made: once it equals `restart`, the rings
    /// are empty and the model is fresh.
    started: AtomicU32,
    /// Set once the suppressor runs on the audio thread. A suppressor that
    /// never runs (one prepared for a chain edit, whose running state took
    /// its place) never loads the model.
    wanted: AtomicBool,
    /// The attenuation limit, as `f32` bits.
    limit: AtomicU32,
    /// The model could not be loaded; inline RNNoise stays.
    failed: AtomicBool,
}

/// The service's ends of one suppressor's rings.
struct Endpoint {
    shared: Arc<Shared>,
    input: Consumer<f32>,
    output: Producer<f32>,
    rate: u32,
}

/// The audio side's ends.
struct Link {
    shared: Arc<Shared>,
    input: Producer<f32>,
    output: Consumer<f32>,
}

/// Hands new suppressors to the service thread, which starts with the first.
fn service() -> Option<&'static Sender<Endpoint>> {
    static SERVICE: OnceLock<Option<Sender<Endpoint>>> = OnceLock::new();
    SERVICE
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel();
            std::thread::Builder::new()
                .name("yap-deepfilter".into())
                .spawn(move || serve(receiver))
                .ok()
                .map(|_| sender)
        })
        .as_ref()
}

/// The audio thread's side of a high-quality suppressor: the rings to the
/// service, the delay that lines inline RNNoise up with the model, and the
/// crossfade between them. Everything is allocated in [`HighQuality::new`];
/// processing does not allocate, lock or block.
pub struct HighQuality {
    link: Option<Link>,
    /// The start asked for last.
    epoch: u32,
    /// The service made that start: samples flow.
    running: bool,
    /// Samples pushed since then.
    since: usize,
    /// The margin: samples played since the start before the first one the
    /// service sends back.
    lead: usize,
    /// Samples since the start before the model's voice is used.
    warmup: usize,
    /// Share of the model's voice in the output, 0 to 1.
    mix: f32,
    fade_step: f32,
    /// Starts after the first, each one a fall-behind.
    fell_behind: u32,
    /// Holds inline RNNoise's output and its dry input back by the rest of
    /// the delay: left, right, dry left, dry right.
    lines: [Box<[f32]>; 4],
    line_pos: usize,
    /// The block's mono input, and what came back from the service.
    mono: Box<[f32]>,
    model: Box<[f32]>,
    /// Dry input for the suppressor to write, left and right.
    scratch: [Box<[f64]>; 2],
    reduction_db: f32,
}

impl Clone for HighQuality {
    /// A copy without the service: it plays inline RNNoise, held back by the
    /// same delay.
    fn clone(&self) -> Self {
        Self {
            link: None,
            epoch: self.epoch,
            running: false,
            since: 0,
            lead: self.lead,
            warmup: self.warmup,
            mix: 0.0,
            fade_step: self.fade_step,
            fell_behind: self.fell_behind,
            lines: self.lines.clone(),
            line_pos: self.line_pos,
            mono: self.mono.clone(),
            model: self.model.clone(),
            scratch: self.scratch.clone(),
            reduction_db: self.reduction_db,
        }
    }
}

impl HighQuality {
    /// A suppressor for audio at `sample_rate` whose inline RNNoise already
    /// holds the voice back by `inline_delay` samples. Registers it with the
    /// service; the model loads once the suppressor first runs.
    pub(super) fn new(sample_rate: u32, inline_delay: usize) -> Box<Self> {
        let rate = clamp_rate(sample_rate);
        let total = delay_samples(rate) as usize;
        let extra = total.saturating_sub(inline_delay).max(1);
        let ring = (f64::from(rate) * RING_SECONDS) as usize;
        let shared = Arc::new(Shared {
            restart: AtomicU32::new(1),
            started: AtomicU32::new(0),
            wanted: AtomicBool::new(false),
            limit: AtomicU32::new(attenuation_limit(-100.0).to_bits()),
            failed: AtomicBool::new(false),
        });
        let (input, service_input) = RingBuffer::new(ring);
        let (service_output, output) = RingBuffer::new(ring);
        let link = service().and_then(|service| {
            service
                .send(Endpoint {
                    shared: Arc::clone(&shared),
                    input: service_input,
                    output: service_output,
                    rate,
                })
                .ok()
                .map(|()| Link {
                    shared,
                    input,
                    output,
                })
        });
        let line = || vec![0.0f32; extra].into_boxed_slice();
        Box::new(Self {
            link,
            epoch: 1,
            running: false,
            since: 0,
            lead: margin(rate),
            warmup: total + (f64::from(rate) * WARMUP_SECONDS) as usize,
            mix: 0.0,
            fade_step: 1.0 / (f64::from(rate) * FADE_SECONDS) as f32,
            fell_behind: 0,
            lines: [line(), line(), line(), line()],
            line_pos: 0,
            mono: vec![0.0; MAX_BLOCK_FRAMES].into_boxed_slice(),
            model: vec![0.0; MAX_BLOCK_FRAMES].into_boxed_slice(),
            scratch: [
                vec![0.0; MAX_BLOCK_FRAMES].into_boxed_slice(),
                vec![0.0; MAX_BLOCK_FRAMES].into_boxed_slice(),
            ],
            reduction_db: 0.0,
        })
    }

    /// Sets the most the model may take away, in dB below the input.
    pub(super) fn set_range_db(&mut self, range_db: f32) {
        if let Some(link) = &self.link {
            link.shared
                .limit
                .store(attenuation_limit(range_db).to_bits(), Ordering::Relaxed);
        }
    }

    /// Takes `live`'s delay lines, for an outgoing chain's fade.
    pub(super) fn freeze_from(&mut self, live: &Self) {
        if self.lines[0].len() == live.lines[0].len() {
            for (mine, theirs) in self.lines.iter_mut().zip(&live.lines) {
                mine.copy_from_slice(theirs);
            }
            self.line_pos = live.line_pos;
        }
        self.reduction_db = live.reduction_db;
    }

    /// How much the output is turned down against its input now, in dB.
    pub(super) fn reduction_db(&self) -> f32 {
        self.reduction_db
    }

    /// Whether the model's voice is playing (wholly or partly) now.
    pub fn model_playing(&self) -> bool {
        self.mix > 0.0
    }

    /// Times the service fell behind and started afresh.
    pub fn fell_behind(&self) -> u32 {
        self.fell_behind
    }

    /// Whether the model failed to load, so inline RNNoise plays for good.
    pub fn failed(&self) -> bool {
        self.link
            .as_ref()
            .is_some_and(|link| link.shared.failed.load(Ordering::Relaxed))
    }

    /// Room in the block buffers, in frames.
    pub(super) fn block_frames(&self) -> usize {
        self.mono.len()
    }

    /// Lends out the dry buffers; [`HighQuality::put_scratch`] returns them.
    /// Moves pointers only.
    pub(super) fn take_scratch(&mut self) -> [Box<[f64]>; 2] {
        std::mem::take(&mut self.scratch)
    }

    pub(super) fn put_scratch(&mut self, scratch: [Box<[f64]>; 2]) {
        self.scratch = scratch;
    }

    /// The mono input of the next block, to be filled before
    /// [`HighQuality::process`].
    pub(super) fn mono_mut(&mut self, frames: usize) -> &mut [f32] {
        &mut self.mono[..frames]
    }

    /// Finishes a block. `left` and `right` hold inline RNNoise's output and
    /// become the output; `dry_left` and `dry_right` hold the input inline
    /// RNNoise heard and become the input from the whole delay ago. With
    /// `frozen`, the service is left alone and inline RNNoise plays.
    pub(super) fn process(
        &mut self,
        left: &mut [f64],
        right: &mut [f64],
        dry_left: &mut [f64],
        dry_right: &mut [f64],
        frozen: bool,
        fallback_reduction_db: f32,
    ) {
        let frames = left.len();
        // The rest of the delay, so inline RNNoise lines up with the model.
        let len = self.lines[0].len();
        for index in 0..frames {
            let pos = self.line_pos;
            for (line, sample) in self.lines.iter_mut().zip([
                &mut left[index],
                &mut right[index],
                &mut dry_left[index],
                &mut dry_right[index],
            ]) {
                let held = line[pos];
                line[pos] = *sample as f32;
                *sample = f64::from(held);
            }
            self.line_pos = if pos + 1 == len { 0 } else { pos + 1 };
        }
        if frozen {
            self.reduction_db = fallback_reduction_db;
            return;
        }

        let since = self.since;
        let (first, got, short) = self.exchange(frames);
        let fade_in = self.fade_step;
        // Short of samples: fade out over the ones that came, then start afresh.
        let fade_out = if short {
            self.mix / got.max(1) as f32
        } else {
            self.fade_step
        };
        let (mut heard, mut kept) = (0.0f64, 0.0f64);
        for index in 0..frames {
            let valid = index >= first && index < first + got;
            let target = if valid && !short && since + index >= self.warmup {
                1.0
            } else {
                0.0
            };
            let voice = self.model[index];
            if !valid || !voice.is_finite() {
                self.mix = 0.0;
                continue;
            }
            self.mix = if self.mix < target {
                (self.mix + fade_in).min(1.0)
            } else {
                (self.mix - fade_out).max(0.0)
            };
            if self.mix > 0.0 {
                let mix = f64::from(self.mix);
                let voice = f64::from(voice);
                left[index] += (voice - left[index]) * mix;
                right[index] += (voice - right[index]) * mix;
                let dry = 0.5 * (dry_left[index] + dry_right[index]);
                heard += dry * dry;
                kept += voice * voice;
            }
        }
        self.reduction_db = if self.mix >= 0.5 {
            if heard > 1e-9 {
                (10.0 * (heard / kept.max(1e-12)).log10()).clamp(0.0, 100.0) as f32
            } else {
                0.0
            }
        } else {
            fallback_reduction_db
        };
    }

    /// Pushes the block's mono input to the service and pops what is due.
    /// Returns where the service's samples start in the block, how many came,
    /// and whether some were missing (the service fell behind).
    fn exchange(&mut self, frames: usize) -> (usize, usize, bool) {
        let Some(link) = &mut self.link else {
            return (frames, 0, false);
        };
        if !link.shared.wanted.load(Ordering::Relaxed) {
            link.shared.wanted.store(true, Ordering::Relaxed);
        }
        if !self.running {
            // What came back before the start belongs to the last one.
            discard(&mut link.output);
            if link.shared.started.load(Ordering::Acquire) != self.epoch {
                return (frames, 0, false);
            }
            discard(&mut link.output);
            self.running = true;
            self.since = 0;
        }
        let pushed = match link.input.write_chunk_uninit(frames) {
            Ok(chunk) => {
                chunk.fill_from_iter(self.mono[..frames].iter().copied());
                true
            }
            Err(_) => false,
        };
        let first = self.lead.saturating_sub(self.since).min(frames);
        let due = frames - first;
        self.since += frames;
        let got = if pushed {
            due.min(link.output.slots())
        } else {
            0
        };
        if got > 0
            && let Ok(chunk) = link.output.read_chunk(got)
        {
            let (a, b) = chunk.as_slices();
            self.model[first..first + a.len()].copy_from_slice(a);
            self.model[first + a.len()..first + got].copy_from_slice(b);
            chunk.commit_all();
        }
        let short = got < due || !pushed;
        if short {
            self.restart();
        }
        (first, got, short)
    }

    /// Asks the service for a fresh start; inline RNNoise plays until then.
    fn restart(&mut self) {
        self.running = false;
        self.epoch = self.epoch.wrapping_add(1);
        self.fell_behind = self.fell_behind.saturating_add(1);
        if let Some(link) = &self.link {
            link.shared.restart.store(self.epoch, Ordering::Release);
        }
    }
}

/// Empties `ring` without looking at it.
fn discard(ring: &mut Consumer<f32>) {
    let stale = ring.slots();
    if stale > 0
        && let Ok(chunk) = ring.read_chunk(stale)
    {
        chunk.commit_all();
    }
}

/// The service thread: runs the model for every registered suppressor until
/// the process ends. A suppressor leaves when its audio side is dropped.
fn serve(receiver: Receiver<Endpoint>) {
    let _priority = AudioPriority::enter();
    // The loaded model, cloned for each fresh start; `None` until it is first
    // needed, `Some(None)` when it could not be loaded.
    let mut template: Option<Option<DfTract>> = None;
    let mut jobs: Vec<Job> = Vec::new();
    loop {
        if jobs.is_empty() {
            match receiver.recv() {
                Ok(endpoint) => jobs.push(Job::new(endpoint)),
                Err(_) => return,
            }
        }
        while let Ok(endpoint) = receiver.try_recv() {
            jobs.push(Job::new(endpoint));
        }
        jobs.retain(|job| !job.input.is_abandoned());
        let mut worked = false;
        for job in &mut jobs {
            worked |= job.step(&mut template);
        }
        if !worked {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Loads the embedded model.
pub fn load_model() -> Option<DfTract> {
    DfTract::new(DfParams::default(), &RuntimeParams::default()).ok()
}

/// One suppressor's work on the service thread.
struct Job {
    shared: Arc<Shared>,
    input: Consumer<f32>,
    output: Producer<f32>,
    stream: Option<Stream>,
    rate: u32,
}

impl Job {
    fn new(endpoint: Endpoint) -> Self {
        Self {
            shared: endpoint.shared,
            input: endpoint.input,
            output: endpoint.output,
            stream: None,
            rate: endpoint.rate,
        }
    }

    /// Makes a start the audio side asked for, or processes what it sent.
    /// Returns whether there was anything to do.
    fn step(&mut self, template: &mut Option<Option<DfTract>>) -> bool {
        let asked = self.shared.restart.load(Ordering::Acquire);
        if asked != self.shared.started.load(Ordering::Relaxed) {
            if !self.shared.wanted.load(Ordering::Relaxed) {
                return false;
            }
            let Some(model) = template.get_or_insert_with(load_model) else {
                self.shared.failed.store(true, Ordering::Relaxed);
                return false;
            };
            self.stream = Some(Stream::new(model.clone(), self.rate));
            let stale = self.input.slots();
            if let Ok(chunk) = self.input.read_chunk(stale) {
                chunk.commit_all();
            }
            self.shared.started.store(asked, Ordering::Release);
            return true;
        }
        let Some(stream) = &mut self.stream else {
            return false;
        };
        let available = self.input.slots();
        if available == 0 {
            return false;
        }
        let Ok(chunk) = self.input.read_chunk(available) else {
            return false;
        };
        let (a, b) = chunk.as_slices();
        stream.incoming.clear();
        stream.incoming.extend_from_slice(a);
        stream.incoming.extend_from_slice(b);
        chunk.commit_all();
        stream.set_limit(f32::from_bits(self.shared.limit.load(Ordering::Relaxed)));
        stream.run();
        let room = self.output.slots().min(stream.outgoing.len());
        if let Ok(chunk) = self.output.write_chunk_uninit(room) {
            chunk.fill_from_iter(stream.outgoing.drain(..room));
        }
        // No room means the audio side stopped reading; it starts afresh.
        stream.outgoing.clear();
        true
    }
}

/// The model and the conversions around it for one suppressor. Every
/// device-rate sample in maps to one out: output `n` is the model's voice for
/// input `n` minus [`model_delay`].
pub struct Stream {
    model: DfTract,
    limit: f32,
    down: Option<Resampler>,
    up: Option<Resampler>,
    /// Device-rate input not yet converted.
    pub incoming: Vec<f32>,
    /// 48 kHz input not yet a whole frame.
    pending: Vec<f32>,
    frame_out: Vec<f32>,
    converted: Vec<f32>,
    /// Device-rate output ready to send.
    pub outgoing: Vec<f32>,
}

impl Stream {
    /// A stream at `sample_rate` through `model`, which should be fresh.
    pub fn new(model: DfTract, sample_rate: u32) -> Self {
        let rate = u64::from(clamp_rate(sample_rate));
        let (down, up) = if rate == MODEL_RATE {
            (None, None)
        } else {
            (
                Some(Resampler::new(rate, MODEL_RATE)),
                Some(Resampler::new(MODEL_RATE, rate)),
            )
        };
        Self {
            model,
            limit: 100.0,
            down,
            up,
            incoming: Vec::new(),
            pending: Vec::new(),
            frame_out: vec![0.0; HOP],
            converted: Vec::new(),
            outgoing: Vec::new(),
        }
    }

    /// Sets the model's attenuation limit in dB (100 doesn't limit it).
    pub fn set_limit(&mut self, limit: f32) {
        if limit != self.limit {
            self.limit = limit;
            self.model.set_atten_lim(limit);
        }
    }

    /// Runs `incoming` through, appending what is ready to `outgoing`.
    pub fn run(&mut self) {
        match &mut self.down {
            Some(down) => down.process(&self.incoming, &mut self.pending),
            None => self.pending.extend_from_slice(&self.incoming),
        }
        self.incoming.clear();
        let frames = self.pending.len() / HOP;
        self.converted.clear();
        for frame in self.pending.as_chunks::<HOP>().0 {
            let noisy = ArrayView2::from_shape((1, HOP), &frame[..]).expect("one frame");
            let enhanced =
                ArrayViewMut2::from_shape((1, HOP), &mut self.frame_out[..]).expect("one frame");
            if self.model.process(noisy, enhanced).is_err() {
                self.frame_out.copy_from_slice(frame);
            }
            self.converted.extend_from_slice(&self.frame_out);
        }
        self.pending.drain(..frames * HOP);
        match &mut self.up {
            Some(up) => up.process(&self.converted, &mut self.outgoing),
            None => self.outgoing.extend_from_slice(&self.converted),
        }
    }
}

/// Converts between two fixed rates with a Kaiser-windowed sinc, exactly:
/// output `j` is the input at `j * from / to` samples, so over any stretch
/// the counts in and out keep the rates' ratio and the timing doesn't move.
/// It holds back the kernel's half width of input until that arrives.
pub struct Resampler {
    from: u64,
    to: u64,
    /// Input samples on each side of an output's position.
    half: u64,
    /// The kernel at [`PHASES`] points per input sample, from 0 out to `half`.
    table: Vec<f32>,
    /// Input from absolute index `base`; the first input is at index `half`.
    history: Vec<f32>,
    base: u64,
    /// The next output's position: `position + fraction / to`.
    position: u64,
    fraction: u64,
}

/// Kernel table points per input sample.
const PHASES: usize = 256;

impl Resampler {
    pub fn new(from: u64, to: u64) -> Self {
        // Down: cut below the new Nyquist. Up: keep the input's band.
        let ratio = (to as f64 / from as f64).min(1.0);
        let cutoff = 0.45 * ratio;
        let half = (16.0 / ratio).ceil() as u64;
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
        let points = half as usize * PHASES + 2;
        let table = (0..points)
            .map(|index| {
                let d = index as f64 / PHASES as f64;
                let sinc = if d == 0.0 {
                    1.0
                } else {
                    let x = std::f64::consts::PI * 2.0 * cutoff * d;
                    x.sin() / x
                };
                let r = (d / half as f64).min(1.0);
                (2.0 * cutoff * sinc * i0(beta * (1.0 - r * r).sqrt()) / i0(beta)) as f32
            })
            .collect();
        Self {
            from,
            to,
            half,
            table,
            history: vec![0.0; half as usize],
            base: 0,
            position: half,
            fraction: 0,
        }
    }

    fn kernel(&self, distance: f64) -> f32 {
        let x = distance.abs() * PHASES as f64;
        let index = x as usize;
        if index + 1 >= self.table.len() {
            return 0.0;
        }
        let t = (x - index as f64) as f32;
        self.table[index] + (self.table[index + 1] - self.table[index]) * t
    }

    /// Takes `input` and appends every output it completes to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.history.extend_from_slice(input);
        let end = self.base + self.history.len() as u64;
        while self.position + self.half < end {
            let mu = self.fraction as f64 / self.to as f64;
            let first = self.position + 1 - self.half;
            let mut sum = 0.0f32;
            for index in first..=self.position + self.half {
                let distance = index as f64 - (self.position as f64 + mu);
                sum += self.history[(index - self.base) as usize] * self.kernel(distance);
            }
            out.push(sum);
            self.fraction += self.from;
            self.position += self.fraction / self.to;
            self.fraction %= self.to;
        }
        let keep_from = self.position + 1 - self.half;
        if keep_from > self.base {
            let drop = ((keep_from - self.base) as usize).min(self.history.len());
            self.history.drain(..drop);
            self.base += drop as u64;
        }
    }
}

/// Registers the service thread with MMCSS's "Audio" task while it lives, so
/// ordinary work doesn't hold it up. The audio threads themselves run as "Pro
/// Audio" at critical priority, above it.
struct AudioPriority(windows::Win32::Foundation::HANDLE);

impl AudioPriority {
    fn enter() -> Option<Self> {
        use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
        let mut task_index = 0u32;
        // SAFETY: plain registration of the current thread. Failure only
        // means the thread keeps normal priority.
        unsafe {
            AvSetMmThreadCharacteristicsW(windows::core::w!("Audio"), &mut task_index)
                .ok()
                .map(Self)
        }
    }
}

impl Drop for AudioPriority {
    fn drop(&mut self) {
        use windows::Win32::System::Threading::AvRevertMmThreadCharacteristics;
        // SAFETY: handle returned by AvSetMmThreadCharacteristicsW on this thread.
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
        }
    }
}
