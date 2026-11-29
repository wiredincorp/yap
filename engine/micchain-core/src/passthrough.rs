//! Live microphone path: capture endpoint -> lock-free ring -> render endpoint.
//!
//! Two real-time threads, one per endpoint, each woken by its WASAPI event and
//! registered with MMCSS as `Pro Audio`. They share a single-producer /
//! single-consumer ring of interleaved stereo `f32` at the capture sample rate,
//! plus a handful of atomics for control and statistics.
//!
//! Real-time rules for everything inside the two stream loops: no allocation,
//! no locks, no logging, no blocking call other than the wait on the endpoint's
//! own event.
//!
//! The capture and render endpoints may run on different hardware clocks. This
//! module uses bounded cubic interpolation with slowly filtered fill feedback to
//! follow clock drift. Emergency trimming and underrun recovery remain counted.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, EDataFlow, IAudioCaptureClient, IAudioClient,
    IAudioClient3, IAudioRenderClient, IAudioSessionControl, IAudioSessionControl2, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0, eCapture, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    WaitForSingleObject,
};
use windows::core::{HSTRING, Interface, w};

use crate::chain::{ChainConfig, ChainProcessor, ChainUpdate, MAX_EFFECTS, Retired};
use crate::com::{CoTaskMem, ComApartment, describe, endpoint_id, friendly_name};
use crate::devices::read_mix_format;
use crate::dsp::{ENGINE_CHANNELS, from_stereo, to_stereo};
use crate::resample::DriftResampler;

/// How long a stream thread waits on its endpoint event before re-checking the
/// stop flag. Also bounds how long stopping a stream takes.
const WAIT_SLICE_MS: u32 = 100;

/// An endpoint that raises no event for this long has stalled.
const STALL_MS: u32 = 2_000;

/// Ring capacity. Far more than the path ever holds in normal operation; it
/// only has to absorb a stalled render side long enough for it to be noticed.
const RING_MS: u32 = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct PassthroughConfig {
    pub chain: ChainConfig,
    /// Capture endpoint ID, or `None` for the default recording device.
    pub capture_device: Option<String>,
    /// Render endpoint ID, or `None` for the default playback device.
    pub render_device: Option<String>,
    /// Take this capture channel alone (0-based) and send it to both sides,
    /// or `None` to use the device's channels as they are.
    pub capture_channel: Option<u16>,
    /// Ask for the smallest shared-mode period each driver offers.
    pub low_latency: bool,
    /// Initial output gain, linear.
    pub gain: f32,
    pub muted: bool,
}

/// How one endpoint was actually opened.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamInfo {
    pub device_id: String,
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Frames exchanged with Windows per wake-up.
    pub period_frames: u32,
    /// Size of the endpoint buffer Windows allocated for this stream.
    pub buffer_frames: u32,
    /// Maximum stream latency Windows reports, in milliseconds.
    pub stream_latency_ms: f32,
    /// `true` when the stream runs at the audio engine's own format through
    /// `IAudioClient3`. `false` means Windows converts sample rate or sample
    /// format for us, which costs latency and pins the period at the default.
    pub native_format: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PassthroughInfo {
    pub capture: StreamInfo,
    pub render: StreamInfo,
    /// Sample rate of the path between the two endpoints (the capture rate).
    pub sample_rate: u32,
    /// Frames the path keeps buffered between the endpoints to ride out
    /// scheduling jitter.
    pub target_buffer_frames: u32,
}

/// Counters since the stream started, plus levels since the previous snapshot.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PassthroughStats {
    pub capture_frames: u64,
    pub render_frames: u64,
    /// Times Windows flagged a gap in the captured signal.
    pub capture_glitches: u64,
    /// Frames discarded because the path between the endpoints was overfull.
    pub dropped_frames: u64,
    /// Times the render side ran out of captured audio and played silence.
    pub underruns: u64,
    pub underrun_frames: u64,
    /// Frames currently buffered between the endpoints.
    pub buffered_frames: u32,
    /// Peak input level since the previous snapshot, linear, before gain.
    pub input_peak: f32,
    /// Peak output level since the previous snapshot, linear, after gain.
    pub output_peak: f32,
    /// Diagnostic buffer estimate in milliseconds: periods, padding, ring
    /// occupancy and reported stream latencies. These can overlap; this is
    /// neither measured round-trip latency nor a guaranteed lower bound.
    pub latency_ms: f32,
    pub chain_updates: u64,
}

/// Counters of a monitor output since it was attached.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorStats {
    pub render_frames: u64,
    pub dropped_frames: u64,
    pub underruns: u64,
    pub underrun_frames: u64,
    pub buffered_frames: u32,
    pub failed: bool,
}

/// Optional diagnostic samples. Written to a bounded SPSC queue, never logged
/// or allocated on the audio thread. Normal app streams do not enable tracing.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderTrace {
    pub elapsed_us: u64,
    pub capture_frames: u64,
    pub buffered: u32,
    pub padding: u32,
    pub want: u32,
    pub needed: u32,
    pub played: u32,
    pub primed: bool,
    pub ratio: f64,
}

#[derive(Debug, Clone)]
pub struct AudioError {
    message: String,
}

impl AudioError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    fn windows(context: &str, error: &windows::core::Error) -> Self {
        Self::new(format!("{context}: {}", describe(error)))
    }
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AudioError {}

/// State shared between the control side and the stream threads of one output.
struct Shared {
    stop: AtomicBool,
    failed: AtomicBool,
    gain_bits: AtomicU32,
    muted: AtomicBool,

    capture_frames: AtomicU64,
    render_frames: AtomicU64,
    capture_glitches: AtomicU64,
    dropped_frames: AtomicU64,
    underruns: AtomicU64,
    underrun_frames: AtomicU64,
    buffered_frames: AtomicU32,
    render_padding_frames: AtomicU32,
    chain_updates: AtomicU64,
    /// Peaks are non-negative floats stored as bits, so integer `fetch_max`
    /// orders them correctly.
    input_peak_bits: AtomicU32,
    output_peak_bits: AtomicU32,
}

impl Shared {
    fn new(gain: f32, muted: bool) -> Self {
        Self {
            stop: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            gain_bits: AtomicU32::new(gain.to_bits()),
            muted: AtomicBool::new(muted),
            capture_frames: AtomicU64::new(0),
            render_frames: AtomicU64::new(0),
            capture_glitches: AtomicU64::new(0),
            dropped_frames: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            underrun_frames: AtomicU64::new(0),
            buffered_frames: AtomicU32::new(0),
            render_padding_frames: AtomicU32::new(0),
            chain_updates: AtomicU64::new(0),
            input_peak_bits: AtomicU32::new(0),
            output_peak_bits: AtomicU32::new(0),
        }
    }

    fn note_peak(slot: &AtomicU32, peak: f32) {
        if peak > 0.0 {
            slot.fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
    }
}

/// A second output fed from the same capture and the same processed chain.
/// Owned by the capture thread while attached.
struct Tap {
    producer: Producer<f32>,
    shared: Arc<Shared>,
}

enum TapCommand {
    /// Boxed on the control side so the audio thread never allocates.
    Attach(Box<Tap>),
    Detach,
}

/// An attached monitor output.
struct Monitor {
    shared: Arc<Shared>,
    info: StreamInfo,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A running capture-to-render path. One capture stream feeds one effect chain;
/// its output goes to the main render endpoint and, optionally, a monitor
/// endpoint. Dropping it stops every stream.
pub struct Passthrough {
    shared: Arc<Shared>,
    info: PassthroughInfo,
    low_latency: bool,
    threads: Vec<JoinHandle<()>>,
    chain_updates: Producer<ChainUpdate>,
    retired: Consumer<Retired>,
    taps: Producer<TapCommand>,
    monitor: Option<Monitor>,
}

impl Passthrough {
    /// Opens both endpoints and starts streaming. Blocks until both streams
    /// are running or one of them has failed to open.
    ///
    /// `on_failure` is called at most once, from a stream thread, if a running
    /// stream dies (device unplugged, format changed, driver stalled). The
    /// path is silent from then on and should be dropped and, if wanted,
    /// started again. The callback must not block.
    pub fn start(
        config: PassthroughConfig,
        on_failure: impl Fn(AudioError) + Send + Sync + 'static,
    ) -> Result<Self, AudioError> {
        let chain = config.chain.clone();
        Self::start_internal(config, on_failure, None, move |rate| {
            chain.prepare(rate).map(Into::into)
        })
    }

    /// Like [`Passthrough::start`], but `initial` builds the first chain update,
    /// including plugin nodes, once the capture sample rate is known. Plugins
    /// are then active from the first processed sample.
    pub fn start_with(
        config: PassthroughConfig,
        on_failure: impl Fn(AudioError) + Send + Sync + 'static,
        initial: impl FnOnce(u32) -> Result<ChainUpdate, String>,
    ) -> Result<Self, AudioError> {
        Self::start_internal(config, on_failure, None, initial)
    }

    /// Diagnostic-only variant. The caller drains the bounded queue away from
    /// the audio thread; if it falls behind, trace samples are discarded.
    pub fn start_traced(
        config: PassthroughConfig,
        on_failure: impl Fn(AudioError) + Send + Sync + 'static,
    ) -> Result<(Self, Consumer<RenderTrace>), AudioError> {
        let (producer, consumer) = RingBuffer::new(1024);
        let chain = config.chain.clone();
        Self::start_internal(config, on_failure, Some(producer), move |rate| {
            chain.prepare(rate).map(Into::into)
        })
        .map(|path| (path, consumer))
    }

    fn start_internal(
        config: PassthroughConfig,
        on_failure: impl Fn(AudioError) + Send + Sync + 'static,
        trace: Option<Producer<RenderTrace>>,
        initial: impl FnOnce(u32) -> Result<ChainUpdate, String>,
    ) -> Result<Self, AudioError> {
        config.chain.validate().map_err(AudioError::new)?;
        let shared = Arc::new(Shared::new(config.gain, config.muted));
        let on_failure: Arc<dyn Fn(AudioError) + Send + Sync> = Arc::new(on_failure);

        // Capture opens first: its sample rate is the rate of the whole path.
        let (capture_ready_tx, capture_ready_rx) = mpsc::channel();
        let (capture_go_tx, capture_go_rx) = mpsc::channel::<CaptureStart>();
        let capture_thread = {
            let shared = Arc::clone(&shared);
            let on_failure = Arc::clone(&on_failure);
            let device = config.capture_device.clone();
            let (channel, low_latency) = (config.capture_channel, config.low_latency);
            spawn_stream_thread("micchain-capture", move || {
                capture_thread(
                    device,
                    channel,
                    low_latency,
                    shared,
                    capture_ready_tx,
                    capture_go_rx,
                    on_failure,
                );
            })?
        };
        let capture = match capture_ready_rx.recv() {
            Ok(Ok(info)) => info,
            Ok(Err(error)) => {
                let _ = capture_thread.join();
                return Err(error);
            }
            Err(_) => return Err(AudioError::new("the capture thread exited during startup")),
        };

        let (render_ready_tx, render_ready_rx) = mpsc::channel();
        let (render_go_tx, render_go_rx) = mpsc::channel::<RenderStart>();
        let render_thread = {
            let shared = Arc::clone(&shared);
            let on_failure = Arc::clone(&on_failure);
            let device = config.render_device.clone();
            let (path_rate, low_latency) = (capture.sample_rate, config.low_latency);
            spawn_stream_thread("micchain-render", move || {
                render_thread(
                    device,
                    path_rate,
                    low_latency,
                    shared,
                    render_ready_tx,
                    render_go_rx,
                    on_failure,
                );
            })
        };
        let render_thread = match render_thread {
            Ok(thread) => thread,
            Err(error) => {
                drop(capture_go_tx);
                let _ = capture_thread.join();
                return Err(error);
            }
        };
        let render = match render_ready_rx.recv() {
            Ok(Ok(info)) => info,
            failure => {
                // Dropping the senders tells both threads to close their endpoints.
                drop(capture_go_tx);
                drop(render_go_tx);
                let _ = capture_thread.join();
                let _ = render_thread.join();
                return Err(match failure {
                    Ok(Err(error)) => error,
                    _ => AudioError::new("the render thread exited during startup"),
                });
            }
        };

        // Both endpoints are open. Build the first chain (this may create
        // plugin nodes) before any audio is processed.
        let first = match initial(capture.sample_rate) {
            Ok(update) => update,
            Err(error) => {
                drop(capture_go_tx);
                drop(render_go_tx);
                let _ = capture_thread.join();
                let _ = render_thread.join();
                return Err(AudioError::new(error));
            }
        };

        let target_buffer_frames = target_fill(capture.period_frames, render.period_frames, {
            capture.sample_rate
        });
        let ring_frames = (capture.sample_rate / 1000 * RING_MS) as usize;
        let (producer, consumer) = RingBuffer::<f32>::new(ring_frames * ENGINE_CHANNELS);
        let (chain_updates, chain_receiver) = RingBuffer::new(4);
        let (retired_tx, retired) = RingBuffer::new(4 * MAX_EFFECTS + 8);
        let (taps, tap_receiver) = RingBuffer::new(4);
        let mut processor =
            ChainProcessor::new(first.chain, capture.sample_rate).with_retired(retired_tx);
        processor.apply(first);

        // Hand each thread its end of the ring to start it.
        let started = render_go_tx
            .send(RenderStart {
                samples: consumer,
                target_fill: target_buffer_frames,
                trace,
            })
            .is_ok()
            && capture_go_tx
                .send(CaptureStart {
                    producer,
                    processor,
                    updates: chain_receiver,
                    taps: tap_receiver,
                })
                .is_ok();
        if !started {
            shared.stop.store(true, Ordering::Relaxed);
            let _ = capture_thread.join();
            let _ = render_thread.join();
            return Err(AudioError::new("a stream thread exited before starting"));
        }

        Ok(Self {
            shared,
            info: PassthroughInfo {
                sample_rate: capture.sample_rate,
                target_buffer_frames,
                capture,
                render,
            },
            low_latency: config.low_latency,
            threads: vec![capture_thread, render_thread],
            chain_updates,
            retired,
            taps,
            monitor: None,
        })
    }

    /// Replaces the chain with built-in stages only; plugin stages pass audio
    /// through. Use [`Passthrough::update_chain`] to install plugin nodes.
    pub fn set_chain(&mut self, config: &ChainConfig) -> Result<(), String> {
        let prepared = config.prepare(self.info.sample_rate)?;
        self.update_chain(prepared.into())
            .map_err(|_| "audio is applying earlier chain edits; retry shortly".to_owned())
    }

    /// Queues a chain update for the audio thread. On a full queue the update,
    /// with any plugin nodes it carries, is handed back.
    #[allow(clippy::result_large_err)]
    pub fn update_chain(&mut self, update: ChainUpdate) -> Result<(), ChainUpdate> {
        self.drop_retired();
        self.chain_updates
            .push(update)
            .map_err(|error| match error {
                rtrb::PushError::Full(update) => update,
            })
    }

    /// Frees everything the audio thread has handed back. Call regularly from
    /// the control side; plugin nodes are released here, not on the audio thread.
    pub fn drop_retired(&mut self) -> usize {
        let mut count = 0;
        while let Ok(item) = self.retired.pop() {
            drop(item);
            count += 1;
        }
        count
    }

    pub fn info(&self) -> &PassthroughInfo {
        &self.info
    }

    /// Sets the output gain (linear). Takes effect within one render period,
    /// ramped to avoid clicks.
    pub fn set_gain(&self, gain: f32) {
        self.shared
            .gain_bits
            .store(gain.max(0.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    /// `true` once a stream has died; the path will not recover by itself.
    pub fn has_failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }

    /// Opens `device` (or the default playback device) as a monitor output fed
    /// by the same processed signal. Replaces any monitor already attached.
    /// A monitor failure never affects the main output.
    pub fn attach_monitor(&mut self, device: Option<&str>, gain: f32) -> Result<(), AudioError> {
        self.detach_monitor();
        let shared = Arc::new(Shared::new(gain, false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<RenderStart>();
        let thread = {
            let shared = Arc::clone(&shared);
            let device = device.map(str::to_owned);
            let (rate, low_latency) = (self.info.sample_rate, self.low_latency);
            spawn_stream_thread("micchain-monitor", move || {
                render_thread(
                    device,
                    rate,
                    low_latency,
                    shared,
                    ready_tx,
                    go_rx,
                    Arc::new(|_| {}),
                );
            })?
        };
        let info = match ready_rx.recv() {
            Ok(Ok(info)) => info,
            failure => {
                drop(go_tx);
                let _ = thread.join();
                return Err(match failure {
                    Ok(Err(error)) => error,
                    _ => AudioError::new("the monitor thread exited during startup"),
                });
            }
        };
        let target = target_fill(
            self.info.capture.period_frames,
            info.period_frames,
            self.info.sample_rate,
        );
        let ring_frames = (self.info.sample_rate / 1000 * RING_MS) as usize;
        let (producer, consumer) = RingBuffer::<f32>::new(ring_frames * ENGINE_CHANNELS);
        let monitor = Monitor {
            shared: Arc::clone(&shared),
            info,
            thread: Some(thread),
        };
        let started = go_tx
            .send(RenderStart {
                samples: consumer,
                target_fill: target,
                trace: None,
            })
            .is_ok();
        let attached = started
            && self
                .taps
                .push(TapCommand::Attach(Box::new(Tap { producer, shared })))
                .is_ok();
        if !attached {
            drop(monitor);
            return Err(AudioError::new("the monitor output could not be attached"));
        }
        self.monitor = Some(monitor);
        Ok(())
    }

    /// Stops the monitor output, if any.
    pub fn detach_monitor(&mut self) {
        if let Some(monitor) = self.monitor.take() {
            let _ = self.taps.push(TapCommand::Detach);
            drop(monitor);
        }
        self.drop_retired();
    }

    /// How the monitor endpoint was opened, while one is attached.
    pub fn monitor_info(&self) -> Option<&StreamInfo> {
        self.monitor.as_ref().map(|monitor| &monitor.info)
    }

    /// `true` when an attached monitor output has stopped working.
    pub fn monitor_failed(&self) -> bool {
        self.monitor
            .as_ref()
            .is_some_and(|monitor| monitor.shared.failed.load(Ordering::Relaxed))
    }

    /// Counters of the attached monitor output, for diagnostics.
    /// `dropped_frames` counts processed frames its ring could not take.
    pub fn monitor_stats(&self) -> Option<MonitorStats> {
        self.monitor.as_ref().map(|monitor| {
            let shared = &monitor.shared;
            MonitorStats {
                render_frames: shared.render_frames.load(Ordering::Relaxed),
                dropped_frames: shared.dropped_frames.load(Ordering::Relaxed),
                underruns: shared.underruns.load(Ordering::Relaxed),
                underrun_frames: shared.underrun_frames.load(Ordering::Relaxed),
                buffered_frames: shared.buffered_frames.load(Ordering::Relaxed),
                failed: shared.failed.load(Ordering::Relaxed),
            }
        })
    }

    pub fn set_monitor_gain(&self, gain: f32) {
        if let Some(monitor) = &self.monitor {
            monitor
                .shared
                .gain_bits
                .store(gain.max(0.0).to_bits(), Ordering::Relaxed);
        }
    }

    /// Takes a snapshot. Peak levels reset on every call, so one reader should
    /// own the polling.
    pub fn stats(&self) -> PassthroughStats {
        let shared = &self.shared;
        let buffered_frames = shared.buffered_frames.load(Ordering::Relaxed);
        let render_padding = shared.render_padding_frames.load(Ordering::Relaxed);
        let rate = self.info.sample_rate as f32;
        let frames_to_ms = |frames: u32| frames as f32 * 1000.0 / rate;

        PassthroughStats {
            capture_frames: shared.capture_frames.load(Ordering::Relaxed),
            render_frames: shared.render_frames.load(Ordering::Relaxed),
            capture_glitches: shared.capture_glitches.load(Ordering::Relaxed),
            dropped_frames: shared.dropped_frames.load(Ordering::Relaxed),
            underruns: shared.underruns.load(Ordering::Relaxed),
            underrun_frames: shared.underrun_frames.load(Ordering::Relaxed),
            buffered_frames,
            chain_updates: shared.chain_updates.load(Ordering::Relaxed),
            input_peak: f32::from_bits(shared.input_peak_bits.swap(0, Ordering::Relaxed)),
            output_peak: f32::from_bits(shared.output_peak_bits.swap(0, Ordering::Relaxed)),
            latency_ms: frames_to_ms(self.info.capture.period_frames)
                + self.info.capture.stream_latency_ms
                + frames_to_ms(buffered_frames)
                + frames_to_ms(render_padding)
                + self.info.render.stream_latency_ms,
        }
    }
}

impl Drop for Passthrough {
    fn drop(&mut self) {
        self.monitor = None;
        self.shared.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        self.drop_retired();
    }
}

/// Frames to keep buffered between the endpoints, measured when the render
/// side wakes: one period to serve the request plus one period of reserve.
/// Capture/render event order can change by a whole packet even on one device.
/// Feedback targets this pre-read level; targeting only one period slowly
/// consumes the reserve and turns ordinary wake-order changes into underruns.
fn target_fill(capture_period: u32, render_period: u32, sample_rate: u32) -> u32 {
    let longer = capture_period.max(render_period);
    let shorter = capture_period.min(render_period);
    let (min_margin, max_margin) = (sample_rate / 1000, sample_rate / 200); // 1 ms ..= 5 ms
    2 * longer + (shorter / 2).clamp(min_margin, max_margin)
}

fn render_padding_target(period: u32, sample_rate: u32, capacity: u32) -> u32 {
    // The endpoint can consume two engine periods between callbacks.
    // Keep both queued so a late callback doesn't leave capture permanently
    // ahead of playback. Whatever the endpoint allocates is the hard limit.
    (2 * period + period.min(sample_rate / 1000 * 3)).min(capacity)
}

fn spawn_stream_thread(
    name: &str,
    body: impl FnOnce() + Send + 'static,
) -> Result<JoinHandle<()>, AudioError> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(body)
        .map_err(|e| AudioError::new(format!("failed to start the {name} thread: {e}")))
}

/// Registers the calling thread with MMCSS for the lifetime of the value.
struct ProAudioPriority(HANDLE);

impl ProAudioPriority {
    fn enter() -> Option<Self> {
        let mut task_index = 0u32;
        // SAFETY: plain registration of the current thread. Failure only means
        // the thread keeps normal priority, which is not fatal.
        unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) }
            .ok()
            .map(Self)
    }
}

impl Drop for ProAudioPriority {
    fn drop(&mut self) {
        // SAFETY: handle returned by AvSetMmThreadCharacteristicsW on this thread.
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
        }
    }
}

/// An auto-reset event owned by one stream thread.
struct StreamEvent(HANDLE);

impl StreamEvent {
    fn new() -> Result<Self, AudioError> {
        // SAFETY: creates an unnamed auto-reset event.
        unsafe { CreateEventW(None, false, false, None) }
            .map(Self)
            .map_err(|e| AudioError::windows("failed to create a stream event", &e))
    }
}

impl Drop for StreamEvent {
    fn drop(&mut self) {
        // SAFETY: closes the handle created in `new`.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// One opened, initialized, not yet started endpoint.
struct OpenStream {
    client: IAudioClient,
    event: StreamEvent,
    info: StreamInfo,
}

fn open_endpoint(flow: EDataFlow, device_id: Option<&str>) -> Result<IMMDevice, AudioError> {
    let what = if flow == eCapture { "input" } else { "output" };
    // SAFETY: COM is initialized on the calling stream thread.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| AudioError::windows("failed to create the device enumerator", &e))?;
        match device_id {
            Some(id) => enumerator.GetDevice(&HSTRING::from(id)).map_err(|e| {
                AudioError::windows(&format!("the selected {what} device is not available"), &e)
            }),
            None => enumerator
                .GetDefaultAudioEndpoint(flow, eConsole)
                .map_err(|e| {
                    AudioError::windows(&format!("there is no default {what} device"), &e)
                }),
        }
    }
}

/// Opens a shared-mode, event-driven stream of 32-bit float samples.
///
/// `required_rate` forces the stream's sample rate (used on the render side so
/// it accepts audio at the capture rate). Whenever the device's own mix format
/// already fits, the stream goes through `IAudioClient3` so it can use a
/// period below the 10 ms default. Otherwise Windows converts for us.
fn open_stream(
    flow: EDataFlow,
    device_id: Option<&str>,
    required_rate: Option<u32>,
    low_latency: bool,
) -> Result<OpenStream, AudioError> {
    let device = open_endpoint(flow, device_id)?;
    let device_id = endpoint_id(&device)
        .ok_or_else(|| AudioError::new("the audio device did not report an ID"))?;
    let device_name = friendly_name(&device).unwrap_or_else(|| "Unknown device".to_owned());
    let event = StreamEvent::new()?;

    // SAFETY: COM calls on the stream thread. `mix` is owned by `_mix_guard`
    // and outlives every use below.
    unsafe {
        let client3: IAudioClient3 = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| AudioError::windows(&format!("failed to open '{device_name}'"), &e))?;
        let mix = client3.GetMixFormat().map_err(|e| {
            AudioError::windows(&format!("failed to read the format of '{device_name}'"), &e)
        })?;
        let _mix_guard = CoTaskMem(mix);
        let mix_format = read_mix_format(mix);

        let fits_natively = mix_format.float
            && mix_format.bits_per_sample == 32
            && required_rate.is_none_or(|rate| rate == mix_format.sample_rate);

        let mut native: Option<(IAudioClient, u32)> = None;
        if fits_natively {
            let (mut default_period, mut fundamental, mut min_period, mut max_period) =
                (0u32, 0u32, 0u32, 0u32);
            let periods_known = client3
                .GetSharedModeEnginePeriod(
                    mix,
                    &mut default_period,
                    &mut fundamental,
                    &mut min_period,
                    &mut max_period,
                )
                .is_ok();
            if periods_known {
                let period = if low_latency {
                    min_period
                } else {
                    default_period
                };
                // Fails, for example, when another client has locked the engine
                // to a different period. The converting path below still works.
                if client3
                    .InitializeSharedAudioStream(
                        AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                        period,
                        mix,
                        None,
                    )
                    .is_ok()
                {
                    let client: IAudioClient = client3
                        .cast()
                        .map_err(|e| AudioError::windows("failed to query the audio client", &e))?;
                    native = Some((client, period));
                }
            }
        }

        let (client, sample_rate, period_frames, native_format) = match native {
            Some((client, period)) => (client, mix_format.sample_rate, period, true),
            None => {
                // A client whose initialization failed cannot be reused.
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| {
                    AudioError::windows(&format!("failed to open '{device_name}'"), &e)
                })?;
                let sample_rate = required_rate.unwrap_or(mix_format.sample_rate);
                let format = float_format(mix, sample_rate);
                client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                        0,
                        0,
                        (&raw const format).cast(),
                        None,
                    )
                    .map_err(|e| {
                        AudioError::windows(&format!("failed to start '{device_name}'"), &e)
                    })?;
                let mut default_period_hns = 0i64;
                client
                    .GetDevicePeriod(Some(&mut default_period_hns), None)
                    .map_err(|e| AudioError::windows("failed to read the device period", &e))?;
                let period = (default_period_hns as f64 * f64::from(sample_rate) / 1e7).round();
                (client, sample_rate, period as u32, false)
            }
        };

        client
            .SetEventHandle(event.0)
            .map_err(|e| AudioError::windows("failed to attach the stream event", &e))?;
        if flow == eRender {
            // Windows lowers "other" sessions by up to 80% while a call or
            // voice app is active. Our output is the processed microphone
            // (or its monitor), so being ducked reads as a random level drop.
            // Best effort: a failure only means the default ducking applies.
            if let Ok(control) = client.GetService::<IAudioSessionControl>()
                && let Ok(control) = control.cast::<IAudioSessionControl2>()
            {
                let _ = control.SetDuckingPreference(true);
            }
        }
        let buffer_frames = client
            .GetBufferSize()
            .map_err(|e| AudioError::windows("failed to read the stream buffer size", &e))?;
        let stream_latency_hns = client.GetStreamLatency().unwrap_or(0);

        Ok(OpenStream {
            client,
            event,
            info: StreamInfo {
                device_id,
                device_name,
                sample_rate,
                channels: mix_format.channels,
                period_frames: period_frames.max(1),
                buffer_frames,
                stream_latency_ms: stream_latency_hns as f32 / 10_000.0,
                native_format,
            },
        })
    }
}

/// Builds a 32-bit float format with the mix format's channel layout and the
/// given sample rate.
///
/// # Safety
/// `mix` must point to a valid `WAVEFORMATEX`, followed by the rest of a
/// `WAVEFORMATEXTENSIBLE` when its tag says so.
unsafe fn float_format(mix: *const WAVEFORMATEX, sample_rate: u32) -> WAVEFORMATEXTENSIBLE {
    const SPEAKER_FRONT_CENTER: u32 = 0x4;
    const SPEAKER_FRONT_STEREO: u32 = 0x3;

    // SAFETY: guaranteed by the caller; read_unaligned copes with the packed layout.
    let (channels, channel_mask) = unsafe {
        let base = mix.read_unaligned();
        let extensible = u32::from(base.wFormatTag) == WAVE_FORMAT_EXTENSIBLE
            && usize::from(base.cbSize)
                >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
        let mask = if extensible {
            mix.cast::<WAVEFORMATEXTENSIBLE>()
                .read_unaligned()
                .dwChannelMask
        } else {
            match base.nChannels {
                1 => SPEAKER_FRONT_CENTER,
                2 => SPEAKER_FRONT_STEREO,
                _ => 0,
            }
        };
        (base.nChannels, mask)
    };

    let block_align = channels * 4;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: sample_rate * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: 32,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: channel_mask,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

/// Reports a stream failure once and tells the other thread to stop.
fn fail(shared: &Shared, on_failure: &Arc<dyn Fn(AudioError) + Send + Sync>, error: AudioError) {
    if shared.stop.load(Ordering::Relaxed) {
        return; // Being shut down on purpose; errors on the way out are noise.
    }
    shared.stop.store(true, Ordering::Relaxed);
    if !shared.failed.swap(true, Ordering::Relaxed) {
        on_failure(error);
    }
}

/// Waits for the endpoint event. `Ok(true)` means there is work to do,
/// `Ok(false)` means stop was requested.
fn wait_for_endpoint(
    shared: &Shared,
    event: &StreamEvent,
    idle_ms: &mut u32,
    what: &str,
) -> Result<bool, AudioError> {
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        // SAFETY: waits on an event handle this thread owns.
        let wait = unsafe { WaitForSingleObject(event.0, WAIT_SLICE_MS) };
        if wait == WAIT_OBJECT_0 {
            *idle_ms = 0;
            return Ok(true);
        }
        if wait != WAIT_TIMEOUT {
            return Err(AudioError::new(format!(
                "waiting for the {what} device failed"
            )));
        }
        *idle_ms += WAIT_SLICE_MS;
        if *idle_ms >= STALL_MS {
            return Err(AudioError::new(format!(
                "the {what} device stopped responding"
            )));
        }
    }
}

struct CaptureStart {
    producer: Producer<f32>,
    processor: ChainProcessor,
    updates: Consumer<ChainUpdate>,
    taps: Consumer<TapCommand>,
}

fn capture_thread(
    device_id: Option<String>,
    channel: Option<u16>,
    low_latency: bool,
    shared: Arc<Shared>,
    ready: mpsc::Sender<Result<StreamInfo, AudioError>>,
    go: mpsc::Receiver<CaptureStart>,
    on_failure: Arc<dyn Fn(AudioError) + Send + Sync>,
) {
    let _apartment = match ComApartment::enter() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = ready.send(Err(AudioError::new(error)));
            return;
        }
    };
    let stream = match open_stream(eCapture, device_id.as_deref(), None, low_latency) {
        Ok(stream) => stream,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    // SAFETY: COM call on the thread that owns the client.
    let service: Result<IAudioCaptureClient, _> = unsafe { stream.client.GetService() };
    let service = match service {
        Ok(service) => service,
        Err(error) => {
            let _ = ready.send(Err(AudioError::windows(
                "failed to get the capture service",
                &error,
            )));
            return;
        }
    };
    let _ = ready.send(Ok(stream.info.clone()));

    // The control side drops the sender if the render endpoint fails to open.
    let Ok(start) = go.recv() else { return };

    // Everything the loop needs is allocated here, before it starts.
    let scratch = vec![0.0f32; stream.info.buffer_frames.max(1) as usize * ENGINE_CHANNELS];
    let _priority = ProAudioPriority::enter();
    let result = run_capture(&stream, &service, channel, &shared, start, scratch);
    // SAFETY: COM call on the thread that owns the client.
    unsafe {
        let _ = stream.client.Stop();
    }
    if let Err(error) = result {
        fail(&shared, &on_failure, error);
    }
}

fn run_capture(
    stream: &OpenStream,
    service: &IAudioCaptureClient,
    channel: Option<u16>,
    shared: &Shared,
    start: CaptureStart,
    mut scratch: Vec<f32>,
) -> Result<(), AudioError> {
    let CaptureStart {
        mut producer,
        mut processor,
        mut updates,
        mut taps,
    } = start;
    let mut tap: Option<Box<Tap>> = None;
    let in_channels = usize::from(stream.info.channels);
    let select = channel.map(usize::from);
    let scratch_frames = scratch.len() / ENGINE_CHANNELS;
    let lost = |e: windows::core::Error| AudioError::windows("the input device was lost", &e);

    // SAFETY: COM call on the thread that owns the client.
    unsafe { stream.client.Start() }
        .map_err(|e| AudioError::windows("failed to start the input stream", &e))?;

    let mut idle_ms = 0;
    let mut first_packet = true;
    while wait_for_endpoint(shared, &stream.event, &mut idle_ms, "input")? {
        while let Ok(command) = taps.pop() {
            let old = match command {
                TapCommand::Attach(new) => tap.replace(new),
                TapCommand::Detach => tap.take(),
            };
            if let Some(old) = old {
                processor.retire(Retired::Other(old));
            }
        }
        loop {
            // SAFETY: COM calls on the thread that owns the client. The buffer
            // returned by GetBuffer holds `frames` frames of `in_channels`
            // float samples and stays valid until ReleaseBuffer.
            unsafe {
                if service.GetNextPacketSize().map_err(lost)? == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut::<u8>();
                let mut frames = 0u32;
                let mut flags = 0u32;
                service
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(lost)?;

                // The first packet after a start is always flagged; later ones mean lost audio.
                if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 && !first_packet {
                    shared.capture_glitches.fetch_add(1, Ordering::Relaxed);
                }
                first_packet = false;

                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0
                    || data.is_null()
                    || !data.cast::<f32>().is_aligned();
                let total = frames as usize;
                let mut done = 0usize;
                while done < total {
                    let chunk = (total - done).min(scratch_frames);
                    let stereo = &mut scratch[..chunk * ENGINE_CHANNELS];
                    if silent {
                        stereo.fill(0.0);
                    } else {
                        let input = std::slice::from_raw_parts(
                            data.cast::<f32>().add(done * in_channels),
                            chunk * in_channels,
                        );
                        let peak = to_stereo(input, in_channels, select, stereo);
                        Shared::note_peak(&shared.input_peak_bits, peak);
                    }
                    // One chain for every output: plugins keep one state and
                    // the processing cost is paid once.
                    if processor.can_update()
                        && let Ok(update) = updates.pop()
                    {
                        processor.apply(update);
                        shared.chain_updates.fetch_add(1, Ordering::Relaxed);
                    }
                    processor.process(stereo);
                    push_frames(&mut producer, stereo, shared);
                    if let Some(tap) = &mut tap {
                        push_frames(&mut tap.producer, stereo, &tap.shared);
                    }
                    done += chunk;
                }

                service.ReleaseBuffer(frames).map_err(lost)?;
                shared
                    .capture_frames
                    .fetch_add(u64::from(frames), Ordering::Relaxed);
            }
        }
    }
    // Leaving the real-time loop: freeing here is fine.
    drop(tap);
    Ok(())
}

/// Pushes whole frames into the ring, dropping (and counting) what does not fit.
fn push_frames(producer: &mut Producer<f32>, stereo: &[f32], shared: &Shared) {
    let frames = stereo.len() / ENGINE_CHANNELS;
    let fit = (producer.slots() / ENGINE_CHANNELS).min(frames);
    if fit > 0
        && let Ok(mut chunk) = producer.write_chunk(fit * ENGINE_CHANNELS)
    {
        let (first, second) = chunk.as_mut_slices();
        let split = first.len();
        first.copy_from_slice(&stereo[..split]);
        second.copy_from_slice(&stereo[split..fit * ENGINE_CHANNELS]);
        chunk.commit_all();
    }
    if fit < frames {
        shared
            .dropped_frames
            .fetch_add((frames - fit) as u64, Ordering::Relaxed);
    }
}

struct RenderStart {
    samples: Consumer<f32>,
    target_fill: u32,
    trace: Option<Producer<RenderTrace>>,
}

fn render_thread(
    device_id: Option<String>,
    path_rate: u32,
    low_latency: bool,
    shared: Arc<Shared>,
    ready: mpsc::Sender<Result<StreamInfo, AudioError>>,
    go: mpsc::Receiver<RenderStart>,
    on_failure: Arc<dyn Fn(AudioError) + Send + Sync>,
) {
    let _apartment = match ComApartment::enter() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = ready.send(Err(AudioError::new(error)));
            return;
        }
    };
    let stream = match open_stream(eRender, device_id.as_deref(), Some(path_rate), low_latency) {
        Ok(stream) => stream,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    // SAFETY: COM call on the thread that owns the client.
    let service: Result<IAudioRenderClient, _> = unsafe { stream.client.GetService() };
    let service = match service {
        Ok(service) => service,
        Err(error) => {
            let _ = ready.send(Err(AudioError::windows(
                "failed to get the render service",
                &error,
            )));
            return;
        }
    };
    let _ = ready.send(Ok(stream.info.clone()));

    let Ok(start) = go.recv() else {
        return;
    };

    let mut cycle = RenderCycle::new(
        start,
        stream.info.buffer_frames,
        stream.info.period_frames,
        stream.info.sample_rate,
    );
    let _priority = ProAudioPriority::enter();
    let result = run_render(&stream, &service, &shared, &mut cycle);
    // SAFETY: COM call on the thread that owns the client.
    unsafe {
        let _ = stream.client.Stop();
    }
    if let Err(error) = result {
        fail(&shared, &on_failure, error);
    }
}

/// Owns the preallocated buffers and state carried from one render wake to
/// the next. The endpoint supplies its padding and submits any prepared block.
struct RenderCycle {
    samples: Consumer<f32>,
    target_fill: u32,
    trace: Option<Producer<RenderTrace>>,
    started: std::time::Instant,
    period: u32,
    target_padding: u32,
    high_water: u32,
    primed: bool,
    last_gain: f32,
    resampler: DriftResampler,
    scratch: Vec<f32>,
    source: Vec<f32>,
}

impl RenderCycle {
    fn new(start: RenderStart, buffer_frames: u32, period: u32, rate: u32) -> Self {
        let target_fill = start.target_fill;
        Self {
            samples: start.samples,
            target_fill,
            trace: start.trace,
            started: std::time::Instant::now(),
            period,
            target_padding: render_padding_target(period, rate, buffer_frames),
            high_water: target_fill + 2 * period.max(target_fill),
            primed: false,
            last_gain: 0.0,
            resampler: DriftResampler::new(),
            scratch: vec![0.0; buffer_frames.max(1) as usize * ENGINE_CHANNELS],
            source: vec![
                0.0;
                ((buffer_frames as f64 * 1.003).ceil() as usize + 4) * ENGINE_CHANNELS
            ],
        }
    }

    fn render<E>(
        &mut self,
        padding: u32,
        shared: &Shared,
        submit: impl FnOnce(RenderBlock<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        let requested = self.target_padding.saturating_sub(padding);
        if requested == 0 {
            return Ok(());
        }

        let mut buffered = (self.samples.slots() / ENGINE_CHANNELS) as u32;
        if buffered > self.high_water {
            // The path has drifted or stalled. Trim back to the target.
            let excess = buffered - self.target_fill;
            if let Ok(chunk) = self.samples.read_chunk(excess as usize * ENGINE_CHANNELS) {
                chunk.commit_all();
                shared
                    .dropped_frames
                    .fetch_add(u64::from(excess), Ordering::Relaxed);
                buffered -= excess;
            }
        }

        let (needed, take) = self.prepare_read(buffered, requested, padding);
        if self.primed && take == 0 && padding >= self.period {
            // Windows can play through the next wake.
            return Ok(());
        }
        let want = if take == 0 { requested } else { take };
        if let Some(trace) = &mut self.trace {
            let _ = trace.push(RenderTrace {
                elapsed_us: self.started.elapsed().as_micros() as u64,
                capture_frames: shared.capture_frames.load(Ordering::Relaxed),
                buffered,
                padding,
                want,
                needed: needed as u32,
                played: take,
                primed: self.primed,
                ratio: self.resampler.ratio(),
            });
        }

        let stereo = &mut self.scratch[..take as usize * ENGINE_CHANNELS];
        let mut consumed = 0u32;
        if take > 0
            && let Ok(chunk) = self.samples.read_chunk(needed * ENGINE_CHANNELS)
        {
            let input = &mut self.source[..needed * ENGINE_CHANNELS];
            let (first, second) = chunk.as_slices();
            input[..first.len()].copy_from_slice(first);
            input[first.len()..].copy_from_slice(second);
            consumed = self.resampler.process(input, stereo) as u32;
            chunk.commit(consumed as usize * ENGINE_CHANNELS);
        }

        submit(RenderBlock {
            frames: want,
            stereo,
            last_gain: &mut self.last_gain,
            shared,
        })?;

        if self.primed && take < want {
            // Ran dry. Refill to the target before playing again.
            shared.underruns.fetch_add(1, Ordering::Relaxed);
            shared
                .underrun_frames
                .fetch_add(u64::from(want - take), Ordering::Relaxed);
            self.primed = false;
            self.resampler = DriftResampler::new();
        }
        shared
            .render_frames
            .fetch_add(u64::from(take), Ordering::Relaxed);
        shared
            .buffered_frames
            .store(buffered - consumed, Ordering::Relaxed);
        shared
            .render_padding_frames
            .store(padding + want, Ordering::Relaxed);
        Ok(())
    }

    fn prepare_read(&mut self, buffered: u32, want: u32, padding: u32) -> (usize, u32) {
        self.resampler.update_fill(buffered, self.target_fill);
        let needed = self.resampler.input_frames(want as usize);
        if !self.primed && buffered >= self.target_fill.max(needed as u32) {
            self.primed = true;
        }
        if !self.primed {
            return (needed, 0);
        }
        if buffered as usize >= needed {
            return (needed, want);
        }
        // Queue a partial refill if it covers the next period together with
        // the audio Windows already has.
        let minimum = self.period.saturating_sub(padding).max(1).min(want);
        let available = self.resampler.available_output_frames(buffered as usize) as u32;
        if available >= minimum {
            return (self.resampler.input_frames(available as usize), available);
        }
        (needed, 0)
    }
}

/// A refill to write into the acquired endpoint buffer. A missing buffer is
/// submitted as endpoint silence and clears the gain history.
struct RenderBlock<'a> {
    frames: u32,
    stereo: &'a [f32],
    last_gain: &'a mut f32,
    shared: &'a Shared,
}

impl RenderBlock<'_> {
    fn write(self, out: Option<&mut [f32]>, out_channels: usize) {
        let Some(out) = out else {
            *self.last_gain = 0.0;
            return;
        };
        let gain = if self.shared.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.shared.gain_bits.load(Ordering::Relaxed))
        };
        let (played, silence) =
            out.split_at_mut(self.stereo.len() / ENGINE_CHANNELS * out_channels);
        let peak = from_stereo(self.stereo, played, out_channels, *self.last_gain, gain);
        silence.fill(0.0);
        // After silence, the next audio fades in instead of starting with a click.
        *self.last_gain = if silence.is_empty() { gain } else { 0.0 };
        Shared::note_peak(&self.shared.output_peak_bits, peak);
    }
}

fn run_render(
    stream: &OpenStream,
    service: &IAudioRenderClient,
    shared: &Shared,
    cycle: &mut RenderCycle,
) -> Result<(), AudioError> {
    let out_channels = usize::from(stream.info.channels);
    let lost = |e: windows::core::Error| AudioError::windows("the output device was lost", &e);
    let mut idle_ms = 0;

    // SAFETY: COM call on the thread that owns the client.
    unsafe { stream.client.Start() }
        .map_err(|e| AudioError::windows("failed to start the output stream", &e))?;
    while wait_for_endpoint(shared, &stream.event, &mut idle_ms, "output")? {
        // SAFETY: COM calls on the thread that owns the client. GetBuffer
        // returns room for `want` frames of `out_channels` float samples,
        // valid until ReleaseBuffer.
        unsafe {
            let padding = stream.client.GetCurrentPadding().map_err(lost)?;
            cycle.render(padding, shared, |block| {
                let want = block.frames;
                let data = service.GetBuffer(want).map_err(lost)?.cast::<f32>();
                let flags = if data.is_null() || !data.is_aligned() {
                    block.write(None, out_channels);
                    AUDCLNT_BUFFERFLAGS_SILENT.0 as u32
                } else {
                    let out = std::slice::from_raw_parts_mut(data, want as usize * out_channels);
                    block.write(Some(out), out_channels);
                    0
                };
                service.ReleaseBuffer(want, flags).map_err(lost)
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RenderReplay {
        cycle: RenderCycle,
        capture: Producer<f32>,
        shared: Shared,
        output: Vec<f32>,
    }

    impl RenderReplay {
        fn new(rate: u32, period: u32, capacity: u32) -> Self {
            let ring_frames = (rate / 1000 * RING_MS) as usize;
            let (capture, samples) = RingBuffer::new(ring_frames * ENGINE_CHANNELS);
            let start = RenderStart {
                samples,
                target_fill: target_fill(period, period, rate),
                trace: None,
            };
            Self {
                cycle: RenderCycle::new(start, capacity, period, rate),
                capture,
                shared: test_shared(),
                output: vec![0.0; capacity as usize * ENGINE_CHANNELS],
            }
        }

        fn capture(&mut self, frames: u32) {
            let packet = vec![1.0; frames as usize * ENGINE_CHANNELS];
            push_frames(&mut self.capture, &packet, &self.shared);
        }

        fn render(&mut self, padding: u32) -> &[f32] {
            let mut samples = 0;
            self.cycle
                .render(padding, &self.shared, |block| {
                    samples = block.frames as usize * ENGINE_CHANNELS;
                    let out = &mut self.output[..samples];
                    out.fill(f32::NAN);
                    block.write(Some(out), ENGINE_CHANNELS);
                    Ok::<(), std::convert::Infallible>(())
                })
                .unwrap();
            &self.output[..samples]
        }

        fn buffered(&self) -> u32 {
            self.shared.buffered_frames.load(Ordering::Relaxed)
        }
    }

    #[test]
    fn a_late_capture_packet_does_not_silence_a_two_period_refill() {
        let mut replay = RenderReplay::new(48_000, 480, 1056);
        replay.capture(1200);
        assert_eq!(replay.render(96).len(), 960 * ENGINE_CHANNELS);

        replay.capture(944 - replay.buffered());
        let output = replay.render(96);
        let frames = output.len() / ENGINE_CHANNELS;
        assert!((480..960).contains(&frames));
        assert!(output.iter().all(|&sample| sample > 0.99));
        assert_eq!(
            replay.shared.render_frames.load(Ordering::Relaxed),
            960 + frames as u64
        );
        assert_eq!(
            replay.shared.render_padding_frames.load(Ordering::Relaxed),
            96 + frames as u32
        );
        assert!(replay.buffered() >= 3, "retain interpolation lookahead");
        assert_eq!(replay.shared.underruns.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn an_existing_playback_period_allows_a_short_capture_refill() {
        let mut replay = RenderReplay::new(48_000, 480, 1056);
        replay.capture(1200);
        replay.render(96);

        replay.capture(459 - replay.buffered());
        let output = replay.render(576);
        assert!((450..480).contains(&(output.len() / ENGINE_CHANNELS)));
        assert!(output.iter().all(|&sample| sample > 0.99));

        // Only lookahead remains, so let Windows play the period it has.
        assert!(replay.render(576).is_empty());
        assert_eq!(replay.shared.underruns.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn two_playback_periods_between_callbacks_do_not_force_the_capture_queue_to_trim() {
        // Steam can consume two periods between callbacks, then none at the
        // next callback. Capture still delivers one packet per callback.
        let (rate, period, capacity) = (48_000, 480, 1056);
        let mut replay = RenderReplay::new(rate, period, capacity);
        replay.capture(target_fill(period, period, rate) + capacity);
        let mut padding = (replay.render(0).len() / ENGINE_CHANNELS) as u32;
        assert_eq!(padding, capacity);

        for callback in 0..3000 {
            replay.capture(period);
            let played = match callback % 32 {
                30 => 2 * period,
                31 => 0,
                _ => period,
            };
            assert!(
                padding >= played,
                "endpoint would run dry at callback {callback}"
            );
            padding -= played;
            let output = replay.render(padding);
            assert_eq!(
                output.len(),
                played as usize * ENGINE_CHANNELS,
                "callback {callback}"
            );
            assert!(output.iter().all(|&sample| sample > 0.99));
            padding += (output.len() / ENGINE_CHANNELS) as u32;
        }
        assert_eq!(replay.shared.dropped_frames.load(Ordering::Relaxed), 0);
        assert_eq!(replay.shared.underruns.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn priming_and_recovery_silence_preserve_the_next_audio_fade_in() {
        let mut replay = RenderReplay::new(1_000, 4, 4);
        let silence = [0.0; 8];
        let fade_in = [0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0];

        assert_eq!(replay.render(0), silence);
        assert_eq!(replay.shared.underruns.load(Ordering::Relaxed), 0);
        replay.capture(10);
        assert_eq!(replay.render(0), fade_in);
        assert_eq!(replay.render(0), [1.0; 8]);
        let buffered = replay.buffered();

        // The remaining capture cannot cover four more frames with lookahead.
        assert_eq!(replay.render(0), silence);
        assert_eq!(replay.shared.underruns.load(Ordering::Relaxed), 1);
        assert_eq!(replay.shared.underrun_frames.load(Ordering::Relaxed), 4);
        assert_eq!(replay.shared.render_frames.load(Ordering::Relaxed), 8);
        assert_eq!(replay.buffered(), buffered);

        replay.capture(9 - buffered);
        assert_eq!(replay.render(0), silence, "wait for the full reserve");
        assert_eq!(replay.buffered(), 9);
        replay.capture(1);
        assert_eq!(replay.render(0), fade_in);
        assert_eq!(replay.shared.underruns.load(Ordering::Relaxed), 1);
        assert_eq!(replay.shared.underrun_frames.load(Ordering::Relaxed), 4);
        assert_eq!(replay.shared.render_frames.load(Ordering::Relaxed), 12);
        assert_eq!(
            replay.shared.render_padding_frames.load(Ordering::Relaxed),
            4
        );
    }

    #[test]
    fn a_capture_backlog_is_trimmed_back_to_the_target_and_counted() {
        let mut replay = RenderReplay::new(48_000, 480, 1056);
        replay.capture(4000);
        assert!(replay.render(1056).is_empty());
        assert_eq!(replay.shared.dropped_frames.load(Ordering::Relaxed), 0);
        assert_eq!(replay.render(576).len(), 480 * ENGINE_CHANNELS);
        assert_eq!(replay.shared.dropped_frames.load(Ordering::Relaxed), 2800);
        assert_eq!(replay.buffered(), 720);
        assert_eq!(replay.shared.render_frames.load(Ordering::Relaxed), 480);
        assert_eq!(replay.shared.underruns.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn one_capture_packet_of_wake_order_jitter_does_not_starve_rendering() {
        // The legacy one-period request size isolates capture wake order.
        for (rate, period) in [(48_000, 480), (192_000, 1920)] {
            let mut replay = RenderReplay::new(rate, period, period);
            for block in 0..3000 {
                replay.capture(match block % 100 {
                    90 => 0,
                    91 => period * 2,
                    _ => period,
                });
                let output = replay.render(0);
                assert_eq!(output.len(), period as usize * ENGINE_CHANNELS);
                if block > 2 {
                    assert!(
                        output.iter().all(|&sample| sample > 0.99),
                        "{rate} Hz, block {block}"
                    );
                }
            }
            assert_eq!(replay.shared.underruns.load(Ordering::Relaxed), 0);
            assert_eq!(replay.shared.dropped_frames.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn target_fill_covers_the_slower_endpoint_plus_a_bounded_margin() {
        // Equal 10 ms periods: one request, one packet of reserve and 5 ms margin.
        assert_eq!(target_fill(480, 480, 48_000), 960 + 240);
        // 10 ms capture against a 128-frame render period: margin is half the short period.
        assert_eq!(target_fill(480, 128, 48_000), 960 + 64);
        // Tiny periods still get at least 1 ms of margin.
        assert_eq!(target_fill(64, 64, 48_000), 128 + 48);
    }

    #[test]
    fn frames_that_do_not_fit_the_ring_are_dropped_and_counted() {
        let shared = test_shared();
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(4);

        push_frames(&mut producer, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6], &shared);

        assert_eq!(shared.dropped_frames.load(Ordering::Relaxed), 1);
        let mut kept = [0.0; 4];
        consumer
            .read_chunk(4)
            .unwrap()
            .as_slices()
            .0
            .iter()
            .zip(&mut kept)
            .for_each(|(s, k)| *k = *s);
        assert_eq!(kept, [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn frames_wrap_around_the_ring_intact() {
        let shared = test_shared();
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(6);
        push_frames(&mut producer, &[1.0, 1.0, 2.0, 2.0], &shared);
        consumer.read_chunk(4).unwrap().commit_all();

        push_frames(&mut producer, &[3.0, 3.0, 4.0, 4.0], &shared);

        let chunk = consumer.read_chunk(4).unwrap();
        let (first, second) = chunk.as_slices();
        let all: Vec<f32> = first.iter().chain(second).copied().collect();
        assert_eq!(all, [3.0, 3.0, 4.0, 4.0]);
        assert_eq!(shared.dropped_frames.load(Ordering::Relaxed), 0);
    }

    fn test_shared() -> Shared {
        Shared::new(1.0, false)
    }

    impl RenderReplay {
        /// Renders into an endpoint of `out_channels`, or into no buffer at all.
        fn render_wide(&mut self, padding: u32, out_channels: usize, buffer: bool) -> Vec<f32> {
            let mut output = Vec::new();
            self.cycle
                .render(padding, &self.shared, |block| {
                    if buffer {
                        output = vec![f32::NAN; block.frames as usize * out_channels];
                        block.write(Some(&mut output), out_channels);
                    } else {
                        block.write(None, out_channels);
                    }
                    Ok::<(), std::convert::Infallible>(())
                })
                .unwrap();
            output
        }

        fn counters(&self) -> [u64; 4] {
            [
                self.shared.render_frames.load(Ordering::Relaxed),
                self.shared.underruns.load(Ordering::Relaxed),
                u64::from(self.buffered()),
                u64::from(self.shared.render_padding_frames.load(Ordering::Relaxed)),
            ]
        }
    }

    const FADE_IN: [f32; 8] = [0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0];

    #[test]
    fn a_missing_endpoint_buffer_makes_the_next_audio_fade_in() {
        let mut replay = RenderReplay::new(1_000, 4, 4);
        replay.capture(24);
        assert_eq!(replay.render(0), FADE_IN);
        assert_eq!(replay.render(0), [1.0; 8]);

        assert!(replay.render_wide(0, ENGINE_CHANNELS, false).is_empty());
        assert_eq!(replay.render(0), FADE_IN);
    }

    #[test]
    fn output_follows_the_gain_and_mute() {
        let mut replay = RenderReplay::new(1_000, 4, 4);
        replay
            .shared
            .gain_bits
            .store(2.0f32.to_bits(), Ordering::Relaxed);
        replay.capture(24);
        assert_eq!(replay.render(0), FADE_IN.map(|sample| sample * 2.0));
        assert_eq!(replay.render(0), [2.0; 8]);

        replay.shared.muted.store(true, Ordering::Relaxed);
        assert_eq!(replay.render(0), [1.5, 1.5, 1.0, 1.0, 0.5, 0.5, 0.0, 0.0]);
        assert_eq!(replay.render(0), [0.0; 8]);
    }

    #[test]
    fn a_wider_endpoint_gets_stereo_in_its_first_two_channels() {
        let mut replay = RenderReplay::new(1_000, 4, 4);
        replay.capture(24);
        replay.render(0);

        let output = replay.render_wide(0, 6, true);
        assert_eq!(output.len(), 4 * 6);
        for frame in output.as_chunks::<6>().0 {
            assert_eq!(*frame, [1.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn a_failed_submit_leaves_the_counters_alone() {
        let mut replay = RenderReplay::new(1_000, 4, 4);
        replay.capture(24);
        replay.render(0);
        let before = replay.counters();

        let result = replay
            .cycle
            .render(0, &replay.shared, |_| Err("device lost"));

        assert_eq!(result, Err("device lost"));
        assert_eq!(replay.counters(), before);
    }

    #[test]
    fn a_traced_stream_reports_each_refill() {
        let (mut capture, samples) = RingBuffer::new(64 * ENGINE_CHANNELS);
        let (trace, mut traced) = RingBuffer::new(4);
        let shared = test_shared();
        let start = RenderStart {
            samples,
            target_fill: target_fill(4, 4, 1_000),
            trace: Some(trace),
        };
        let mut cycle = RenderCycle::new(start, 4, 4, 1_000);
        let mut render = || {
            cycle
                .render(0, &shared, |block| {
                    let mut out = [0.0; 8];
                    block.write(Some(&mut out), ENGINE_CHANNELS);
                    Ok::<(), std::convert::Infallible>(())
                })
                .unwrap();
        };

        render();
        push_frames(&mut capture, &[1.0; 24 * ENGINE_CHANNELS], &shared);
        render();

        let waiting = traced.pop().unwrap();
        assert_eq!(
            (
                waiting.buffered,
                waiting.padding,
                waiting.want,
                waiting.played,
                waiting.primed
            ),
            (0, 0, 4, 0, false)
        );
        let playing = traced.pop().unwrap();
        assert_eq!(
            (
                playing.buffered,
                playing.want,
                playing.played,
                playing.primed
            ),
            (24, 4, 4, true)
        );
        assert!(playing.needed >= 4);
        assert!(traced.pop().is_err());
    }
}
