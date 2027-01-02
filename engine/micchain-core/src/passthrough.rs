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
//! The capture and render endpoints may run on different hardware clocks. A
//! windowed-sinc resampler follows the drift. [`crate::pacing`] steers it from
//! the delay both devices' timestamps show, which it keeps as low as the
//! devices have proven they can sustain. Skipped backlogs and underruns are
//! counted.
//!
//! A virtual cable's own clock says little about when audio reaches its
//! recording side, so the delay shown for one is estimated or measured
//! instead (see [`crate::cable`]); the pacing still runs on the clock, whose
//! error is a constant it cancels.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED,
    AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, EDataFlow, IAudioCaptureClient, IAudioClient,
    IAudioClient3, IAudioClock, IAudioRenderClient, IAudioSessionControl, IAudioSessionControl2,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0, eCapture, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AVRT_PRIORITY_CRITICAL, AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
    AvSetMmThreadPriority, CreateEventW, SetEvent, WaitForMultipleObjects,
};
use windows::core::{HSTRING, Interface, w};

use crate::analysis::{AnalysisFrame, Analyzer};
use crate::asio;
use crate::cable::{self, CableDelay};
use crate::cable_meter::{self, MeterFeed, MeterReader};
use crate::chain::{ChainConfig, ChainProcessor, ChainUpdate, MAX_EFFECTS, MonitorTap, Retired};
use crate::com::{CoTaskMem, ComApartment, describe, endpoint_id, friendly_name};
use crate::devices::read_mix_format;
use crate::dsp::{
    ENGINE_CHANNELS, InputChannels, OutputLimiter, from_stereo, planar_to_stereo, to_stereo,
};
use crate::goxlr;
use crate::mix::{MixOut, Seat};
use crate::pacing::Pacing;
use crate::pcm::SampleFormat;
use crate::resample::{DriftResampler, TAPS};

mod cable_output;
mod direct;
pub mod trials;

pub(crate) use cable_output::device_format;
use trials::Verdict;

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
    /// Capture endpoint ID, or `None` for the default recording device. With
    /// `loopback`, a playback endpoint instead.
    pub capture_device: Option<String>,
    /// Capture what Windows plays to `capture_device`, a playback endpoint,
    /// rather than record from a microphone. Such a path never uses ASIO or
    /// exclusive capture and does not mix in the soundboard or other apps:
    /// it is a listening path, such as headphones with their own effects.
    pub loopback: bool,
    /// Render endpoint ID, or `None` for the default playback device.
    pub render_device: Option<String>,
    /// Which capture channels the path takes, before the effects. Can be
    /// changed while running with [`Passthrough::set_input_channels`].
    pub input_channels: InputChannels,
    /// Ask for the smallest shared-mode period each driver offers.
    pub low_latency: bool,
    /// Take the input device for yap alone, at its smallest period. Other apps
    /// cannot use it meanwhile. Falls back to shared mode when not possible.
    pub exclusive_capture: bool,
    /// The same for the main output. The monitor always stays shared, so other
    /// apps can still be heard on it.
    pub exclusive_render: bool,
    /// Take the input through its device's ASIO driver when it has one: the
    /// lowest delay the interface offers. Other apps keep using the device
    /// through Windows meanwhile. Falls back to WASAPI when the driver is
    /// busy (for example in a DAW) or cannot run at the device's rate.
    pub asio: bool,
    /// The ASIO driver to take the input through, by its registered name, or
    /// `None` for the input device's own driver when it has one. A generic
    /// driver such as ASIO4ALL, FlexASIO or FL Studio ASIO serves onboard
    /// audio and USB microphones, which have no driver of their own.
    pub asio_driver: Option<String>,
    /// Use ASIO even when its buffer is no shorter than Windows' period, which
    /// adds delay in exchange for the driver's own timing. Off, such a driver
    /// is not used and `StreamInfo::asio_fallback` says why.
    pub asio_long_buffer: bool,
    /// Which of the ASIO driver's buffer sizes the input asks for. Any but
    /// `Balanced` (the size the interface's own panel is set to) may change
    /// that setting for every program on some interfaces; see [`asio_buffer`].
    pub asio_buffer: asio::BufferChoice,
    /// Audio kept in reserve beyond the worst case seen, in milliseconds.
    /// `None` uses the default; only diagnostics set it.
    pub margin_ms: Option<f32>,
    /// The playback endpoint ID of headphones the monitor should reach
    /// through the input's own ASIO driver, past Windows. The driver's outputs
    /// are opened with the input, and stay silent until
    /// [`Passthrough::attach_direct_monitor`]. When that isn't possible the
    /// input runs without them; see [`StreamInfo::direct`].
    pub direct_monitor: Option<String>,
    /// How the delay is worked out when the main output is a virtual cable.
    pub cable_delay: CableDelay,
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
    /// `true` when yap has the endpoint to itself, without the Windows mixer.
    pub exclusive: bool,
    /// The ASIO driver the stream runs on, or `None` for WASAPI.
    pub asio_driver: Option<String>,
    /// Why the ASIO driver of this device was not used, when it has one.
    pub asio_fallback: Option<String>,
    /// The ASIO driver that was tried and not used, so its control panel can
    /// be offered next to `asio_fallback`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asio_tried: Option<String>,
    /// The ASIO driver's buffer sizes and the one asked for, whenever the
    /// driver was opened: while the input runs on it, and when it was then
    /// declined (for example because the chosen size was too long).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asio_buffer: Option<asio::BufferState>,
    /// Why exclusive mode was asked for but not used; the stream is shared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclusive_fallback: Option<String>,
    /// The headphones this ASIO input can play to directly, when
    /// [`PassthroughConfig::direct_monitor`] asked for them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct: Option<DirectOutput>,
    /// Why it can't, when they were asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_refused: Option<String>,
    /// For a virtual cable's playback side, the endpoint ID of its recording
    /// side, which other apps use as a microphone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cable_recording: Option<String>,
}

/// Headphones on the outputs of the input's own ASIO driver.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectOutput {
    pub device_id: String,
    pub device_name: String,
    /// From the microphone to the headphones, as the driver reports it for
    /// the buffers in use: both of them and its converters.
    pub latency_ms: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PassthroughInfo {
    pub capture: StreamInfo,
    pub render: StreamInfo,
    /// Sample rate of the path between the two endpoints (the capture rate).
    pub sample_rate: u32,
    /// Frames the path collects before playback starts. The running path then
    /// settles at the lowest delay the devices sustain.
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
    /// Frames in the output's Windows buffer, not yet played.
    pub render_padding_frames: u32,
    /// Peak input level since the previous snapshot, linear, before gain.
    pub input_peak: f32,
    /// Peak output level since the previous snapshot, linear, after gain.
    pub output_peak: f32,
    /// Time from a sample reaching Windows at the input to it being played by
    /// the output, in milliseconds, measured with both devices' timestamps. It
    /// leaves out plugin latency, the converters and what a receiving app adds.
    /// Until there are timestamps, an estimate from the buffer sizes.
    pub latency_ms: f32,
    /// Whether `latency_ms` is a measurement.
    pub latency_measured: bool,
    /// The part of `latency_ms` before audio reaches the chain's output: a
    /// capture packet filling up, the driver, the wake-up and the effects.
    pub input_ms: f32,
    /// The part of `latency_ms` after the Windows buffer: the output's mixer,
    /// driver and hardware. yap cannot shorten it in this mode. On a virtual
    /// cable, the time to its recording side.
    pub output_ms: f32,
    /// On a virtual cable, whether `latency_ms` comes from recording the
    /// cable's other side rather than from an estimate.
    pub cable_measured: bool,
    /// Moments yap played sound and found it on the cable's recording side,
    /// while the cable meter ran (see [`Passthrough::check_cable`]).
    pub cable_heard: u64,
    /// Moments yap played sound that did not arrive there.
    pub cable_missed: u64,
    pub chain_updates: u64,
}

/// Where [`PassthroughStats::latency_ms`] comes from, split into parts that
/// add up to it. Read without resetting anything, so any client may ask.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathDelay {
    /// The same figure as [`PassthroughStats::latency_ms`].
    pub path_ms: f32,
    /// Whether `path_ms` is a measurement rather than a buffer estimate.
    pub measured: bool,
    /// Input buffer: a capture packet filling up, the driver and the wake-up.
    pub input_ms: f32,
    /// Pacing margin: audio kept beyond the worst case the pacing has seen.
    pub margin_ms: f32,
    /// Output buffer: what waits in yap's queue and the output's Windows
    /// buffer, apart from the margin.
    pub output_buffer_ms: f32,
    /// After the Windows buffer: the output device's mixer, driver and
    /// hardware, or on a virtual cable, the time to its recording side.
    pub output_ms: f32,
    /// The output is a virtual cable, so `output_ms` is the cable's share.
    pub cable: bool,
    /// On a cable, `output_ms` was corrected by recording its other side;
    /// otherwise it is an estimate of one cable period.
    pub cable_measured: bool,
}

impl PathDelay {
    /// Splits a path delay into parts that add up to `path_ms`. Measured
    /// parts are taken as they are, the margin as far as the rest leaves room
    /// for it, and the output buffer is what remains. Before the delay is
    /// measured, `path_ms` is the buffer estimate: one capture packet
    /// (`packet_ms`) plus what is queued, and the pacing has added no margin.
    pub fn split(path_ms: f32, measured: bool, parts: DelayParts) -> Self {
        let path_ms = path_ms.max(0.0);
        let (input, output, margin) = if measured {
            (parts.input_ms, parts.output_ms, parts.margin_ms)
        } else {
            (parts.packet_ms, 0.0, 0.0)
        };
        let input_ms = input.clamp(0.0, path_ms);
        let output_ms = output.clamp(0.0, path_ms - input_ms);
        let margin_ms = margin.clamp(0.0, path_ms - input_ms - output_ms);
        Self {
            path_ms,
            measured,
            input_ms,
            margin_ms,
            output_buffer_ms: (path_ms - input_ms - output_ms - margin_ms).max(0.0),
            output_ms,
            cable: parts.cable,
            cable_measured: parts.cable && parts.cable_measured,
        }
    }
}

/// The parts of a path's delay the stream threads measured, for
/// [`PathDelay::split`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DelayParts {
    pub input_ms: f32,
    pub output_ms: f32,
    pub margin_ms: f32,
    /// One capture packet, for the estimate before anything is measured.
    pub packet_ms: f32,
    pub cable: bool,
    pub cable_measured: bool,
}

/// What a check of the cable's recording side has found so far. Counts only
/// grow while audio runs, so a client compares two answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CableHearing {
    /// The meter is listening to the recording side now.
    pub checking: bool,
    pub heard: u64,
    pub missed: u64,
    /// Delay to the recording side the last time yap's sound was found there.
    pub delay_ms: Option<f32>,
    /// The endpoint ID other apps record from.
    pub recording: String,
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
    /// Measured like [`PassthroughStats::latency_ms`]; 0 until it is known.
    pub latency_ms: f32,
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
    pub fn new(message: impl Into<String>) -> Self {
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
    /// Asks the ASIO capture thread to open its driver's control panel.
    asio_panel: AtomicBool,
    failed: AtomicBool,
    gain_bits: AtomicU32,
    muted: AtomicBool,
    /// The main output, whose mute silences this one too; see [`MuteSwitch`].
    main: Option<Arc<Shared>>,
    /// The capture side's [`InputChannels`], as [`InputChannels::to_bits`].
    input_channels: AtomicU32,
    /// Where the monitor taps the chain, as [`MonitorTap::to_bits`].
    monitor_tap: AtomicU32,

    capture_frames: AtomicU64,
    render_frames: AtomicU64,
    capture_glitches: AtomicU64,
    dropped_frames: AtomicU64,
    underruns: AtomicU64,
    underrun_frames: AtomicU64,
    buffered_frames: AtomicU32,
    render_padding_frames: AtomicU32,
    chain_updates: AtomicU64,
    /// Measured delay in milliseconds as `f32` bits; 0 while unknown.
    delay_bits: AtomicU32,
    input_delay_bits: AtomicU32,
    output_delay_bits: AtomicU32,
    /// The latest delay to a cable's recording side, in milliseconds as `f32`
    /// bits, taken by the render thread; 0 while there is no new one.
    cable_reading_bits: AtomicU32,
    cable_measured: AtomicBool,
    cable_heard: AtomicU64,
    cable_missed: AtomicU64,
    /// The delay the last time yap's sound was found on a cable's recording
    /// side, in milliseconds as `f32` bits; 0 while never.
    cable_heard_bits: AtomicU32,
    /// Peaks are non-negative floats stored as bits, so integer `fetch_max`
    /// orders them correctly.
    input_peak_bits: AtomicU32,
    output_peak_bits: AtomicU32,
}

impl Shared {
    fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
            || self
                .main
                .as_ref()
                .is_some_and(|main| main.muted.load(Ordering::Relaxed))
    }

    fn new(gain: f32, muted: bool) -> Self {
        Self {
            stop: AtomicBool::new(false),
            asio_panel: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            gain_bits: AtomicU32::new(gain.to_bits()),
            muted: AtomicBool::new(muted),
            main: None,
            input_channels: AtomicU32::new(InputChannels::Stereo.to_bits()),
            monitor_tap: AtomicU32::new(MonitorTap::FullChain.to_bits()),
            capture_frames: AtomicU64::new(0),
            render_frames: AtomicU64::new(0),
            capture_glitches: AtomicU64::new(0),
            dropped_frames: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            underrun_frames: AtomicU64::new(0),
            buffered_frames: AtomicU32::new(0),
            render_padding_frames: AtomicU32::new(0),
            chain_updates: AtomicU64::new(0),
            delay_bits: AtomicU32::new(0),
            input_delay_bits: AtomicU32::new(0),
            output_delay_bits: AtomicU32::new(0),
            cable_reading_bits: AtomicU32::new(0),
            cable_measured: AtomicBool::new(false),
            cable_heard: AtomicU64::new(0),
            cable_missed: AtomicU64::new(0),
            cable_heard_bits: AtomicU32::new(0),
            input_peak_bits: AtomicU32::new(0),
            output_peak_bits: AtomicU32::new(0),
        }
    }

    /// Read by the capture side once per buffer; the switch is a word store.
    fn input_channels(&self) -> InputChannels {
        InputChannels::from_bits(self.input_channels.load(Ordering::Relaxed))
    }

    /// Where the monitor hears the chain from. Read once per buffer.
    fn monitor_tap(&self) -> MonitorTap {
        MonitorTap::from_bits(self.monitor_tap.load(Ordering::Relaxed))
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
    way: Way,
    shared: Arc<Shared>,
}

/// How a monitor's sound gets to its device.
enum Way {
    /// To a render thread of its own, through a ring.
    Feed(Feed),
    /// Out in the ASIO buffer being filled now.
    Direct(direct::DirectOut),
}

impl Tap {
    fn push(&mut self, stereo: &[f32], time: Option<(u64, u64)>) {
        match &mut self.way {
            Way::Feed(feed) => feed.push(stereo, time, &self.shared),
            Way::Direct(out) => out.push(stereo),
        }
    }
}

enum TapCommand {
    /// Boxed on the control side so the audio thread never allocates.
    Attach(Box<Tap>),
    Detach,
    /// An output of one of the user's mixes, replacing one with its ID.
    AttachMix(Box<MixTap>),
    DetachMix(u64),
}

/// Outputs of the user's mixes at once, across every mix.
pub const MAX_MIX_OUTPUTS: usize = 8;

/// An output of one of the user's mixes (see [`crate::mix::MAX_MIXES`]): it
/// plays the mix in `slot`. Owned by the capture thread while attached.
struct MixTap {
    id: u64,
    slot: usize,
    feed: Feed,
    shared: Arc<Shared>,
}

/// The capture thread's outputs besides the main one.
struct Taps {
    monitor: Option<Box<Tap>>,
    /// Allocated for [`MAX_MIX_OUTPUTS`] before the stream starts. Boxed so
    /// outputs move in and out without the audio thread allocating or freeing.
    #[allow(clippy::vec_box)]
    mixes: Vec<Box<MixTap>>,
}

impl Taps {
    fn new() -> Self {
        Self {
            monitor: None,
            mixes: Vec::with_capacity(MAX_MIX_OUTPUTS),
        }
    }

    /// Takes the control side's changes. What is replaced or removed goes
    /// back through the chain's ring, to be freed on the control side.
    fn take(&mut self, commands: &mut Consumer<TapCommand>, processor: &mut ChainProcessor) {
        while let Ok(command) = commands.pop() {
            let old: Option<Box<dyn Send>> = match command {
                TapCommand::Attach(mut new) => {
                    if let (Way::Direct(new), Some(Way::Direct(old))) =
                        (&mut new.way, self.monitor.as_ref().map(|tap| &tap.way))
                    {
                        new.go_on_from(old);
                    }
                    self.monitor.replace(new).map(|old| old as _)
                }
                TapCommand::Detach => match self.monitor.as_mut().map(|tap| &mut tap.way) {
                    // It fades out first; see `play_direct`.
                    Some(Way::Direct(out)) => {
                        out.leave();
                        None
                    }
                    _ => self.monitor.take().map(|old| old as _),
                },
                TapCommand::AttachMix(new) => {
                    if let Some(index) = self.mixes.iter().position(|tap| tap.id == new.id) {
                        Some(std::mem::replace(&mut self.mixes[index], new) as _)
                    } else if self.mixes.len() < MAX_MIX_OUTPUTS {
                        self.mixes.push(new);
                        None
                    } else {
                        Some(new as _)
                    }
                }
                TapCommand::DetachMix(id) => self
                    .mixes
                    .iter()
                    .position(|tap| tap.id == id)
                    .map(|index| self.mixes.swap_remove(index) as _),
            };
            if let Some(old) = old {
                processor.retire(Retired::Other(old));
            }
        }
    }

    /// Plays a direct monitor in the driver's outputs, which are silent
    /// without one. Called once everything of this block was pushed.
    fn play_direct(&mut self, outputs: &mut [&mut [f32]], processor: &mut ChainProcessor) {
        let Some(tap) = &mut self.monitor else { return };
        let Way::Direct(out) = &mut tap.way else {
            return;
        };
        out.play(outputs, &tap.shared);
        if out.left()
            && let Some(old) = self.monitor.take()
        {
            processor.retire(Retired::Other(old));
        }
    }

    /// The user's mixes some output plays, a bit per slot.
    fn wanted(&self) -> u32 {
        self.mixes
            .iter()
            .fold(0, |wanted, tap| wanted | 1 << tap.slot)
    }

    /// Hands a piece of the user's mix in `slot` to each output that plays it.
    fn push_mix(&mut self, slot: usize, piece: &[f32], time: Option<(u64, u64)>) {
        for tap in self.mixes.iter_mut().filter(|tap| tap.slot == slot) {
            tap.feed.push(piece, time, &tap.shared);
        }
    }
}

/// An attached monitor output, or an output of one of the user's mixes.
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

/// An attached output of one of the user's mixes.
struct MixOutput {
    id: u64,
    slot: usize,
    /// Its mix is muted, apart from yap's own mute.
    muted: bool,
    stream: Monitor,
}

/// Gives an output of one of the user's mixes the main output's gain and
/// mute. Muting yap (or letting go of push to talk) has to silence every
/// output an app may use as a microphone, not only the main one.
fn follow_main(output: &Shared, main: &Shared, muted: bool) {
    output
        .gain_bits
        .store(main.gain_bits.load(Ordering::Relaxed), Ordering::Relaxed);
    output.muted.store(
        muted || main.muted.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
}

/// Mutes a running path from any thread, without its owner, which may be busy
/// loading a plugin. The outputs of the user's mixes fall silent with it.
#[derive(Clone)]
pub struct MuteSwitch(Arc<Shared>);

impl MuteSwitch {
    pub fn set(&self, muted: bool) {
        self.0.muted.store(muted, Ordering::Relaxed);
    }
}

/// Opens further outputs for a running path. Windows can take seconds over
/// that, so it can be done on another thread than the one with the path.
#[derive(Clone)]
pub struct OutputOpener {
    low_latency: bool,
    margin_ms: Option<f32>,
    capture: StreamInfo,
    main: Arc<Shared>,
}

/// An output that is open but not fed yet. Dropping it closes it, which waits
/// for its thread.
pub struct OpenedOutput {
    monitor: Monitor,
    feed: Feed,
}

/// Closes an output without waiting for it: a driver can take its time.
fn close_output(monitor: Monitor) {
    monitor.shared.stop.store(true, Ordering::Relaxed);
    let _ = thread::Builder::new()
        .name("micchain-close".to_owned())
        .spawn(move || drop(monitor));
}

/// How an output of one of the user's mixes is doing.
#[derive(Debug, Clone)]
pub struct MixOutputInfo {
    pub id: u64,
    pub slot: usize,
    pub stream: StreamInfo,
    /// It stopped working; detach it and attach it again to retry.
    pub failed: bool,
    /// Measured delay from capture to this output, in ms; 0 while unknown.
    pub latency_ms: f32,
    pub underruns: u64,
    pub dropped_frames: u64,
}

/// A running capture-to-render path. One capture stream feeds one effect chain;
/// its output goes to the main render endpoint and, optionally, a monitor
/// endpoint. Dropping it stops every stream.
pub struct Passthrough {
    shared: Arc<Shared>,
    info: PassthroughInfo,
    low_latency: bool,
    margin_ms: Option<f32>,
    threads: Vec<JoinHandle<()>>,
    chain_updates: Producer<ChainUpdate>,
    retired: Consumer<Retired>,
    taps: Producer<TapCommand>,
    monitor: Option<Monitor>,
    /// Outputs of the user's mixes, by ID.
    mix_outputs: Vec<MixOutput>,
    /// For a cable output: how its recording side is listened to.
    cable_meter: Option<CableMeter>,
    analyzer: Analyzer,
}

/// The cable meter of a cable output. With `CableDelay::Measure` it runs all
/// the time; otherwise only while a client checks the cable, so an output
/// that is not being checked costs nothing beyond a copy per block.
enum CableMeter {
    Always {
        recording: String,
    },
    OnDemand {
        recording: String,
        rate: f64,
        /// Present while no check runs.
        reader: Option<MeterReader>,
        running: Option<(
            JoinHandle<MeterReader>,
            Arc<std::sync::Mutex<std::time::Instant>>,
        )>,
    },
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
        Self::start_internal(config, false, on_failure, None, move |rate| {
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
        Self::start_with_cable_preference(config, false, on_failure, initial)
    }

    /// Like [`Self::start_with`], with an optional exclusive trial for a dedicated
    /// virtual mic output. Pass false for Custom so its shared setting wins.
    /// Check `info().render.exclusive` for the actual mode after negotiation.
    pub fn start_with_cable_preference(
        config: PassthroughConfig,
        prefer_exclusive_cable: bool,
        on_failure: impl Fn(AudioError) + Send + Sync + 'static,
        initial: impl FnOnce(u32) -> Result<ChainUpdate, String>,
    ) -> Result<Self, AudioError> {
        Self::start_internal(config, prefer_exclusive_cable, on_failure, None, initial)
    }

    /// Diagnostic-only variant. The caller drains the bounded queue away from
    /// the audio thread; if it falls behind, trace samples are discarded.
    pub fn start_traced(
        config: PassthroughConfig,
        on_failure: impl Fn(AudioError) + Send + Sync + 'static,
    ) -> Result<(Self, Consumer<RenderTrace>), AudioError> {
        let (producer, consumer) = RingBuffer::new(1024);
        let chain = config.chain.clone();
        Self::start_internal(config, false, on_failure, Some(producer), move |rate| {
            chain.prepare(rate).map(Into::into)
        })
        .map(|path| (path, consumer))
    }

    fn start_internal(
        config: PassthroughConfig,
        prefer_exclusive_cable: bool,
        on_failure: impl Fn(AudioError) + Send + Sync + 'static,
        trace: Option<Producer<RenderTrace>>,
        initial: impl FnOnce(u32) -> Result<ChainUpdate, String>,
    ) -> Result<Self, AudioError> {
        config.chain.validate().map_err(AudioError::new)?;
        if config.loopback
            && (config.capture_device.is_none()
                || config.render_device.is_none()
                || config
                    .capture_device
                    .as_deref()
                    .zip(config.render_device.as_deref())
                    .is_some_and(|(source, output)| source.eq_ignore_ascii_case(output)))
        {
            return Err(AudioError::new(
                "Loopback requires two different playback devices",
            ));
        }
        let shared = Arc::new(Shared::new(config.gain, config.muted));
        shared
            .input_channels
            .store(config.input_channels.to_bits(), Ordering::Relaxed);
        let on_failure: Arc<dyn Fn(AudioError) + Send + Sync> = Arc::new(on_failure);

        // Capture opens first: its sample rate is the rate of the whole path.
        let (capture_ready_tx, capture_ready_rx) = mpsc::channel();
        let (capture_go_tx, capture_go_rx) = mpsc::channel::<CaptureStart>();
        let capture_thread = {
            let shared = Arc::clone(&shared);
            let on_failure = Arc::clone(&on_failure);
            let device = config.capture_device.clone();
            let channels = config.input_channels;
            let mode = OpenMode {
                low_latency: config.low_latency,
                exclusive: config.exclusive_capture && !config.loopback,
                prefer_exclusive_cable: false,
                asio: config.asio && !config.loopback,
                loopback: config.loopback,
            };
            let asio = AsioChoice {
                driver: config.asio_driver.clone(),
                long_buffer: config.asio_long_buffer,
                buffer: config.asio_buffer,
                direct: config.direct_monitor.clone(),
            };
            spawn_stream_thread("micchain-capture", move || {
                capture_thread(
                    device,
                    channels,
                    mode,
                    asio,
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
            let path_rate = capture.sample_rate;
            let mode = render_open_mode(&config, prefer_exclusive_cable);
            spawn_stream_thread("micchain-render", move || {
                render_thread(
                    device,
                    path_rate,
                    mode,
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

        let plan = BufferPlan::new(&capture, &render, config.margin_ms);
        let (feed_writer, feed_reader) = match feed(capture.sample_rate) {
            Ok(feed) => feed,
            Err(error) => {
                drop(capture_go_tx);
                drop(render_go_tx);
                let _ = capture_thread.join();
                let _ = render_thread.join();
                return Err(error);
            }
        };
        let mut threads = vec![capture_thread, render_thread];
        let mut cable_meter_state = None;
        let cable = render.cable_recording.clone().map(|recording| {
            let measure = config.cable_delay == CableDelay::Measure;
            let (meter, mut reader) = cable_meter::meter_feed(render.sample_rate);
            let rate = f64::from(render.sample_rate);
            if !measure {
                cable_meter_state = Some(CableMeter::OnDemand {
                    recording,
                    rate,
                    reader: Some(reader),
                    running: None,
                });
                return CableRender { meter: Some(meter) };
            }
            let shared = Arc::clone(&shared);
            let name = recording.clone();
            // Without the meter the estimate stands, so a failure here is not fatal.
            let spawned = thread::Builder::new()
                .name("micchain-cable-meter".to_owned())
                .spawn(move || {
                    cable_meter::run(
                        &name,
                        rate,
                        &mut reader,
                        || shared.stop.load(Ordering::Relaxed),
                        |ms| {
                            shared
                                .cable_reading_bits
                                .store(ms.to_bits(), Ordering::Relaxed);
                        },
                        |found| judged(&shared, found),
                    );
                })
                .ok();
            CableRender {
                meter: spawned.map(|thread| {
                    threads.push(thread);
                    cable_meter_state = Some(CableMeter::Always { recording });
                    meter
                }),
            }
        });
        let (chain_updates, chain_receiver) = RingBuffer::new(4);
        let (retired_tx, retired) = RingBuffer::new(4 * MAX_EFFECTS + 8);
        let (taps, tap_receiver) = RingBuffer::new(4);
        let (analysis_tap, analyzer) = crate::analysis::analysis(capture.sample_rate);
        let mut processor = ChainProcessor::new(first.chain.clone(), capture.sample_rate)
            .with_retired(retired_tx)
            .with_analysis(analysis_tap)
            .with_scope(if config.loopback {
                crate::eq_scope::HEADPHONES
            } else {
                crate::eq_scope::MIC
            });
        processor.apply(first);

        // Hand each thread its end of the ring to start it.
        let started = render_go_tx
            .send(RenderStart {
                feed: feed_reader,
                plan,
                trace,
                cable,
            })
            .is_ok()
            && capture_go_tx
                .send(CaptureStart {
                    feed: feed_writer,
                    processor,
                    updates: chain_receiver,
                    taps: tap_receiver,
                })
                .is_ok();
        if !started {
            shared.stop.store(true, Ordering::Relaxed);
            for thread in threads {
                let _ = thread.join();
            }
            return Err(AudioError::new("a stream thread exited before starting"));
        }

        Ok(Self {
            shared,
            info: PassthroughInfo {
                sample_rate: capture.sample_rate,
                target_buffer_frames: plan.start_fill,
                capture,
                render,
            },
            low_latency: config.low_latency,
            margin_ms: config.margin_ms,
            threads,
            chain_updates,
            retired,
            taps,
            monitor: None,
            mix_outputs: Vec::new(),
            cable_meter: cable_meter_state,
            analyzer,
        })
    }

    /// Spectra and stage meters since the last call, for the effect editors.
    pub fn analyze(&mut self) -> &AnalysisFrame {
        self.analyzer.update()
    }

    /// Works out those spectra, and keeps a dry sample when asked.
    pub fn analyzer(&mut self) -> &mut Analyzer {
        &mut self.analyzer
    }

    /// Listens to the recording side of the cable this path plays into, as
    /// Discord or OBS would, for `duration` from now (a further call extends
    /// it), and says whether yap's sound arrives there. Needs sound: while
    /// yap is muted or silent nothing is judged. `Err` when the output is not
    /// a virtual cable.
    pub fn check_cable(&mut self, duration: std::time::Duration) -> Result<CableHearing, String> {
        let shared = Arc::clone(&self.shared);
        let Some(meter) = &mut self.cable_meter else {
            return Err("yap's output is not a virtual cable".to_owned());
        };
        let (recording, checking) = match meter {
            CableMeter::Always { recording } => (recording.clone(), true),
            CableMeter::OnDemand {
                recording,
                rate,
                reader,
                running,
            } => {
                if running
                    .as_ref()
                    .is_some_and(|(thread, _)| thread.is_finished())
                    && let Some((thread, _)) = running.take()
                {
                    *reader = thread.join().ok();
                }
                let until = std::time::Instant::now() + duration;
                if let Some((_, deadline)) = running {
                    *deadline.lock().unwrap() = until;
                } else if let Some(mut taken) = reader.take() {
                    let deadline = Arc::new(std::sync::Mutex::new(until));
                    let (name, rate, shared, ends) = (
                        recording.clone(),
                        *rate,
                        Arc::clone(&shared),
                        Arc::clone(&deadline),
                    );
                    let thread = thread::Builder::new()
                        .name("micchain-cable-check".to_owned())
                        .spawn(move || {
                            cable_meter::run(
                                &name,
                                rate,
                                &mut taken,
                                || {
                                    shared.stop.load(Ordering::Relaxed)
                                        || std::time::Instant::now() >= *ends.lock().unwrap()
                                },
                                // The estimate stays the delay shown; this is a check only.
                                |_| {},
                                |found| judged(&shared, found),
                            );
                            taken
                        })
                        .map_err(|error| format!("could not start the cable check: {error}"))?;
                    *running = Some((thread, deadline));
                }
                (recording.clone(), running.is_some())
            }
        };
        let heard = f32::from_bits(shared.cable_heard_bits.load(Ordering::Relaxed));
        Ok(CableHearing {
            checking,
            heard: shared.cable_heard.load(Ordering::Relaxed),
            missed: shared.cable_missed.load(Ordering::Relaxed),
            delay_ms: (heard > 0.0).then_some(heard),
            recording,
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

    /// Opens the control panel of the ASIO driver the input runs on, from the
    /// thread that owns it. `false` when the input is not on ASIO.
    pub fn open_asio_panel(&self) -> bool {
        if self.info.capture.asio_driver.is_none() || self.has_failed() {
            return false;
        }
        self.shared.asio_panel.store(true, Ordering::Relaxed);
        true
    }

    /// Sets the output gain (linear), for the outputs of the user's mixes
    /// too. Takes effect within one render period, ramped to avoid clicks.
    pub fn set_gain(&self, gain: f32) {
        self.shared
            .gain_bits
            .store(gain.max(0.0).to_bits(), Ordering::Relaxed);
        self.mixes_follow_main();
    }

    /// Mutes the main output and every output of the user's mixes. Unmuting
    /// leaves a mix silent that is muted itself.
    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
        self.mixes_follow_main();
    }

    fn mixes_follow_main(&self) {
        for output in &self.mix_outputs {
            follow_main(&output.stream.shared, &self.shared, output.muted);
        }
    }

    /// Changes which capture channels the path takes, from the next capture
    /// buffer, without reopening anything. A channel the input stream does
    /// not have falls back to its first; see [`InputChannels`].
    pub fn set_input_channels(&self, channels: InputChannels) {
        self.shared
            .input_channels
            .store(channels.to_bits(), Ordering::Relaxed);
    }

    /// Changes where the monitor hears the chain from, from the next capture
    /// buffer. The main output always hears the whole chain.
    pub fn set_monitor_tap(&self, tap: MonitorTap) {
        self.shared
            .monitor_tap
            .store(tap.to_bits(), Ordering::Relaxed);
    }

    /// `true` once a stream has died; the path will not recover by itself.
    pub fn has_failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }

    /// Opens `device` (or the default playback device) as a monitor output fed
    /// by the same processed signal. Replaces any monitor already attached.
    /// A monitor failure never affects the main output.
    pub fn attach_monitor(&mut self, device: Option<&str>, gain: f32) -> Result<(), AudioError> {
        let opened = self.output_opener().monitor(device, gain)?;
        self.install_monitor(opened)
    }

    /// Opens outputs for this path, on any thread.
    pub fn output_opener(&self) -> OutputOpener {
        OutputOpener {
            low_latency: self.low_latency,
            margin_ms: self.margin_ms,
            capture: self.info.capture.clone(),
            main: Arc::clone(&self.shared),
        }
    }

    /// A switch that mutes this path from any thread.
    pub fn mute_switch(&self) -> MuteSwitch {
        MuteSwitch(Arc::clone(&self.shared))
    }

    /// Plays the processed signal to `opened`, in place of any monitor.
    pub fn install_monitor(&mut self, opened: OpenedOutput) -> Result<(), AudioError> {
        self.detach_monitor();
        let OpenedOutput { monitor, feed } = opened;
        let shared = Arc::clone(&monitor.shared);
        if self
            .taps
            .push(TapCommand::Attach(Box::new(Tap {
                way: Way::Feed(feed),
                shared,
            })))
            .is_err()
        {
            close_output(monitor);
            return Err(AudioError::new("the monitor output could not be attached"));
        }
        self.monitor = Some(monitor);
        Ok(())
    }

    /// Plays the monitor through the input's own ASIO driver, in place of any
    /// other monitor. Only with [`StreamInfo::direct`]; opens nothing.
    pub fn attach_direct_monitor(&mut self, gain: f32) -> Result<(), AudioError> {
        let capture = &self.info.capture;
        let Some(direct) = capture.direct.clone() else {
            return Err(AudioError::new("the input can't play to your headphones"));
        };
        let info = StreamInfo {
            device_id: direct.device_id,
            device_name: direct.device_name,
            channels: ENGINE_CHANNELS as u16,
            stream_latency_ms: direct.latency_ms,
            ..capture.clone()
        };
        self.detach_monitor();
        let shared = Arc::new(Shared::new(gain.max(0.0), false));
        shared
            .delay_bits
            .store(direct.latency_ms.to_bits(), Ordering::Relaxed);
        let out = direct::DirectOut::new(info.period_frames as usize, info.sample_rate);
        self.taps
            .push(TapCommand::Attach(Box::new(Tap {
                way: Way::Direct(out),
                shared: Arc::clone(&shared),
            })))
            .map_err(|_| AudioError::new("the monitor output could not be attached"))?;
        self.monitor = Some(Monitor {
            shared,
            info,
            thread: None,
        });
        Ok(())
    }

    /// Opens `device` as an output of the user's mix in `slot` (see
    /// [`crate::mix::MAX_MIXES`]), known by `id`; replaces an output with
    /// that ID. Like the monitor it plays in shared mode, and its failure
    /// never affects the main output. It has the main output's gain and mute,
    /// and is silent as well while its own mix is `muted`. At most
    /// [`MAX_MIX_OUTPUTS`] at once.
    pub fn attach_mix_output(
        &mut self,
        id: u64,
        slot: usize,
        device: &str,
        muted: bool,
    ) -> Result<(), AudioError> {
        if slot >= crate::mix::MAX_MIXES {
            return Err(AudioError::new("there is no such mix"));
        }
        if self
            .mix_outputs
            .iter()
            .filter(|output| output.id != id)
            .count()
            >= MAX_MIX_OUTPUTS
        {
            return Err(AudioError::new(format!(
                "yap plays at most {MAX_MIX_OUTPUTS} mix outputs at once"
            )));
        }
        let opened = self.output_opener().mix(device)?;
        self.install_mix_output(id, slot, muted, opened)
    }

    /// Plays the user's mix in `slot` to `opened`; see
    /// [`Self::attach_mix_output`].
    pub fn install_mix_output(
        &mut self,
        id: u64,
        slot: usize,
        muted: bool,
        opened: OpenedOutput,
    ) -> Result<(), AudioError> {
        if slot >= crate::mix::MAX_MIXES {
            return Err(AudioError::new("there is no such mix"));
        }
        self.detach_mix_output(id);
        if self.mix_outputs.len() >= MAX_MIX_OUTPUTS {
            return Err(AudioError::new(format!(
                "yap plays at most {MAX_MIX_OUTPUTS} mix outputs at once"
            )));
        }
        let OpenedOutput {
            monitor: output,
            feed,
        } = opened;
        follow_main(&output.shared, &self.shared, muted);
        let tap = MixTap {
            id,
            slot,
            feed,
            shared: Arc::clone(&output.shared),
        };
        if self
            .taps
            .push(TapCommand::AttachMix(Box::new(tap)))
            .is_err()
        {
            close_output(output);
            return Err(AudioError::new("the mix output could not be attached"));
        }
        self.mix_outputs.push(MixOutput {
            id,
            slot,
            muted,
            stream: output,
        });
        Ok(())
    }

    /// Stops the mix output `id`, if there is one.
    pub fn detach_mix_output(&mut self, id: u64) {
        if let Some(index) = self.mix_outputs.iter().position(|output| output.id == id) {
            let output = self.mix_outputs.swap_remove(index);
            let _ = self.taps.push(TapCommand::DetachMix(id));
            close_output(output.stream);
        }
        self.drop_retired();
    }

    /// The attached mix outputs, with how each is doing.
    pub fn mix_outputs(&self) -> Vec<MixOutputInfo> {
        self.mix_outputs
            .iter()
            .map(|output| {
                let shared = &output.stream.shared;
                MixOutputInfo {
                    id: output.id,
                    slot: output.slot,
                    stream: output.stream.info.clone(),
                    failed: shared.failed.load(Ordering::Relaxed),
                    latency_ms: f32::from_bits(shared.delay_bits.load(Ordering::Relaxed)),
                    underruns: shared.underruns.load(Ordering::Relaxed),
                    dropped_frames: shared.dropped_frames.load(Ordering::Relaxed),
                }
            })
            .collect()
    }

    /// Mutes or unmutes the mix output `id`, ramped like the main output. It
    /// stays silent while the main output is muted.
    pub fn set_mix_output_muted(&mut self, id: u64, muted: bool) {
        if let Some(output) = self.mix_outputs.iter_mut().find(|output| output.id == id) {
            output.muted = muted;
            follow_main(&output.stream.shared, &self.shared, muted);
        }
    }

    /// Stops the monitor output, if any.
    pub fn detach_monitor(&mut self) {
        if let Some(monitor) = self.monitor.take() {
            let _ = self.taps.push(TapCommand::Detach);
            close_output(monitor);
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
                latency_ms: f32::from_bits(shared.delay_bits.load(Ordering::Relaxed)),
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
        let measured = f32::from_bits(shared.delay_bits.load(Ordering::Relaxed));

        PassthroughStats {
            capture_frames: shared.capture_frames.load(Ordering::Relaxed),
            render_frames: shared.render_frames.load(Ordering::Relaxed),
            capture_glitches: shared.capture_glitches.load(Ordering::Relaxed),
            dropped_frames: shared.dropped_frames.load(Ordering::Relaxed),
            underruns: shared.underruns.load(Ordering::Relaxed),
            underrun_frames: shared.underrun_frames.load(Ordering::Relaxed),
            buffered_frames,
            render_padding_frames: render_padding,
            chain_updates: shared.chain_updates.load(Ordering::Relaxed),
            input_peak: f32::from_bits(shared.input_peak_bits.swap(0, Ordering::Relaxed)),
            output_peak: f32::from_bits(shared.output_peak_bits.swap(0, Ordering::Relaxed)),
            latency_ms: if measured > 0.0 {
                measured
            } else {
                frames_to_ms(self.info.capture.period_frames)
                    + frames_to_ms(buffered_frames)
                    + frames_to_ms(render_padding)
            },
            latency_measured: measured > 0.0,
            input_ms: f32::from_bits(shared.input_delay_bits.load(Ordering::Relaxed)),
            output_ms: f32::from_bits(shared.output_delay_bits.load(Ordering::Relaxed)),
            cable_measured: shared.cable_measured.load(Ordering::Relaxed),
            cable_heard: shared.cable_heard.load(Ordering::Relaxed),
            cable_missed: shared.cable_missed.load(Ordering::Relaxed),
        }
    }

    /// Where the path's delay comes from. Unlike [`Passthrough::stats`] it
    /// resets nothing, so it can be read alongside the meters.
    pub fn delay(&self) -> PathDelay {
        let shared = &self.shared;
        let rate = self.info.sample_rate as f32;
        let frames_to_ms = |frames: u32| frames as f32 * 1000.0 / rate;
        let measured = f32::from_bits(shared.delay_bits.load(Ordering::Relaxed));
        let packet_ms = frames_to_ms(self.info.capture.period_frames);
        let path_ms = if measured > 0.0 {
            measured
        } else {
            packet_ms
                + frames_to_ms(shared.buffered_frames.load(Ordering::Relaxed))
                + frames_to_ms(shared.render_padding_frames.load(Ordering::Relaxed))
        };
        PathDelay::split(
            path_ms,
            measured > 0.0,
            DelayParts {
                input_ms: f32::from_bits(shared.input_delay_bits.load(Ordering::Relaxed)),
                output_ms: f32::from_bits(shared.output_delay_bits.load(Ordering::Relaxed)),
                margin_ms: frames_to_ms(margin_frames(self.info.sample_rate, self.margin_ms)),
                packet_ms,
                cable: self.info.render.cable_recording.is_some(),
                cable_measured: shared.cable_measured.load(Ordering::Relaxed),
            },
        )
    }
}

impl OutputOpener {
    /// Opens `device` (or the default playback device) for the monitor.
    pub fn monitor(&self, device: Option<&str>, gain: f32) -> Result<OpenedOutput, AudioError> {
        self.open(device, gain, false, "monitor")
    }

    /// Opens `device` for one of the user's mixes. It is silent until it is
    /// installed, so it never plays a moment of sound while yap is muted.
    pub fn mix(&self, device: &str) -> Result<OpenedOutput, AudioError> {
        self.open(Some(device), 1.0, true, "mix")
    }

    /// Opens a shared-mode render stream on `device` (or the default) fed
    /// from the capture thread through the returned feed.
    fn open(
        &self,
        device: Option<&str>,
        gain: f32,
        muted: bool,
        what: &'static str,
    ) -> Result<OpenedOutput, AudioError> {
        let mut shared = Shared::new(gain, muted);
        if what == "mix" {
            shared.main = Some(Arc::clone(&self.main));
        }
        let shared = Arc::new(shared);
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<RenderStart>();
        let thread = {
            let shared = Arc::clone(&shared);
            let device = device.map(str::to_owned);
            let rate = self.capture.sample_rate;
            let mode = OpenMode {
                low_latency: self.low_latency,
                exclusive: false,
                prefer_exclusive_cable: false,
                asio: false,
                loopback: false,
            };
            let name = if what == "monitor" {
                "micchain-monitor"
            } else {
                "micchain-mix"
            };
            spawn_stream_thread(name, move || {
                render_thread(
                    device,
                    rate,
                    mode,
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
                    _ => AudioError::new(format!("the {what} thread exited during startup")),
                });
            }
        };
        let plan = BufferPlan::new(&self.capture, &info, self.margin_ms);
        let monitor = Monitor {
            shared,
            info,
            thread: Some(thread),
        };
        // On failure, dropping `go_tx` and `monitor` ends the thread.
        let (feed, reader) = match feed(self.capture.sample_rate) {
            Ok(feed) => feed,
            Err(error) => {
                drop(go_tx);
                return Err(error);
            }
        };
        let started = go_tx
            .send(RenderStart {
                feed: reader,
                plan,
                trace: None,
                // Only the main output's cable is measured.
                cable: None,
            })
            .is_ok();
        if !started {
            drop(monitor);
            return Err(AudioError::new(format!(
                "the {what} output could not be attached"
            )));
        }
        Ok(OpenedOutput { monitor, feed })
    }
}

/// Frames the pacing keeps beyond the worst case it has seen.
fn margin_frames(rate: u32, margin_ms: Option<f32>) -> u32 {
    let margin = margin_ms.unwrap_or(DEFAULT_MARGIN_MS).clamp(0.0, 50.0);
    (margin * rate as f32 / 1000.0) as u32
}

/// Counts one judgement of the cable meter.
fn judged(shared: &Shared, found: Option<f64>) {
    match found {
        Some(delay) => {
            shared.cable_heard.fetch_add(1, Ordering::Relaxed);
            let ms = (delay * 1000.0) as f32;
            shared
                .cable_heard_bits
                .store(ms.max(0.001).to_bits(), Ordering::Relaxed);
        }
        None => {
            shared.cable_missed.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Passthrough {
    fn drop(&mut self) {
        self.monitor = None;
        self.mix_outputs.clear();
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(CableMeter::OnDemand {
            running: Some((thread, _)),
            ..
        }) = self.cable_meter.take()
        {
            let _ = thread.join();
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        self.drop_retired();
    }
}

/// How much audio one output starts with and may build up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BufferPlan {
    /// Frames to collect before playback starts.
    start_fill: u32,
    /// Most frames repeated underruns, or the pacing, may add to that.
    headroom: u32,
    /// Frames the capture side delivers at once.
    packet: u32,
    /// Frames kept beyond the worst case the pacing has seen.
    margin: u32,
}

/// Reserve beyond the worst case seen, unless diagnostics override it.
const DEFAULT_MARGIN_MS: f32 = 1.0;

impl BufferPlan {
    fn new(capture: &StreamInfo, render: &StreamInfo, margin_ms: Option<f32>) -> Self {
        let rate = capture.sample_rate;
        Self {
            // One capture packet that can still be on its way, the period the
            // endpoint takes next, and one more: some endpoints take two
            // periods at once. Then 5 ms for late wake-ups. All of it that
            // turns out not to be needed is given back within seconds.
            start_fill: capture.period_frames + 2 * render.period_frames + rate / 200,
            headroom: 2 * capture.period_frames.max(render.period_frames),
            packet: capture.period_frames,
            margin: margin_frames(rate, margin_ms),
        }
    }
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
        unsafe {
            let handle = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index).ok()?;
            let _ = AvSetMmThreadPriority(handle, AVRT_PRIORITY_CRITICAL);
            Some(Self(handle))
        }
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

/// An auto-reset event.
struct StreamEvent(HANDLE);

// SAFETY: an event handle can be used from any thread, and is closed once, by
// the last owner.
unsafe impl Send for StreamEvent {}
unsafe impl Sync for StreamEvent {}

impl StreamEvent {
    /// Never blocks, so the audio threads may call it.
    fn set(&self) {
        // SAFETY: the handle stays open for as long as `self`.
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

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

/// Buffer of a loopback capture stream: 100 ms, in 100 ns units.
const LOOPBACK_BUFFER_HNS: i64 = 1_000_000;

/// A silent stream on the playback endpoint a loopback stream captures from.
///
/// Windows only runs an endpoint while something plays to it, and it does
/// not signal event-driven loopback streams on every version. So the
/// loopback path plays silence to its own source: that keeps the endpoint
/// running, so its sound is captured without gaps even when no app plays,
/// and its period events pace the capture loop, as Microsoft's loopback
/// recording guide suggests.
struct KeepAlive {
    client: IAudioClient,
    service: IAudioRenderClient,
    event: StreamEvent,
    buffer_frames: u32,
}

impl KeepAlive {
    /// Opens and starts the silent stream on `device_id`.
    fn start(device_id: &str) -> Result<Self, AudioError> {
        let device = open_endpoint(eRender, Some(device_id))?;
        let event = StreamEvent::new()?;
        let failed = |e: windows::core::Error| {
            AudioError::windows("failed to keep the source device running", &e)
        };
        // SAFETY: COM calls on the capture thread, which owns the client; the
        // mix format is owned by `_mix_guard` while it is used.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(failed)?;
            let mix = client.GetMixFormat().map_err(failed)?;
            let _mix_guard = CoTaskMem(mix);
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    0,
                    0,
                    mix,
                    None,
                )
                .map_err(failed)?;
            client.SetEventHandle(event.0).map_err(failed)?;
            // Silence is not ducked, but it should not lower anything either.
            if let Ok(control) = client.GetService::<IAudioSessionControl>()
                && let Ok(control) = control.cast::<IAudioSessionControl2>()
            {
                let _ = control.SetDuckingPreference(true);
            }
            let service: IAudioRenderClient = client.GetService().map_err(failed)?;
            let buffer_frames = client.GetBufferSize().map_err(failed)?;
            let keep = Self {
                client,
                service,
                event,
                buffer_frames,
            };
            keep.top_up()?;
            keep.client.Start().map_err(failed)?;
            Ok(keep)
        }
    }

    /// Fills the free part of the buffer with silence. Never blocks.
    fn top_up(&self) -> Result<(), AudioError> {
        let lost = |e: windows::core::Error| AudioError::windows("the source device was lost", &e);
        // SAFETY: COM calls on the thread that owns the client. The buffer is
        // released at once, flagged silent, without being written.
        unsafe {
            let padding = self.client.GetCurrentPadding().map_err(lost)?;
            let free = self.buffer_frames.saturating_sub(padding);
            if free > 0 {
                self.service.GetBuffer(free).map_err(lost)?;
                self.service
                    .ReleaseBuffer(free, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                    .map_err(lost)?;
            }
        }
        Ok(())
    }
}

impl Drop for KeepAlive {
    fn drop(&mut self) {
        // SAFETY: COM call on the thread that owns the client.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// One opened, initialized, not yet started endpoint.
struct OpenStream {
    client: IAudioClient,
    event: StreamEvent,
    format: SampleFormat,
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

/// Sample layouts to try for an exclusive stream, best first.
const EXCLUSIVE_LAYOUTS: [(SampleFormat, u16, bool); 5] = [
    (SampleFormat::Float32, 32, true),
    (SampleFormat::Int32, 32, false),
    (SampleFormat::Int24In32, 24, false),
    (SampleFormat::Int24, 24, false),
    (SampleFormat::Int16, 16, false),
];

/// An initialized exclusive stream: client, sample format, frames per buffer.
type Exclusive = (IAudioClient, SampleFormat, u32);

/// Exclusive periods to try, in 100 ns units. Devices offer shorter ones, but
/// those have failed only now and then, which a short trial can miss.
const EXCLUSIVE_PERIODS: [i64; 2] = [50_000, 100_000];

/// Clamps [`EXCLUSIVE_PERIODS`] to the driver's minimum and drops duplicates so
/// a 10 ms minimum does not run the same failing trial twice.
fn exclusive_periods(minimum: i64) -> impl Iterator<Item = i64> {
    let mut last = None;
    EXCLUSIVE_PERIODS.into_iter().filter_map(move |period| {
        let clamped = period.max(minimum);
        (last != Some(clamped)).then(|| {
            last = Some(clamped);
            clamped
        })
    })
}

/// [`exclusive_periods`], or just the longest of them.
fn periods(minimum: i64, only_longest: bool) -> impl Iterator<Item = i64> {
    let skipped = if only_longest {
        exclusive_periods(minimum).count() - 1
    } else {
        0
    };
    exclusive_periods(minimum).skip(skipped)
}

/// How long a period is tried before it is trusted.
const TRIAL: std::time::Duration = std::time::Duration::from_millis(500);

/// Opens the endpoint for this stream alone, at the device's own rate and the
/// smallest of [`EXCLUSIVE_PERIODS`] it really keeps. There is no Windows mixer in between, and
/// no other app can use the endpoint meanwhile. `None` when the device, or
/// another app using it, does not allow that.
///
/// Drivers advertise periods they do not keep. One virtual cable offers 3 ms
/// but takes a buffer only every 10 ms, so most of the audio would be lost; a
/// USB interface offers 3 ms but then flags gaps in some runs. Each
/// period is therefore run for a moment, playing silence, before it is used.
/// What that found is remembered (see [`trials`]), so later starts are quick.
///
/// `only_longest` skips the shorter periods, for a cable known not to keep them.
///
/// # Safety
/// COM must be initialized, and `mix` must point to a valid mix format.
unsafe fn open_exclusive(
    (device, id): (&IMMDevice, &str),
    flow: EDataFlow,
    mix: *const WAVEFORMATEX,
    sample_rate: u32,
    (required_sample, only_longest): (Option<SampleFormat>, bool),
    event: &StreamEvent,
) -> Option<Exclusive> {
    // SAFETY: guaranteed by the caller; every format outlives its calls.
    unsafe {
        let probe: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
        let mut minimum = 0i64;
        probe.GetDevicePeriod(None, Some(&mut minimum)).ok()?;
        for (sample, valid_bits, float) in EXCLUSIVE_LAYOUTS
            .into_iter()
            .filter(|(sample, _, _)| required_sample.is_none_or(|required| required == *sample))
        {
            let format = stream_format(mix, sample_rate, sample, valid_bits, float);
            if probe
                .IsFormatSupported(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    (&raw const format).cast(),
                    None,
                )
                .is_err()
            {
                continue;
            }
            let mut tried_period = false;
            let layout = format!("{sample_rate} {sample:?}");
            let periods: Vec<i64> = periods(minimum, only_longest).collect();
            for &period in &periods {
                let longest = Some(&period) == periods.last();
                match trials::verdict(id, &layout, period, longest) {
                    Verdict::DoesNot => {
                        tried_period = true;
                        continue;
                    }
                    Verdict::Keeps => {
                        if let Some((client, frames)) =
                            initialize_exclusive(device, &format, sample_rate, period)
                            && client.SetEventHandle(event.0).is_ok()
                        {
                            return Some((client, sample, frames));
                        }
                        trials::forget(id);
                    }
                    Verdict::Unknown => {}
                }
                // Each client can be initialized only once, so the trial has its own.
                let Some((trial, frames)) =
                    initialize_exclusive(device, &format, sample_rate, period)
                else {
                    continue;
                };
                tried_period = true;
                let keeps_up = keeps_its_period(&trial, flow, frames, sample_rate);
                drop(trial);
                trials::record(id, &layout, period, keeps_up);
                if keeps_up {
                    let Some((client, frames)) =
                        initialize_exclusive(device, &format, sample_rate, period)
                    else {
                        continue;
                    };
                    if client.SetEventHandle(event.0).is_ok() {
                        return Some((client, sample, frames));
                    }
                }
            }
            // If a supported layout initialized and failed every period trial,
            // stop rather than repeating multi-second trials on other layouts.
            if tried_period {
                break;
            }
        }
        None
    }
}

/// Initializes an exclusive, event-driven client. Returns it with the number
/// of frames in its buffer.
///
/// # Safety
/// COM must be initialized.
unsafe fn initialize_exclusive(
    device: &IMMDevice,
    format: &WAVEFORMATEXTENSIBLE,
    sample_rate: u32,
    mut period: i64,
) -> Option<(IAudioClient, u32)> {
    // The second attempt uses the aligned size that the first one reports.
    for _ in 0..2 {
        // SAFETY: COM calls on this thread; `format` outlives them.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
            let result = client.Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                period,
                period,
                (&raw const *format).cast(),
                None,
            );
            match result {
                Ok(()) => {
                    let frames = client.GetBufferSize().ok()?;
                    return Some((client, frames));
                }
                Err(error) if error.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                    let frames = client.GetBufferSize().ok()?;
                    period = (1e7 / f64::from(sample_rate) * f64::from(frames)).round() as i64;
                }
                Err(_) => return None,
            }
        }
    }
    None
}

/// Runs a freshly initialized exclusive client for [`TRIAL`], playing silence
/// or discarding what it records. `true` when the device moved audio at its
/// full rate and flagged no gaps.
///
/// # Safety
/// COM must be initialized, and `client` must not have been started.
unsafe fn keeps_its_period(
    client: &IAudioClient,
    flow: EDataFlow,
    frames: u32,
    sample_rate: u32,
) -> bool {
    // SAFETY: COM calls on this thread. The event outlives the client's use of
    // it, because the client is stopped before this returns.
    let run = || unsafe {
        let event = StreamEvent::new().ok()?;
        client.SetEventHandle(event.0).ok()?;
        let _priority = ProAudioPriority::enter();
        let player: Option<IAudioRenderClient> = (flow == eRender)
            .then(|| client.GetService())
            .transpose()
            .ok()?;
        let recorder: Option<IAudioCaptureClient> = (flow == eCapture)
            .then(|| client.GetService())
            .transpose()
            .ok()?;
        let play_silence = || {
            let Some(player) = &player else {
                return Some(());
            };
            player.GetBuffer(frames).ok()?;
            player
                .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                .ok()
        };
        play_silence()?;
        client.Start().ok()?;
        // Counting from the first event leaves out the time it takes to start.
        let mut first_event = None;
        let (mut moved, mut packets) = (0u64, 0u32);
        let started = std::time::Instant::now();
        while started.elapsed() < 2 * TRIAL {
            if WaitForMultipleObjects(&[event.0], false, WAIT_SLICE_MS) != WAIT_OBJECT_0 {
                break;
            }
            let since = *first_event.get_or_insert_with(std::time::Instant::now);
            play_silence()?;
            let mut arrived = if player.is_some() { frames } else { 0 };
            while let Some(recorder) = &recorder
                && recorder.GetNextPacketSize().ok()? > 0
            {
                let (mut data, mut count, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                recorder
                    .GetBuffer(&mut data, &mut count, &mut flags, None, None)
                    .ok()?;
                recorder.ReleaseBuffer(count).ok()?;
                packets += 1;
                arrived += count;
                // Streams always start with one.
                let gap = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
                if gap && packets > 2 {
                    return None;
                }
            }
            if since.elapsed() >= TRIAL {
                let expected = since.elapsed().as_secs_f64() * f64::from(sample_rate);
                return (moved as f64 > expected * 0.9).then_some(());
            }
            moved += u64::from(arrived);
        }
        None
    };
    let kept = run().is_some();
    // SAFETY: COM call on this thread; stopping an idle client is harmless.
    unsafe {
        let _ = client.Stop();
        let _ = client.Reset();
    }
    kept
}

/// How to open an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenMode {
    /// Use the smallest shared-mode period the driver offers.
    low_latency: bool,
    /// Try to take the endpoint for this stream alone first.
    exclusive: bool,
    /// Only the main mic route may try to bypass the shared playback mixer.
    prefer_exclusive_cable: bool,
    /// Try the device's ASIO driver first (capture only).
    asio: bool,
    /// Capture what a playback endpoint plays (capture only). The stream is
    /// not event-driven: Windows does not signal loopback streams reliably,
    /// so a [`KeepAlive`] stream on the same endpoint paces it.
    loopback: bool,
}

fn render_open_mode(config: &PassthroughConfig, prefer_exclusive_cable: bool) -> OpenMode {
    OpenMode {
        low_latency: config.low_latency,
        exclusive: config.exclusive_render && !config.loopback,
        prefer_exclusive_cable: prefer_exclusive_cable
            && !config.loopback
            && config.render_device.is_some(),
        asio: false,
        loopback: false,
    }
}

/// Opens an event-driven stream: exclusive when asked for and possible,
/// otherwise shared, with 32-bit float samples.
///
/// `required_rate` forces the stream's sample rate (used on the render side so
/// it accepts audio at the capture rate). Whenever the device's own mix format
/// already fits, the stream goes through `IAudioClient3` so it can use a
/// period below the 10 ms default. Otherwise Windows converts for us.
fn open_stream(
    flow: EDataFlow,
    device_id: Option<&str>,
    required_rate: Option<u32>,
    mode: OpenMode,
) -> Result<OpenStream, AudioError> {
    // A loopback stream captures from a playback endpoint.
    let endpoint_flow = if mode.loopback { eRender } else { flow };
    let device = open_endpoint(endpoint_flow, device_id)?;
    let device_id = endpoint_id(&device)
        .ok_or_else(|| AudioError::new("the audio device did not report an ID"))?;
    let device_name = friendly_name(&device).unwrap_or_else(|| "Unknown device".to_owned());
    let cable_recording = (flow == eRender)
        .then(|| cable::find_recording_side(&device_name))
        .flatten();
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

        let (exclusive, exclusive_fallback) = cable_output::negotiate(
            mode,
            &device_name,
            cable_recording.as_deref(),
            required_rate,
            mix_format.sample_rate,
            |plan| {
                let sample = plan.check(&device, &device_id, &mix_format)?;
                let steam = flow == eRender && cable::copies_raw(cable::split_name(&device_name).1);
                open_exclusive(
                    (&device, &device_id),
                    flow,
                    mix,
                    mix_format.sample_rate,
                    (sample, steam),
                    &event,
                )
                .ok_or("the device was busy or could not sustain exclusive audio")
            },
        );

        let fits_natively = exclusive.is_none()
            && !mode.loopback
            && mix_format.float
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
                let period = if mode.low_latency {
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

        let is_exclusive = exclusive.is_some();
        let mut format = SampleFormat::Float32;
        let (client, sample_rate, period_frames, native_format) = match (exclusive, native) {
            (Some((client, sample, frames)), _) => {
                format = sample;
                (client, mix_format.sample_rate, frames, true)
            }
            (None, Some((client, period))) => (client, mix_format.sample_rate, period, true),
            (None, None) => {
                // A client whose initialization failed cannot be reused.
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| {
                    AudioError::windows(&format!("failed to open '{device_name}'"), &e)
                })?;
                let sample_rate = required_rate.unwrap_or(mix_format.sample_rate);
                let format = stream_format(mix, sample_rate, SampleFormat::Float32, 32, true);
                // A loopback stream is polled, so it gets room for several
                // periods rather than the engine's minimum.
                let (pacing, duration) = if mode.loopback {
                    (AUDCLNT_STREAMFLAGS_LOOPBACK, LOOPBACK_BUFFER_HNS)
                } else {
                    (AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 0)
                };
                client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        pacing
                            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                        duration,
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

        if !mode.loopback && !is_exclusive {
            client
                .SetEventHandle(event.0)
                .map_err(|e| AudioError::windows("failed to attach the stream event", &e))?;
        }
        if flow == eRender && !is_exclusive {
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
            format,
            info: StreamInfo {
                device_id,
                device_name,
                sample_rate,
                channels: mix_format.channels,
                period_frames: period_frames.max(1),
                buffer_frames,
                stream_latency_ms: stream_latency_hns as f32 / 10_000.0,
                native_format,
                exclusive: is_exclusive,
                asio_driver: None,
                asio_fallback: None,
                direct: None,
                direct_refused: None,
                asio_tried: None,
                asio_buffer: None,
                exclusive_fallback,
                cable_recording,
            },
        })
    }
}

/// Why an exclusive stream cannot run at `required_rate`, or `None` when it
/// can. An exclusive stream gets no conversion from Windows, so it must run
/// at the rate the rest of the path does. Only the device's own rate is used:
/// a USB interface whose input and output share one clock refuses any other
/// while Windows uses it, and a virtual cable accepts one but does not
/// convert it, so the app recording from the cable's other side would hear
/// garbled audio at the wrong speed.
fn exclusive_rate_refusal(required_rate: Option<u32>, device_rate: u32) -> Option<String> {
    let required = required_rate?;
    (required != device_rate).then(|| {
        format!(
            "it would have to run at the input's {} instead of its own {}; Windows converts the rate instead",
            khz(required),
            khz(device_rate)
        )
    })
}

fn khz(rate: u32) -> String {
    let khz = f64::from(rate) / 1000.0;
    if khz.fract() == 0.0 {
        format!("{khz:.0} kHz")
    } else {
        format!("{khz:.1} kHz")
    }
}

/// Builds a format with the mix format's channel layout, the given sample rate
/// and the given sample layout.
///
/// # Safety
/// `mix` must point to a valid `WAVEFORMATEX`, followed by the rest of a
/// `WAVEFORMATEXTENSIBLE` when its tag says so.
unsafe fn stream_format(
    mix: *const WAVEFORMATEX,
    sample_rate: u32,
    sample: SampleFormat,
    valid_bits: u16,
    float: bool,
) -> WAVEFORMATEXTENSIBLE {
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

    let sample_bytes = sample.bytes() as u16;
    let block_align = channels * sample_bytes;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: sample_rate * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: sample_bytes * 8,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: valid_bits,
        },
        dwChannelMask: channel_mask,
        SubFormat: if float {
            KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            KSDATAFORMAT_SUBTYPE_PCM
        },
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

/// Waits for an endpoint's events and notices when it has stalled.
struct Waiter {
    what: &'static str,
    last_endpoint_wake: std::time::Instant,
}

impl Waiter {
    fn new(what: &'static str) -> Self {
        Self {
            what,
            last_endpoint_wake: std::time::Instant::now(),
        }
    }

    /// Waits for the endpoint or, when given, for new data. The endpoint wins
    /// when both are ready. `None` means stop was requested.
    fn wait(
        &mut self,
        shared: &Shared,
        endpoint: &StreamEvent,
        data: Option<&StreamEvent>,
    ) -> Result<Option<Wake>, AudioError> {
        let handles = [endpoint.0, data.map_or(endpoint.0, |data| data.0)];
        let handles = &handles[..if data.is_some() { 2 } else { 1 }];
        loop {
            if shared.stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            // SAFETY: waits on event handles that outlive the call.
            let wait = unsafe { WaitForMultipleObjects(handles, false, WAIT_SLICE_MS) };
            if wait == WAIT_OBJECT_0 {
                self.last_endpoint_wake = std::time::Instant::now();
                return Ok(Some(Wake::Endpoint));
            }
            // New data must not hide an endpoint that no longer takes any.
            if self.last_endpoint_wake.elapsed().as_millis() >= u128::from(STALL_MS) {
                return Err(AudioError::new(format!(
                    "the {} device stopped responding",
                    self.what
                )));
            }
            if wait.0 == WAIT_OBJECT_0.0 + 1 {
                return Ok(Some(Wake::Data));
            }
            if wait != WAIT_TIMEOUT {
                return Err(AudioError::new(format!(
                    "waiting for the {} device failed",
                    self.what
                )));
            }
        }
    }
}

struct CaptureStart {
    feed: Feed,
    processor: ChainProcessor,
    updates: Consumer<ChainUpdate>,
    taps: Consumer<TapCommand>,
}

/// Which ASIO driver the input may use, and on what terms.
#[derive(Debug, Clone, Default)]
struct AsioChoice {
    /// A registered driver chosen by name, or `None` for the device's own.
    driver: Option<String>,
    /// Accept a buffer that is no shorter than Windows' period.
    long_buffer: bool,
    /// Which of the driver's buffer sizes to ask for.
    buffer: asio::BufferChoice,
    /// The playback endpoint whose outputs to open along with the input.
    direct: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn capture_thread(
    device_id: Option<String>,
    channels: InputChannels,
    mode: OpenMode,
    asio: AsioChoice,
    shared: Arc<Shared>,
    ready: mpsc::Sender<Result<StreamInfo, AudioError>>,
    go: mpsc::Receiver<CaptureStart>,
    on_failure: Arc<dyn Fn(AudioError) + Send + Sync>,
) {
    let mut asio_fallback = None;
    let mut asio_tried = None;
    let mut asio_buffer = None;
    if mode.asio {
        match asio_route(device_id.as_deref(), asio.driver.as_deref()) {
            Ok(None) => {}
            Ok(Some(route)) => {
                let name = route.entry.name.clone();
                match asio_capture(
                    route,
                    channels,
                    &asio,
                    &mut asio_buffer,
                    &shared,
                    &ready,
                    &go,
                    &on_failure,
                ) {
                    Ok(()) => return,
                    Err(reason) => {
                        asio_fallback = Some(reason);
                        asio_tried = Some(name);
                    }
                }
            }
            // Without a chosen driver, a device that cannot be read here
            // fails below with its own message.
            Err(reason) if asio.driver.is_some() => {
                asio_fallback = Some(reason);
                asio_tried = asio.driver.clone();
            }
            Err(_) => {}
        }
    }
    let _apartment = match ComApartment::enter() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = ready.send(Err(AudioError::new(error)));
            return;
        }
    };
    let mut stream = match open_stream(eCapture, device_id.as_deref(), None, mode) {
        Ok(stream) => stream,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    stream.info.asio_fallback = asio_fallback;
    stream.info.asio_tried = asio_tried;
    stream.info.asio_buffer = asio_buffer;
    // SAFETY: COM call on the thread that owns the client.
    let service: Result<IAudioCaptureClient, _> = unsafe { stream.client.GetService() };
    let keep_alive = if mode.loopback {
        match KeepAlive::start(&stream.info.device_id) {
            Ok(keep) => Some(keep),
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        }
    } else {
        None
    };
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
    let device_samples =
        vec![0.0f32; stream.info.buffer_frames.max(1) as usize * usize::from(stream.info.channels)];
    let result = run_capture(
        &stream,
        &service,
        &shared,
        start,
        keep_alive.as_ref(),
        (scratch, device_samples),
    );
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
    shared: &Shared,
    start: CaptureStart,
    keep_alive: Option<&KeepAlive>,
    (mut scratch, mut device_samples): (Vec<f32>, Vec<f32>),
) -> Result<(), AudioError> {
    let CaptureStart {
        mut feed,
        mut processor,
        mut updates,
        taps: mut commands,
    } = start;
    let mut taps = Taps::new();
    // The soundboard and other apps' sound, mixed in after the effects. A
    // loopback path is for listening, so it leaves them to the microphone.
    let mut seat = keep_alive
        .is_none()
        .then(|| Seat::new(stream.info.sample_rate));
    // What the monitor hears while a sound check plays back, in place of the
    // live sound. Allocated here, before the stream starts.
    let mut check_out = if seat.is_some() {
        vec![0.0f32; scratch.len()]
    } else {
        Vec::new()
    };
    // The microphone as the monitor hears it, when that is not the whole chain.
    let mut early_buffer = vec![0.0f32; scratch.len()];
    // A loopback stream is paced by its keep-alive stream's periods.
    let wake = keep_alive.map_or(&stream.event, |keep| &keep.event);
    let in_channels = usize::from(stream.info.channels);
    let format = stream.format;
    let frame_bytes = in_channels * format.bytes();
    let scratch_frames = scratch.len() / ENGINE_CHANNELS;
    let lost = |e: windows::core::Error| AudioError::windows("the input device was lost", &e);

    // SAFETY: COM call on the thread that owns the client.
    unsafe { stream.client.Start() }
        .map_err(|e| AudioError::windows("failed to start the input stream", &e))?;

    let mut waiter = Waiter::new("input");
    let mut first_packet = true;
    while waiter.wait(shared, wake, None)?.is_some() {
        if let Some(keep) = keep_alive {
            keep.top_up()?;
        }
        taps.take(&mut commands, &mut processor);
        loop {
            // SAFETY: COM calls on the thread that owns the client. The buffer
            // returned by GetBuffer holds `frames` frames in the stream's
            // format and stays valid until ReleaseBuffer.
            unsafe {
                if service.GetNextPacketSize().map_err(lost)? == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut::<u8>();
                let mut frames = 0u32;
                let mut flags = 0u32;
                let mut time = 0u64;
                service
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut time))
                    .map_err(lost)?;
                let timed = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 && time != 0;
                // The stamp belongs to the packet's first frame.
                let mut stamp = timed.then_some(time);

                // The first packet after a start is always flagged; later ones mean lost audio.
                if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 && !first_packet {
                    shared.capture_glitches.fetch_add(1, Ordering::Relaxed);
                }
                first_packet = false;

                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let mode = shared.input_channels();
                let total = frames as usize;
                let mut done = 0usize;
                while done < total {
                    let chunk = (total - done).min(scratch_frames);
                    let stereo = &mut scratch[..chunk * ENGINE_CHANNELS];
                    if silent {
                        stereo.fill(0.0);
                    } else {
                        let ptr = data.add(done * frame_bytes);
                        let peak = if format == SampleFormat::Float32
                            && (ptr as usize).is_multiple_of(align_of::<f32>())
                        {
                            // Common WASAPI shared-mode path: read directly into stereo in 1 pass.
                            let input =
                                std::slice::from_raw_parts(ptr.cast::<f32>(), chunk * in_channels);
                            to_stereo(input, in_channels, mode, stereo)
                        } else {
                            let bytes = std::slice::from_raw_parts(ptr, chunk * frame_bytes);
                            let input = &mut device_samples[..chunk * in_channels];
                            format.read(bytes, input);
                            to_stereo(input, in_channels, mode, stereo)
                        };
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
                    // Without a monitor there is nobody to hear an earlier tap.
                    let point = taps.monitor.is_some().then(|| shared.monitor_tap());
                    let early = &mut early_buffer[..stereo.len()];
                    let early = processor
                        .process_with_monitor(stereo, point, early)
                        .then_some(early);
                    let timed = stamp.zip(now_100ns());
                    // A sound check records the processed microphone alone,
                    // and plays back on the monitor instead of it. The seat
                    // makes the monitor's mix and the stream's: the mic and
                    // each channel at their level in each.
                    match &mut seat {
                        Some(seat) => {
                            seat.record(stereo);
                            let checking = seat.check_playback(&mut check_out[..stereo.len()]);
                            mix_into_taps(
                                seat,
                                &mut taps,
                                stereo,
                                early,
                                (checking, &check_out[..stereo.len()]),
                                timed,
                            );
                        }
                        None => {
                            if let Some(tap) = &mut taps.monitor {
                                let heard = early.map_or(&*stereo, |early| &*early);
                                tap.push(heard, timed);
                            }
                        }
                    }
                    feed.push(stereo, timed, shared);
                    stamp = None;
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
    drop(taps);
    drop(seat);
    drop(check_out);
    drop(early_buffer);
    Ok(())
}

/// A capture endpoint whose device also has an ASIO driver.
struct AsioRoute {
    entry: asio::DriverEntry,
    /// The driver was chosen by name rather than matched to the device, so
    /// its inputs need not line up with the endpoint's.
    chosen: bool,
    endpoint_id: String,
    endpoint_name: String,
    /// Channels the endpoint has in Windows.
    channels: usize,
    /// The endpoint's shared-mode period, which ASIO has to beat.
    windows_period_100ns: i64,
}

/// The ASIO driver for a capture endpoint: `chosen` by its registered name,
/// or else the one that belongs to the device, if it has one.
fn asio_route(device_id: Option<&str>, chosen: Option<&str>) -> Result<Option<AsioRoute>, String> {
    let drivers = asio::drivers();
    let chosen_entry = match chosen {
        Some(name) => Some(
            find_driver(&drivers, name)
                .cloned()
                .ok_or_else(|| format!("the ASIO driver \"{name}\" is not installed"))?,
        ),
        None => None,
    };
    let _apartment = ComApartment::enter()?;
    let device = open_endpoint(eCapture, device_id).map_err(|e| e.to_string())?;
    let endpoint_id =
        endpoint_id(&device).ok_or_else(|| "the audio device did not report an ID".to_owned())?;
    let endpoint_name = friendly_name(&device).unwrap_or_default();
    let is_chosen = chosen_entry.is_some();
    let Some(entry) =
        chosen_entry.or_else(|| asio::driver_for_endpoint(&endpoint_name, &drivers).cloned())
    else {
        return Ok(None);
    };
    // SAFETY: COM calls on this thread; the mix format is freed by its guard.
    let (channels, windows_period_100ns) = unsafe {
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| AudioError::windows("failed to open the input", &e).to_string())?;
        let mix = client
            .GetMixFormat()
            .map_err(|e| AudioError::windows("failed to read the input format", &e).to_string())?;
        let _mix_guard = CoTaskMem(mix);
        let mut period = 0i64;
        let _ = client.GetDevicePeriod(Some(&mut period), None);
        (usize::from(read_mix_format(mix).channels), period)
    };
    Ok(Some(AsioRoute {
        entry,
        chosen: is_chosen,
        endpoint_id,
        endpoint_name,
        channels: channels.max(1),
        windows_period_100ns,
    }))
}

/// The registered driver called `name`, ignoring case.
fn find_driver<'a>(drivers: &'a [asio::DriverEntry], name: &str) -> Option<&'a asio::DriverEntry> {
    drivers
        .iter()
        .find(|driver| driver.name.eq_ignore_ascii_case(name.trim()))
}

/// The 0-based driver channel an endpoint starts at. The endpoint's label
/// names its first channel: "Loop-back 1/2 (Audient EVO8)" starts at the
/// input called "Loop-back 1 (L)", which on that interface is the fifth.
/// Without a matching name, the number alone counts: "Analogue 1 + 2
/// (Focusrite USB Audio)" starts at input 1, which a Focusrite confirmed.
fn first_channel(endpoint_name: &str, channels: &[asio::ChannelEntry]) -> usize {
    let (named, number) = named_channel(endpoint_name, channels);
    named.unwrap_or_else(|| number.map_or(0, |n| n.saturating_sub(1)))
}

/// The driver channel called what the endpoint is called, and the number in
/// the endpoint's label.
fn named_channel(
    endpoint_name: &str,
    channels: &[asio::ChannelEntry],
) -> (Option<usize>, Option<usize>) {
    let label = endpoint_name.split(" (").next().unwrap_or(endpoint_name);
    // "Mic | Line 3/4" is "Mic | Line" and 3.
    let split = |text: &str| -> (String, Option<usize>) {
        let at = text
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(text.len());
        let number = text[at..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|digits| digits.parse().ok());
        (text[..at].trim().to_lowercase(), number)
    };
    let (stem, number) = split(label);
    let named = channels.iter().position(|channel| {
        let name = channel.name.to_lowercase();
        let (_, channel_number) = split(&channel.name);
        !stem.is_empty() && name.starts_with(&stem) && channel_number == number
    });
    (named, number)
}

/// The buffer size to ask the driver for. `Balanced`, the default, is the
/// size the interface is set to in its own control panel.
///
/// Asking for any other size can change the setting for every program: a
/// Focusrite driver adopts it globally, and when that happened while another
/// program recorded through Windows, its Windows recording began repeating
/// small chunks (0.5% too many samples) until the device was reset. So yap
/// asks for another size only when the user chooses one, and only while its
/// own stream is stopped: the size is given to `createBuffers` of a stream
/// that is not running, never changed under a running one.
///
/// Its step up is left out when that size would itself be declined as
/// longer than Windows' period: the suggestion is for a size that runs.
fn asio_buffer(
    info: &asio::DriverInfo,
    choice: &AsioChoice,
    windows_period_100ns: i64,
) -> asio::BufferState {
    let sizes = asio::BufferSizes::of(info);
    let mut state = asio::BufferState::new(sizes, choice.buffer);
    if let Some(up) = state.step_up
        && long_buffer_refusal(
            sizes.frames(up),
            info.sample_rate,
            windows_period_100ns,
            choice.long_buffer,
        )
        .is_some()
    {
        state.step_up = None;
    }
    state
}

/// Why a driver buffer of `frames` at `rate` is not used, or `None` when it
/// is. ASIO is there for a shorter delay than Windows' shared mode; a buffer
/// that is no shorter than Windows' period only adds delay, so it is used
/// only when the user allows it.
fn long_buffer_refusal(
    frames: i32,
    rate: f64,
    windows_period_100ns: i64,
    allowed: bool,
) -> Option<String> {
    let buffer_100ns = i64::from(frames) * 10_000_000 / rate as i64;
    (!allowed && windows_period_100ns > 0 && buffer_100ns >= windows_period_100ns).then(|| {
        format!(
            "its buffer of {frames} samples ({:.1} ms) is no shorter than Windows' {:.0} ms, \
             so it would add delay. Choose a smaller ASIO buffer under Audio engine or in its \
             control panel, or allow longer ASIO buffers under Audio engine, Custom",
            buffer_100ns as f64 / 1e4,
            windows_period_100ns as f64 / 1e4,
        )
    })
}

/// The 0-based driver inputs to record: the endpoint's channels from the
/// input its label names, and on to the one `channels` takes alone if that is
/// further. All of them are opened, so the channel mode can change while the
/// stream runs. A driver chosen by name serves whatever it has, so it may give
/// fewer channels, starting at its first input when the label names none it has.
/// `driver` is that driver's name: a GoXLR's has its mixes before the mic, so
/// its first input is never taken for want of a better one.
fn asio_inputs(
    endpoint_name: &str,
    driver: &str,
    inputs: &[asio::ChannelEntry],
    endpoint_channels: usize,
    channels: InputChannels,
    chosen: bool,
) -> Result<Vec<i32>, String> {
    let available = inputs.len();
    if available == 0 {
        return Err("the ASIO driver has no inputs".into());
    }
    let goxlr = goxlr::is_goxlr(endpoint_name) && driver.to_lowercase().contains("goxlr");
    let first = if goxlr {
        named_channel(endpoint_name, inputs)
            .0
            .or_else(|| goxlr::first_input(endpoint_name))
            .ok_or("yap can't tell which ASIO input this GoXLR device is")?
    } else {
        let first = first_channel(endpoint_name, inputs);
        if chosen && first >= available {
            0
        } else {
            first
        }
    };
    let needed = match channels {
        InputChannels::Single(channel) => usize::from(channel) + 1,
        InputChannels::Mix | InputChannels::Stereo => 1,
    };
    let count = endpoint_channels.max(needed);
    let wanted: Vec<usize> = if chosen {
        (first..(first + count).min(available)).collect()
    } else {
        (first..first + count).collect()
    };
    if wanted.len() < needed || wanted.iter().any(|&input| input >= available) {
        return Err(if chosen {
            format!("the ASIO driver has only {available} inputs")
        } else {
            "the ASIO driver has fewer inputs than the Windows device".into()
        });
    }
    Ok(wanted.into_iter().map(|input| input as i32).collect())
}

/// How a buffer choice is named to the user.
fn choice_name(choice: asio::BufferChoice) -> &'static str {
    match choice {
        asio::BufferChoice::Lowest => "Lowest",
        asio::BufferChoice::Balanced => "Balanced",
        asio::BufferChoice::Safe => "Safe",
    }
}

/// Plays no part; used to check that a driver accepts the buffers.
struct Idle;

impl asio::Process for Idle {
    fn process(&mut self, _: &[&[f32]], _: &mut [&mut [f32]], _: Option<u64>) {}
}

/// Runs the capture side on an ASIO driver. `Err` means the driver could not
/// be used and nothing has been reported yet, so WASAPI can take over. Once
/// the stream is announced, failures go to `on_failure` like any other.
#[allow(clippy::too_many_arguments)]
fn asio_capture(
    route: AsioRoute,
    channels: InputChannels,
    choice: &AsioChoice,
    buffer: &mut Option<asio::BufferState>,
    shared: &Arc<Shared>,
    ready: &mpsc::Sender<Result<StreamInfo, AudioError>>,
    go: &mpsc::Receiver<CaptureStart>,
    on_failure: &Arc<dyn Fn(AudioError) + Send + Sync>,
) -> Result<(), String> {
    let _apartment = ComApartment::enter_single_threaded()?;
    let mut driver = asio::Driver::open(&route.entry)?;
    let info = driver.info()?;
    let rate = info.sample_rate;
    if !(8_000.0..=768_000.0).contains(&rate) || rate.fract() != 0.0 {
        return Err(format!(
            "the ASIO driver reports an unusable rate of {rate} Hz"
        ));
    }
    let state = asio_buffer(&info, choice, route.windows_period_100ns);
    *buffer = Some(state);
    let frames = state.frames;
    if let Some(reason) =
        long_buffer_refusal(frames, rate, route.windows_period_100ns, choice.long_buffer)
    {
        return Err(reason);
    }
    let inputs = asio_inputs(
        &route.endpoint_name,
        &route.entry.name,
        &info.inputs,
        route.channels,
        channels,
        route.chosen,
    )?;
    let mut config = asio::StreamConfig {
        rate,
        frames,
        inputs,
        outputs: Vec::new(),
    };
    // The outputs are a bonus: without them the input runs as ever.
    let (mut headphones, mut direct_refused) = (None, None);
    if let Some(device_id) = &choice.direct {
        let tried = direct::outputs(device_id, &route.entry, &info.outputs).and_then(
            |(outputs, device_name)| {
                config.outputs = outputs;
                asio::AsioStream::create(driver, &config, Box::new(Idle))?;
                Ok(device_name)
            },
        );
        match tried {
            Ok(device_name) => headphones = Some((device_id.clone(), device_name)),
            Err(reason) => {
                config.outputs.clear();
                direct_refused = Some(reason);
            }
        }
        driver = asio::Driver::open(&route.entry)?;
    }
    // A driver that refuses these buffers does so now, while WASAPI can
    // still take over. The trial stream is never started, so dropping it
    // only disposes of its buffers.
    let latencies = asio::AsioStream::create(driver, &config, Box::new(Idle))
        .map_err(|error| match choice.buffer {
            asio::BufferChoice::Balanced => error,
            other => format!(
                "it did not accept the {} buffer of {frames} samples ({error}); \
                 choose Balanced under Audio engine",
                choice_name(other)
            ),
        })?
        .latencies;
    let driver = asio::Driver::open(&route.entry)?;
    let period = config.frames as u32;
    let _ = ready.send(Ok(StreamInfo {
        device_id: route.endpoint_id,
        device_name: route.endpoint_name,
        sample_rate: rate as u32,
        channels: config.inputs.len() as u16,
        period_frames: period,
        buffer_frames: 2 * period,
        stream_latency_ms: latencies.0 as f32 * 1000.0 / rate as f32,
        native_format: true,
        exclusive: false,
        asio_driver: Some(route.entry.name.clone()),
        asio_fallback: None,
        asio_tried: None,
        asio_buffer: Some(state),
        exclusive_fallback: None,
        direct: headphones.map(|(device_id, device_name)| DirectOutput {
            device_id,
            device_name,
            latency_ms: (latencies.0 + latencies.1) as f32 * 1000.0 / rate as f32,
        }),
        direct_refused,
        cable_recording: None,
    }));
    let Ok(start) = go.recv() else {
        return Ok(());
    };
    let frames = period as usize;
    let handler = AsioCapture {
        feed: start.feed,
        processor: start.processor,
        updates: start.updates,
        commands: start.taps,
        taps: Taps::new(),
        shared: Arc::clone(shared),
        stereo: vec![0.0; frames * ENGINE_CHANNELS],
        check_out: vec![0.0; frames * ENGINE_CHANNELS],
        early: vec![0.0; frames * ENGINE_CHANNELS],
        // The driver's input latency covers the buffer itself, so the first
        // frame of each buffer was captured this long before it arrives.
        latency_100ns: (f64::from(latencies.0.max(0)) * 1e7 / rate) as u64,
        seat: Seat::new(rate as u32),
    };
    let result = run_asio(driver, &config, handler, shared);
    if let Err(error) = result {
        fail(shared, on_failure, error);
    }
    Ok(())
}

fn run_asio(
    driver: asio::Driver,
    config: &asio::StreamConfig,
    handler: AsioCapture,
    shared: &Shared,
) -> Result<(), AudioError> {
    let mut stream =
        asio::AsioStream::create(driver, config, Box::new(handler)).map_err(AudioError::new)?;
    let counters = stream.counters();
    stream.start().map_err(AudioError::new)?;
    let (mut seen, mut since) = (0u64, std::time::Instant::now());
    let mut overloads = 0u64;
    loop {
        pump_messages();
        if shared.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let buffers = counters.buffers.load(Ordering::Relaxed);
        if buffers != seen {
            (seen, since) = (buffers, std::time::Instant::now());
        } else if since.elapsed().as_millis() >= u128::from(STALL_MS) {
            return Err(AudioError::new("the input device stopped responding"));
        }
        let now = counters.overloads.load(Ordering::Relaxed);
        if now > overloads {
            shared
                .capture_glitches
                .fetch_add(now - overloads, Ordering::Relaxed);
            overloads = now;
        }
        if shared.asio_panel.swap(false, Ordering::Relaxed) {
            // The panel's window, if it has one in this process, is served
            // by `pump_messages` above.
            stream.driver().control_panel();
        }
        if counters.reset_requested.load(Ordering::Relaxed) {
            return Err(AudioError::new(
                "the ASIO driver's settings changed; restarting the input",
            ));
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// How long a control panel shown in this process may stay open.
const PANEL_LIMIT: std::time::Duration = std::time::Duration::from_secs(3600);

/// Opens the control panel of the ASIO driver registered as `name` while no
/// stream uses it, on a thread of its own. Most interfaces' panels are
/// separate programs that the driver starts and returns from at once; generic
/// drivers such as ASIO4ALL show a window from the driver itself, which only
/// lives while the driver is loaded and its thread serves messages. So the
/// driver stays loaded until that window closes. `closed` runs afterwards
/// with whether such a window was shown, when a changed setting can be tried.
pub fn show_asio_panel(
    name: &str,
    closed: impl FnOnce(bool) + Send + 'static,
) -> Result<(), String> {
    let drivers = asio::drivers();
    let entry = find_driver(&drivers, name)
        .cloned()
        .ok_or_else(|| format!("the ASIO driver \"{name}\" is not installed"))?;
    let (opened_tx, opened) = mpsc::channel();
    thread::Builder::new()
        .name("micchain-asio-panel".into())
        .spawn(move || {
            let apartment = ComApartment::enter_single_threaded();
            let driver = apartment.and_then(|_apartment| {
                asio::Driver::open(&entry).map(|driver| (driver, _apartment))
            });
            let (driver, _apartment) = match driver {
                Ok(opened) => {
                    let _ = opened_tx.send(Ok(()));
                    opened
                }
                Err(error) => {
                    let _ = opened_tx.send(Err(error));
                    return;
                }
            };
            driver.control_panel();
            let started = std::time::Instant::now();
            let mut shown = false;
            loop {
                pump_messages();
                let open = thread_has_window();
                shown |= open;
                // A window can take a moment to appear.
                let waiting = !shown && started.elapsed().as_millis() < 1500;
                if !(open || waiting) || started.elapsed() > PANEL_LIMIT {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(20));
            }
            drop(driver);
            closed(shown);
        })
        .map_err(|e| format!("could not start the control panel thread: {e}"))?;
    opened
        .recv()
        .unwrap_or_else(|_| Err("the control panel thread ended early".into()))
}

/// Whether this thread has a visible window, such as a driver's panel.
fn thread_has_window() -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};
    unsafe extern "system" fn visit(window: HWND, found: LPARAM) -> windows::core::BOOL {
        // SAFETY: `found` points at the bool below for the whole enumeration.
        unsafe {
            if IsWindowVisible(window).as_bool() {
                *(found.0 as *mut bool) = true;
                return false.into();
            }
        }
        true.into()
    }
    let mut found = false;
    // SAFETY: the callback only writes through the pointer while this frame lives.
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(visit),
            LPARAM(&raw mut found as isize),
        );
    }
    found
}

/// Serves window messages for drivers that post them to the thread that
/// opened them.
fn pump_messages() {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };
    let mut message = MSG::default();
    // SAFETY: standard message loop on this thread.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// The capture side when it runs on an ASIO driver: the same work as
/// [`run_capture`], on the driver's thread, once per driver buffer.
struct AsioCapture {
    feed: Feed,
    processor: ChainProcessor,
    updates: Consumer<ChainUpdate>,
    commands: Consumer<TapCommand>,
    taps: Taps,
    shared: Arc<Shared>,
    stereo: Vec<f32>,
    /// What the monitor hears while a sound check plays back.
    check_out: Vec<f32>,
    /// The microphone as the monitor hears it, when that is not the whole chain.
    early: Vec<f32>,
    latency_100ns: u64,
    seat: Seat,
}

impl asio::Process for AsioCapture {
    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], now: Option<u64>) {
        self.taps.take(&mut self.commands, &mut self.processor);
        let frames = inputs
            .first()
            .map_or(0, |input| input.len())
            .min(self.stereo.len() / ENGINE_CHANNELS);
        if frames == 0 {
            return;
        }
        let stereo = &mut self.stereo[..frames * ENGINE_CHANNELS];
        let peak = planar_to_stereo(inputs, frames, self.shared.input_channels(), stereo);
        Shared::note_peak(&self.shared.input_peak_bits, peak);
        if self.processor.can_update()
            && let Ok(update) = self.updates.pop()
        {
            self.processor.apply(update);
            self.shared.chain_updates.fetch_add(1, Ordering::Relaxed);
        }
        let point = (self.taps.monitor.is_some()).then(|| self.shared.monitor_tap());
        let early = &mut self.early[..stereo.len()];
        let early = self
            .processor
            .process_with_monitor(stereo, point, early)
            .then_some(early);
        let timed = now.map(|now| (now.saturating_sub(self.latency_100ns), now));
        self.seat.record(stereo);
        let check_out = &mut self.check_out[..stereo.len()];
        let checking = self.seat.check_playback(check_out);
        mix_into_taps(
            &mut self.seat,
            &mut self.taps,
            stereo,
            early,
            (checking, &*check_out),
            timed,
        );
        self.taps.play_direct(outputs, &mut self.processor);
        self.feed.push(stereo, timed, &self.shared);
        self.shared
            .capture_frames
            .fetch_add(frames as u64, Ordering::Relaxed);
    }
}

/// Makes the mixes of one processed block and hands each to its outputs: the
/// monitor's to the monitor (or, while a sound check plays, `check.1` in its
/// place), each of the user's mixes to the outputs that play it. Then the
/// block is the stream's mix. Runs on the audio thread: it only copies into
/// buffers made in advance.
fn mix_into_taps(
    seat: &mut Seat,
    taps: &mut Taps,
    stereo: &mut [f32],
    early: Option<&mut [f32]>,
    (checking, heard): (bool, &[f32]),
    timed: Option<(u64, u64)>,
) {
    let wanted = taps.wanted();
    let mut at = 0;
    seat.mix_all(stereo, early, wanted, |which, piece, first| {
        let time = timed.filter(|_| first);
        match which {
            MixOut::Monitor => {
                if let Some(tap) = &mut taps.monitor {
                    let out = if checking {
                        &heard[at..at + piece.len()]
                    } else {
                        piece
                    };
                    tap.push(out, time);
                }
                at += piece.len();
            }
            MixOut::Extra(slot) => taps.push_mix(slot, piece, time),
        }
    });
}

/// Pushes whole frames into the ring, dropping (and counting) what does not
/// fit. Returns the frames pushed.
fn push_frames(producer: &mut Producer<f32>, stereo: &[f32], shared: &Shared) -> u64 {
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
    fit as u64
}

fn render_thread(
    device_id: Option<String>,
    path_rate: u32,
    mode: OpenMode,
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
    let stream = match open_stream(eRender, device_id.as_deref(), Some(path_rate), mode) {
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
        stream.info.exclusive,
    );
    let _priority = ProAudioPriority::enter();
    let result = run_render(&stream, &service, &shared, &mut cycle);
    // SAFETY: COM call on the thread that owns the client.
    unsafe {
        let _ = stream.client.Stop();
    }
    if let Err(error) = result {
        if stream.info.exclusive && error.to_string().ends_with("stopped responding") {
            trials::forget(&stream.info.device_id);
        }
        fail(&shared, &on_failure, error);
    }
}

/// Moment a captured frame reached Windows, on the performance-counter
/// timeline in 100 ns units. Render clocks use the same timeline.
#[derive(Debug, Clone, Copy)]
struct Stamp {
    /// Index of the frame among all frames pushed into this output's ring.
    frame: u64,
    time: u64,
    /// How long after its last frame was captured the packet was in the ring,
    /// in frames. Covers the driver, the wake-up and the effect chain.
    lag: f64,
}

/// The performance counter in 100 ns units, like the times WASAPI reports.
fn now_100ns() -> Option<u64> {
    static QPC_FREQ: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let frequency = *QPC_FREQ.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: valid out pointer; QPC frequency is fixed for the boot session.
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f
    });
    if frequency <= 0 {
        return None;
    }
    let mut count = 0i64;
    // SAFETY: valid out pointer.
    unsafe {
        QueryPerformanceCounter(&mut count).ok()?;
    }
    Some((i128::from(count) * 10_000_000 / i128::from(frequency)) as u64)
}

/// How far playback had got at a moment, from the output device's own clock.
#[derive(Debug, Clone, Copy)]
struct PlayClock {
    /// Frames played since the stream started.
    played: f64,
    time: u64,
}

/// One output's end of the path, owned by the capture thread.
struct Feed {
    producer: Producer<f32>,
    stamps: Producer<Stamp>,
    /// Wakes the render thread, so new audio reaches the endpoint right away
    /// instead of waiting for the endpoint's next period.
    ready: Arc<StreamEvent>,
    pushed: u64,
    rate: f64,
}

impl Feed {
    /// `time` is when the first frame was captured. `now` is the current time.
    fn push(&mut self, stereo: &[f32], time: Option<(u64, u64)>, shared: &Shared) {
        let first = self.pushed;
        self.pushed += push_frames(&mut self.producer, stereo, shared);
        if let Some((time, now)) = time {
            let age = (now as i64).wrapping_sub(time as i64) as f64 * self.rate / 1e7;
            // A full queue means the render side is not running; it only ever
            // wants the latest stamp.
            let _ = self.stamps.push(Stamp {
                frame: first,
                time,
                lag: age - (stereo.len() / ENGINE_CHANNELS) as f64,
            });
        }
        self.ready.set();
    }
}

/// Stamps that can wait for the render side.
const STAMP_QUEUE: usize = 256;

/// Both ends of the path to one output.
fn feed(sample_rate: u32) -> Result<(Feed, FeedReader), AudioError> {
    let ring_frames = (sample_rate / 1000 * RING_MS) as usize;
    let (producer, samples) = RingBuffer::new(ring_frames * ENGINE_CHANNELS);
    let (stamp_producer, stamps) = RingBuffer::new(STAMP_QUEUE);
    let ready = Arc::new(StreamEvent::new()?);
    Ok((
        Feed {
            producer,
            stamps: stamp_producer,
            ready: Arc::clone(&ready),
            pushed: 0,
            rate: f64::from(sample_rate),
        },
        FeedReader {
            samples,
            stamps,
            ready,
        },
    ))
}

struct FeedReader {
    samples: Consumer<f32>,
    stamps: Consumer<Stamp>,
    ready: Arc<StreamEvent>,
}

struct RenderStart {
    feed: FeedReader,
    plan: BufferPlan,
    trace: Option<Producer<RenderTrace>>,
    /// Set when the output is a virtual cable.
    cable: Option<CableRender>,
}

/// What the render side does for a virtual cable.
struct CableRender {
    /// Where to hand a copy of the output when the delay is measured.
    meter: Option<MeterFeed>,
}

/// Time over which the cable's own clock reading is averaged, in seconds.
const CABLE_SMOOTHING: f64 = 1.0;

/// Why the render thread is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wake {
    /// The endpoint took a period of audio.
    Endpoint,
    /// New audio arrived from the capture side.
    Data,
}

/// Crossfade used when a backlog is skipped, in milliseconds.
const SPLICE_MS: u32 = 5;

/// A backlog must last this long, in milliseconds, before it is skipped. A
/// late wake followed by a burst is not a backlog.
const BACKLOG_MS: u32 = 200;

/// Playback time ignored by the pacing, in milliseconds: after the stream
/// starts, while both devices' clocks come up to speed, and after a refill.
const SETTLE_START_MS: u32 = 1_000;
const SETTLE_REFILL_MS: u32 = 250;

/// Observations without usable timestamps before giving up on them.
const MISSING_CLOCK_LIMIT: u32 = 100;

/// Owns the preallocated buffers and state carried from one render wake to
/// the next. The endpoint supplies its padding and submits any prepared block.
///
/// A shared endpoint is topped up with everything there is on every wake, so
/// nothing waits in the ring while the endpoint could take it. An exclusive
/// endpoint takes exactly one full buffer per endpoint wake. Either way
/// [`Pacing`] decides how much audio is in flight in total.
struct RenderCycle {
    feed: FeedReader,
    trace: Option<Producer<RenderTrace>>,
    started: std::time::Instant,
    rate: f64,
    period: u32,
    /// Most frames the endpoint may hold.
    capacity: u32,
    exclusive: bool,
    /// Frames to collect before playback starts, and the most this may become.
    start_fill: u32,
    start_fill_limit: u32,
    backlog_limit: f64,
    primed: bool,
    /// Audio has played before, so frames skipped from now on are a loss.
    has_played: bool,
    last_gain: f32,
    limiter: OutputLimiter,
    resampler: DriftResampler,
    pacing: Pacing,
    scratch: Vec<f32>,
    source: Vec<f32>,
    stamp: Option<Stamp>,
    packet: f64,
    /// Highest delivery lag lately, and since when the next one is collected.
    lag: f64,
    next_lag: f64,
    lag_age: u32,
    /// Frames that had reached the ring after the last operation.
    delivered: u64,
    /// Frames taken from the ring and frames given to the endpoint, ever.
    read: u64,
    written: u64,
    /// Frames the endpoint held, and playable frames left in the ring for lack
    /// of room, after the last operation.
    queued: u32,
    held: u32,
    missing_clock: u32,
    /// Frames to play before timestamps are used.
    settling: u32,
    /// How long and by how much at least the delay has been above its target.
    backlog_frames: u32,
    backlog_excess: f64,
    /// Audio that was next before a skip, and the read index it blends into.
    splice: Vec<f32>,
    splice_at: Option<u64>,
    cable: Option<CableRender>,
    /// On a cable: what its clock counts beyond the Windows buffer, averaged,
    /// and how far the measured delay was from the estimate, in frames.
    cable_beyond: Option<f64>,
    cable_offset: Option<f64>,
}

impl RenderCycle {
    fn new(
        start: RenderStart,
        buffer_frames: u32,
        period: u32,
        rate: u32,
        exclusive: bool,
    ) -> Self {
        let capacity = if exclusive { period } else { buffer_frames }.max(1);
        let plan = start.plan;
        Self {
            feed: start.feed,
            trace: start.trace,
            started: std::time::Instant::now(),
            rate: f64::from(rate),
            period: period.max(1),
            capacity,
            exclusive,
            start_fill: plan.start_fill,
            start_fill_limit: plan.start_fill + plan.headroom,
            backlog_limit: f64::from(plan.headroom.max(rate / 100)),
            primed: false,
            has_played: false,
            last_gain: 0.0,
            limiter: OutputLimiter::new(rate),
            resampler: DriftResampler::new(),
            pacing: Pacing::new(
                rate,
                f64::from(plan.margin),
                f64::from(plan.headroom),
                // The largest start fill, and a capture packet on its way.
                f64::from(plan.start_fill + plan.headroom + plan.packet),
            ),
            scratch: vec![0.0; capacity as usize * ENGINE_CHANNELS],
            source: vec![
                0.0;
                ((f64::from(capacity) * 1.003).ceil() as usize + TAPS + 1)
                    * ENGINE_CHANNELS
            ],
            stamp: None,
            packet: f64::from(plan.packet),
            lag: f64::MIN,
            next_lag: f64::MIN,
            lag_age: 0,
            delivered: 0,
            read: 0,
            written: 0,
            queued: 0,
            held: 0,
            missing_clock: 0,
            settling: 0,
            backlog_frames: 0,
            backlog_excess: f64::MAX,
            splice: vec![0.0; (rate * SPLICE_MS / 1000).max(1) as usize * ENGINE_CHANNELS],
            splice_at: None,
            cable: start.cable,
            cable_beyond: None,
            cable_offset: None,
        }
    }

    fn render<E>(
        &mut self,
        wake: Wake,
        padding: u32,
        clock: impl FnOnce() -> Option<PlayClock>,
        shared: &Shared,
        submit: impl FnOnce(RenderBlock<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        while let Ok(stamp) = self.feed.stamps.pop() {
            self.lag = self.lag.max(stamp.lag);
            self.next_lag = self.next_lag.max(stamp.lag);
            self.stamp = Some(stamp);
        }
        // An exclusive endpoint takes its whole buffer, once per event.
        let padding = if self.exclusive { 0 } else { padding };
        let taken = self.queued.saturating_sub(padding);
        self.queued = padding;
        let mut buffered = (self.feed.samples.slots() / ENGINE_CHANNELS) as u32;

        if self.primed && (taken > 0 || wake == Wake::Endpoint) {
            let spare = self.spare(wake, taken, padding, buffered);
            // What counts as delivered is what `spare` counts.
            let delivered = if self.exclusive {
                self.read + u64::from(buffered)
            } else {
                self.delivered
            };
            self.pace(
                clock(),
                (spare, delivered),
                taken,
                buffered + padding,
                shared,
            );
            if spare < 0 {
                let missing = spare.unsigned_abs();
                shared.underruns.fetch_add(1, Ordering::Relaxed);
                shared
                    .underrun_frames
                    .fetch_add(u64::from(missing), Ordering::Relaxed);
                // Refill before playing again, with a bit more each time.
                self.primed = false;
                self.start_fill =
                    (self.start_fill + missing.max(self.period / 4)).min(self.start_fill_limit);
                self.last_gain = 0.0;
                self.pacing.restart();
            }
            buffered -= self.skip_backlog(buffered, shared);
        }
        if !self.primed && buffered + padding >= self.start_fill && buffered > TAPS as u32 {
            // Anything older than the starting fill piled up before playback
            // could start. Playing it would only delay everything after it.
            let extra = (buffered + padding - self.start_fill).min(buffered - TAPS as u32);
            self.discard(extra);
            buffered -= extra;
            if self.has_played {
                shared
                    .dropped_frames
                    .fetch_add(u64::from(extra), Ordering::Relaxed);
            }
            let settle = if self.has_played {
                SETTLE_REFILL_MS
            } else {
                SETTLE_START_MS
            };
            self.settling = (self.rate as u32 / 1000).max(1) * settle;
            self.primed = true;
            self.has_played = true;
            self.splice_at = None;
        }

        let room = self.capacity.saturating_sub(padding);
        let playable = self.resampler.available_output_frames(buffered as usize) as u32;
        let take = if self.primed { playable.min(room) } else { 0 };
        // Windows plays silence when a shared endpoint runs out; an exclusive
        // one would repeat its old buffer, so it always gets a full one.
        let want = if self.exclusive { room } else { take };
        self.delivered = self.read + u64::from(buffered);
        if want == 0 {
            self.held = playable.saturating_sub(take);
            return Ok(());
        }
        let needed = if take > 0 {
            self.resampler.input_frames(take as usize)
        } else {
            0
        };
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

        let mut consumed = 0u32;
        if take > 0
            && let Ok(chunk) = self.feed.samples.read_chunk(needed * ENGINE_CHANNELS)
        {
            let input = &mut self.source[..needed * ENGINE_CHANNELS];
            let (first, second) = chunk.as_slices();
            input[..first.len()].copy_from_slice(first);
            input[first.len()..].copy_from_slice(second);
            blend_splice(&self.splice, &mut self.splice_at, self.read, input);
            // When the first frame of this block reached Windows, in seconds.
            let first = self.read as f64 + self.resampler.offset();
            let captured = self.stamp.map(|stamp| {
                (stamp.time as f64 + (first - stamp.frame as f64) * 1e7 / self.rate) / 1e7
            });
            let stereo = &mut self.scratch[..take as usize * ENGINE_CHANNELS];
            consumed = self.resampler.process(input, stereo) as u32;
            chunk.commit(consumed as usize * ENGINE_CHANNELS);
            if let Some(meter) = self.cable.as_mut().and_then(|cable| cable.meter.as_mut()) {
                meter.push(stereo, captured, shared.muted.load(Ordering::Relaxed));
            }
        }
        self.read += u64::from(consumed);

        submit(RenderBlock {
            frames: want,
            stereo: &self.scratch[..take as usize * ENGINE_CHANNELS],
            last_gain: &mut self.last_gain,
            limiter: &mut self.limiter,
            shared,
        })?;

        self.written += u64::from(want);
        self.queued = padding + want;
        self.held = playable.saturating_sub(take);
        shared
            .render_frames
            .fetch_add(u64::from(take), Ordering::Relaxed);
        shared
            .buffered_frames
            .store(buffered - consumed, Ordering::Relaxed);
        shared
            .render_padding_frames
            .store(self.queued, Ordering::Relaxed);
        Ok(())
    }

    /// Playable frames that were left when the endpoint last took audio;
    /// negative by the number that were missing.
    fn spare(&self, wake: Wake, taken: u32, padding: u32, buffered: u32) -> i32 {
        if self.exclusive {
            // The buffer about to be filled is the one that can run short.
            let playable = self.resampler.available_output_frames(buffered as usize);
            return playable as i32 - self.period as i32;
        }
        if taken == 0 && wake == Wake::Endpoint && padding == 0 {
            return -(self.period as i32); // Nothing was there to take.
        }
        // Windows takes whole periods, so part of one means it ran out.
        let part = taken % self.period;
        if padding == 0 && part != 0 {
            return part as i32 - self.period as i32;
        }
        (padding + self.held) as i32
    }

    /// Frames captured by the time of `clock`, delivered or not.
    fn captured(&self, clock: PlayClock) -> Option<f64> {
        let stamp = self.stamp?;
        let since = (clock.time as i64).wrapping_sub(stamp.time as i64) as f64;
        Some(stamp.frame as f64 + since * self.rate / 1e7)
    }

    /// How many fewer frames would have been delivered by the time of `clock`
    /// if the latest packet had been about to arrive instead.
    fn alignment_luck(&self, clock: PlayClock, delivered: u64) -> f64 {
        match self.captured(clock) {
            Some(captured) if self.lag > f64::MIN => {
                let undelivered = captured - delivered as f64;
                (self.lag + self.packet - undelivered).clamp(0.0, self.packet)
            }
            _ => self.packet,
        }
    }

    /// Frames of delay between a sample reaching Windows and being played.
    fn measured_delay(&self, clock: Option<PlayClock>) -> Option<f64> {
        let clock = clock?;
        let captured = self.captured(clock)?;
        // What the endpoint was given last ends where the next read starts.
        let next = self.read as f64 + self.resampler.offset();
        let delay = captured - next + (self.written as f64 - clock.played);
        (delay > 0.0 && delay < self.rate).then_some(delay)
    }

    fn pace(
        &mut self,
        clock: Option<PlayClock>,
        (spare, delivered): (i32, u64),
        taken: u32,
        in_flight: u32,
        shared: &Shared,
    ) {
        let elapsed = taken.max(1);
        // Remember the highest lag for one to two minutes.
        self.lag_age = self.lag_age.saturating_add(elapsed);
        if self.lag_age >= self.rate as u32 * 60 {
            self.lag_age = 0;
            self.lag = self.next_lag;
            self.next_lag = f64::MIN;
        }
        if self.settling > 0 {
            self.settling = self.settling.saturating_sub(elapsed);
            return;
        }
        let measured = self.measured_delay(clock);
        match measured {
            Some(_) if self.missing_clock < MISSING_CLOCK_LIMIT => self.missing_clock = 0,
            Some(_) => {}
            None => {
                self.missing_clock += 1;
                if self.missing_clock == MISSING_CLOCK_LIMIT {
                    self.pacing.hold();
                }
            }
        }
        let timed = self.missing_clock < MISSING_CLOCK_LIMIT;
        let delay = match (timed, measured) {
            (true, Some(delay)) => delay,
            (true, None) => return,
            (false, _) => f64::from(in_flight),
        };
        let luck = clock.map_or(0.0, |clock| self.alignment_luck(clock, delivered));
        let ratio = self
            .pacing
            .observe(delay, f64::from(spare) - luck, f64::from(elapsed));
        self.resampler.set_ratio(ratio);
        self.backlog_frames = self.backlog_frames.saturating_add(elapsed);
        self.backlog_excess = self.backlog_excess.min(self.pacing.excess(delay));
        if self.backlog_excess < self.backlog_limit {
            self.backlog_frames = 0;
            self.backlog_excess = f64::MAX;
        }
        // An exclusive endpoint has no buffer before its own.
        let beyond = clock.map(|clock| self.written as f64 - clock.played - f64::from(self.queued));
        let (shown, beyond) = match (timed, self.pacing.delay(), beyond) {
            (true, Some(delay), Some(beyond)) if self.cable.is_some() => {
                self.on_cable(delay, beyond, elapsed, shared)
            }
            (true, Some(delay), beyond) => (delay, beyond),
            _ => (0.0, None),
        };
        let to_ms = |frames: f64| ((frames * 1000.0 / self.rate) as f32).to_bits();
        shared.delay_bits.store(to_ms(shown), Ordering::Relaxed);
        if let (true, Some(beyond)) = (timed && self.lag > f64::MIN, beyond) {
            shared
                .input_delay_bits
                .store(to_ms(self.packet + self.lag), Ordering::Relaxed);
            shared
                .output_delay_bits
                .store(to_ms(beyond), Ordering::Relaxed);
        }
    }

    /// The delay to a cable's recording side, and the part of it after the
    /// Windows buffer, in frames, from the delay by the cable's own clock and
    /// what that clock counts beyond the buffer.
    ///
    /// The cable passes audio on one period at a time, so the estimate counts
    /// one period beyond the buffer, whatever its clock says. A measurement
    /// from the cable's recording side, when there is one, corrects that
    /// estimate; the correction then follows the delay as it changes.
    fn on_cable(
        &mut self,
        delay: f64,
        beyond: f64,
        elapsed: u32,
        shared: &Shared,
    ) -> (f64, Option<f64>) {
        let weight = (f64::from(elapsed) / (self.rate * CABLE_SMOOTHING)).min(1.0);
        let average = match self.cable_beyond {
            Some(average) => average + (beyond - average) * weight,
            None => beyond,
        };
        self.cable_beyond = Some(average);
        let estimate = delay - average + f64::from(self.period);
        let reading = f32::from_bits(shared.cable_reading_bits.swap(0, Ordering::Relaxed));
        if reading > 0.0 {
            self.cable_offset = Some(f64::from(reading) * self.rate / 1000.0 - estimate);
            shared.cable_measured.store(true, Ordering::Relaxed);
        }
        let offset = self.cable_offset.unwrap_or(0.0);
        (estimate + offset, Some(f64::from(self.period) + offset))
    }

    /// Skips a lasting backlog, for example after the output device stalled.
    /// Catching up by resampling alone would take most of a minute. Returns
    /// the frames removed from the ring.
    fn skip_backlog(&mut self, buffered: u32, shared: &Shared) -> u32 {
        let lasting = self.rate as u32 * BACKLOG_MS / 1000;
        if !self.primed || self.backlog_frames < lasting {
            return 0;
        }
        let overlap = self.splice.len() / ENGINE_CHANNELS;
        let spare = buffered.saturating_sub((overlap + TAPS) as u32);
        let skip = (self.backlog_excess as u32).min(spare);
        self.backlog_frames = 0;
        self.backlog_excess = f64::MAX;
        if skip < overlap as u32 {
            return 0;
        }
        if let Ok(chunk) = self.feed.samples.read_chunk(self.splice.len()) {
            let (first, second) = chunk.as_slices();
            self.splice[..first.len()].copy_from_slice(first);
            self.splice[first.len()..].copy_from_slice(second);
            // Not committed: `discard` removes these frames with the rest.
        }
        self.discard(skip);
        self.splice_at = Some(self.read);
        self.pacing.trimmed(f64::from(skip));
        shared
            .dropped_frames
            .fetch_add(u64::from(skip), Ordering::Relaxed);
        skip
    }

    fn discard(&mut self, frames: u32) {
        if let Ok(chunk) = self
            .feed
            .samples
            .read_chunk(frames as usize * ENGINE_CHANNELS)
        {
            chunk.commit_all();
            self.read += u64::from(frames);
        }
    }
}

/// Fades from the audio that was next before a skip into `input`, which starts
/// at read index `read`. Input is read again for the interpolator's lookahead,
/// so the blend depends on each frame's index and not on how often it is read.
fn blend_splice(splice: &[f32], splice_at: &mut Option<u64>, read: u64, input: &mut [f32]) {
    let Some(at) = *splice_at else { return };
    let splice = splice.as_chunks::<ENGINE_CHANNELS>().0;
    let offset = (read - at) as usize;
    let Some(rest) = splice.get(offset..).filter(|rest| !rest.is_empty()) else {
        *splice_at = None;
        return;
    };
    for (index, (frame, old)) in input
        .as_chunks_mut::<ENGINE_CHANNELS>()
        .0
        .iter_mut()
        .zip(rest)
        .enumerate()
    {
        let mix = (offset + index + 1) as f32 / (splice.len() + 1) as f32;
        for (new, old) in frame.iter_mut().zip(old) {
            *new = old + (*new - old) * mix;
        }
    }
}

/// A refill to write into the acquired endpoint buffer. A missing buffer is
/// submitted as endpoint silence and clears the gain history.
struct RenderBlock<'a> {
    frames: u32,
    stereo: &'a [f32],
    last_gain: &'a mut f32,
    limiter: &'a mut OutputLimiter,
    shared: &'a Shared,
}

impl RenderBlock<'_> {
    fn write(self, out: Option<&mut [f32]>, out_channels: usize) {
        let Some(out) = out else {
            *self.last_gain = 0.0;
            self.limiter.reset();
            return;
        };
        let gain = if self.shared.is_muted() {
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
        let peak = self.limiter.process(out, out_channels, peak);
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
    let format = stream.format;
    let exclusive = stream.info.exclusive;
    let frame_bytes = out_channels * format.bytes();
    let mut mixed = vec![0.0f32; stream.info.buffer_frames as usize * out_channels];
    let rate = f64::from(stream.info.sample_rate);
    let lost = |e: windows::core::Error| AudioError::windows("the output device was lost", &e);

    // SAFETY: COM calls on the thread that owns the client.
    let device_clock = unsafe {
        stream
            .client
            .GetService::<IAudioClock>()
            .ok()
            .and_then(|clock| {
                let frequency = clock.GetFrequency().ok().filter(|&hz| hz > 0)?;
                Some((clock, frequency as f64))
            })
    };
    let read_clock = || {
        let (clock, frequency) = device_clock.as_ref()?;
        let (mut position, mut time) = (0u64, 0u64);
        // SAFETY: COM call with valid out pointers on the owning thread.
        unsafe { clock.GetPosition(&mut position, Some(&mut time)) }.ok()?;
        Some(PlayClock {
            played: position as f64 / frequency * rate,
            time,
        })
    };

    // SAFETY: COM calls on the thread that owns the client.
    unsafe {
        if exclusive {
            // The device starts playing this buffer before its first event.
            let frames = stream.info.buffer_frames;
            service.GetBuffer(frames).map_err(lost)?;
            service
                .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                .map_err(lost)?;
            cycle.written += u64::from(frames);
            cycle.queued = frames;
        }
        stream
            .client
            .Start()
            .map_err(|e| AudioError::windows("failed to start the output stream", &e))?;
    }
    let ready = Arc::clone(&cycle.feed.ready);
    let mut waiter = Waiter::new("output");
    while let Some(wake) = waiter.wait(shared, &stream.event, (!exclusive).then_some(&*ready))? {
        // SAFETY: COM calls on the thread that owns the client. GetBuffer
        // returns room for `want` frames of the stream's format, valid until
        // ReleaseBuffer.
        unsafe {
            let padding = if exclusive {
                0
            } else {
                stream.client.GetCurrentPadding().map_err(lost)?
            };
            cycle.render(wake, padding, read_clock, shared, |block| {
                let want = block.frames;
                let data = service.GetBuffer(want).map_err(lost)?;
                let flags = if data.is_null() {
                    block.write(None, out_channels);
                    AUDCLNT_BUFFERFLAGS_SILENT.0 as u32
                } else if format == SampleFormat::Float32
                    && (data as usize).is_multiple_of(align_of::<f32>())
                {
                    // Common WASAPI shared-mode path: write directly into endpoint buffer in 1 pass.
                    let samples = std::slice::from_raw_parts_mut(
                        data.cast::<f32>(),
                        want as usize * out_channels,
                    );
                    block.write(Some(samples), out_channels);
                    0
                } else {
                    let samples = &mut mixed[..want as usize * out_channels];
                    block.write(Some(samples), out_channels);
                    let out = std::slice::from_raw_parts_mut(data, want as usize * frame_bytes);
                    format.write(samples, out);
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

    fn info(rate: u32, period: u32) -> StreamInfo {
        StreamInfo {
            device_id: String::new(),
            device_name: String::new(),
            sample_rate: rate,
            channels: 2,
            period_frames: period,
            buffer_frames: period,
            stream_latency_ms: 0.0,
            native_format: true,
            exclusive: false,
            asio_driver: None,
            asio_fallback: None,
            asio_tried: None,
            asio_buffer: None,
            exclusive_fallback: None,
            direct: None,
            direct_refused: None,
            cable_recording: None,
        }
    }

    #[test]
    fn exclusive_streams_only_run_at_the_device_rate() {
        assert_eq!(exclusive_rate_refusal(None, 96_000), None);
        assert_eq!(exclusive_rate_refusal(Some(48_000), 48_000), None);
        for (input, device) in [(96_000, 48_000), (44_100, 48_000), (48_000, 96_000)] {
            let reason = exclusive_rate_refusal(Some(input), device).unwrap();
            assert!(
                reason.contains(&khz(input)) && reason.contains(&khz(device)),
                "{reason}"
            );
        }
        assert_eq!(khz(44_100), "44.1 kHz");
        assert_eq!(khz(96_000), "96 kHz");
    }

    #[test]
    fn a_long_asio_buffer_is_declined_unless_allowed() {
        // 512 samples at 48 kHz, ASIO4ALL's default, against Windows' 10 ms.
        let reason = long_buffer_refusal(512, 48_000.0, 100_000, false).expect("declined");
        assert!(reason.contains("512 samples (10.7 ms)"), "{reason}");
        assert!(reason.contains("allow longer ASIO buffers"), "{reason}");
        assert_eq!(long_buffer_refusal(512, 48_000.0, 100_000, true), None);
        assert_eq!(long_buffer_refusal(256, 48_000.0, 100_000, false), None);
        // A device that reports no period is not judged.
        assert_eq!(long_buffer_refusal(4096, 48_000.0, 0, false), None);
    }

    fn driver_info(min: i32, preferred: i32, max: i32) -> asio::DriverInfo {
        asio::DriverInfo {
            name: "Fake ASIO".into(),
            version: 1,
            inputs: Vec::new(),
            outputs: Vec::new(),
            sample_rate: 48_000.0,
            min_buffer: min,
            max_buffer: max,
            preferred_buffer: preferred,
            granularity: -1,
            input_latency: 0,
            output_latency: 0,
        }
    }

    fn choosing(buffer: asio::BufferChoice, long_buffer: bool) -> AsioChoice {
        AsioChoice {
            driver: None,
            long_buffer,
            buffer,
            ..Default::default()
        }
    }

    #[test]
    fn the_chosen_asio_buffer_is_the_drivers_own_size() {
        let info = driver_info(16, 64, 4096);
        let period = 100_000; // Windows' 10 ms
        let lowest = asio_buffer(&info, &choosing(asio::BufferChoice::Lowest, false), period);
        assert_eq!(lowest.frames, 16);
        assert_eq!(lowest.step_up, Some(asio::BufferChoice::Balanced));
        // Balanced is the panel's size: what yap always asked for.
        let balanced = asio_buffer(
            &info,
            &choosing(asio::BufferChoice::Balanced, false),
            period,
        );
        assert_eq!(balanced.frames, 64);
        let safe = asio_buffer(&info, &choosing(asio::BufferChoice::Safe, true), period);
        assert_eq!((safe.frames, safe.step_up), (4096, None));
    }

    #[test]
    fn no_step_up_is_offered_to_a_size_that_would_be_declined() {
        let info = driver_info(16, 64, 4096);
        let period = 100_000;
        // 4096 samples is longer than Windows' period: ASIO would not be used.
        let balanced = asio_buffer(
            &info,
            &choosing(asio::BufferChoice::Balanced, false),
            period,
        );
        assert_eq!(balanced.step_up, None);
        // Allowed by the user, it is a step that runs.
        let allowed = asio_buffer(&info, &choosing(asio::BufferChoice::Balanced, true), period);
        assert_eq!(allowed.step_up, Some(asio::BufferChoice::Safe));
        // A short largest size is always a step.
        let short = driver_info(32, 64, 256);
        let balanced = asio_buffer(
            &short,
            &choosing(asio::BufferChoice::Balanced, false),
            period,
        );
        assert_eq!(balanced.step_up, Some(asio::BufferChoice::Safe));
    }

    #[test]
    fn a_chosen_driver_serves_the_inputs_it_has() {
        let named = |names: &[&str]| -> Vec<asio::ChannelEntry> {
            names
                .iter()
                .map(|name| asio::ChannelEntry {
                    name: (*name).to_owned(),
                    ..Default::default()
                })
                .collect()
        };
        let one = named(&["Mic In"]);
        // A stereo USB microphone through a generic driver with one input.
        assert_eq!(
            asio_inputs(
                "Microphone (Yeti Stereo Microphone)",
                "Generic ASIO",
                &one,
                2,
                InputChannels::Stereo,
                true
            ),
            Ok(vec![0])
        );
        // The device's own driver must have every channel the endpoint has.
        assert!(
            asio_inputs(
                "Microphone (Yeti Stereo Microphone)",
                "Generic ASIO",
                &one,
                2,
                InputChannels::Stereo,
                false
            )
            .is_err()
        );
        let two = named(&["In 1", "In 2"]);
        // A label naming an input the chosen driver lacks starts at its first.
        assert_eq!(
            asio_inputs(
                "Mic | Line 3/4 (Audient EVO8)",
                "Generic ASIO",
                &two,
                2,
                InputChannels::Stereo,
                true
            ),
            Ok(vec![0, 1])
        );
        // Every channel opens, so the mode can change live.
        for channels in [
            InputChannels::Single(1),
            InputChannels::Mix,
            InputChannels::Single(0),
        ] {
            assert_eq!(
                asio_inputs(
                    "Microphone (Realtek(R) Audio)",
                    "Generic ASIO",
                    &two,
                    2,
                    channels,
                    true
                ),
                Ok(vec![0, 1])
            );
        }
        assert!(
            asio_inputs(
                "Microphone (Realtek(R) Audio)",
                "Generic ASIO",
                &two,
                2,
                InputChannels::Single(2),
                true
            )
            .is_err()
        );
        // The Yeti's second channel is not on the generic driver: Windows serves it.
        assert!(
            asio_inputs(
                "Microphone (Yeti Stereo Microphone)",
                "Generic ASIO",
                &one,
                2,
                InputChannels::Single(1),
                true
            )
            .is_err()
        );
        assert!(
            asio_inputs(
                "Microphone",
                "Generic ASIO",
                &[],
                2,
                InputChannels::Stereo,
                true
            )
            .is_err()
        );
    }

    #[test]
    fn a_goxlr_records_the_mic_and_not_its_stream_mix() {
        let named = |names: &[&str]| -> Vec<asio::ChannelEntry> {
            names
                .iter()
                .map(|name| asio::ChannelEntry {
                    name: (*name).to_owned(),
                    ..Default::default()
                })
                .collect()
        };
        const MIC: &str = "Chat Mic (TC-HELICON GoXLR)";
        const DRIVER: &str = "GoXLR ASIO Driver";
        let record = |name: &str, driver: &str, inputs: &[&str]| {
            asio_inputs(name, driver, &named(inputs), 2, InputChannels::Stereo, true)
        };
        let plain = ["Channel 1", "Channel 2", "Channel 3", "Channel 4"];
        assert_eq!(record(MIC, DRIVER, &plain), Ok(vec![2, 3]));
        // Names that say where it is count first.
        let telling = ["Chat Mic L", "Chat Mic R", "Mix L", "Mix R"];
        assert_eq!(record(MIC, DRIVER, &telling), Ok(vec![0, 1]));
        // Anything else would be the stream mix, so Windows serves the mic.
        assert!(record(MIC, DRIVER, &plain[..2]).is_err());
        assert!(record("My voice (TC-HELICON GoXLR)", DRIVER, &plain).is_err());
        // A general driver that was given only the mic has nothing else.
        assert_eq!(record(MIC, "FlexASIO", &plain[..2]), Ok(vec![0, 1]));
    }

    #[test]
    fn a_chosen_driver_is_found_by_name_ignoring_case() {
        let drivers = [asio::DriverEntry {
            name: "ASIO4ALL v2".into(),
            clsid: String::new(),
        }];
        assert!(find_driver(&drivers, "asio4all v2").is_some());
        assert!(find_driver(&drivers, " ASIO4ALL v2 ").is_some());
        assert!(find_driver(&drivers, "FlexASIO").is_none());
    }

    fn test_shared() -> Shared {
        Shared::new(1.0, false)
    }

    /// A render side driven by hand, without devices or clocks.
    struct RenderReplay {
        cycle: RenderCycle,
        capture: Feed,
        shared: Shared,
        channels: usize,
    }

    impl RenderReplay {
        fn new(plan: BufferPlan, period: u32, capacity: u32, rate: u32, exclusive: bool) -> Self {
            let (capture, reader) = feed(rate.max(1_000)).unwrap();
            let start = RenderStart {
                feed: reader,
                plan,
                trace: None,
                cable: None,
            };
            Self {
                cycle: RenderCycle::new(start, capacity, period, rate, exclusive),
                capture,
                shared: test_shared(),
                channels: ENGINE_CHANNELS,
            }
        }

        /// Small numbers, so whole blocks can be compared.
        fn small(exclusive: bool) -> Self {
            let plan = BufferPlan {
                start_fill: TAPS as u32 + 8,
                headroom: 8,
                packet: 4,
                margin: 0,
            };
            Self::new(plan, 4, 4, 1_000, exclusive)
        }

        fn capture(&mut self, frames: u32) {
            let packet = vec![1.0; frames as usize * ENGINE_CHANNELS];
            self.capture.push(&packet, None, &self.shared);
        }

        fn wake_at(&mut self, wake: Wake, padding: u32, clock: Option<PlayClock>) -> Vec<f32> {
            let mut output = Vec::new();
            let channels = self.channels;
            self.cycle
                .render(
                    wake,
                    padding,
                    || clock,
                    &self.shared,
                    |block| {
                        output = vec![f32::NAN; block.frames as usize * channels];
                        block.write(Some(&mut output), channels);
                        Ok::<(), std::convert::Infallible>(())
                    },
                )
                .unwrap();
            output
        }

        fn wake(&mut self, wake: Wake, padding: u32) -> Vec<f32> {
            self.wake_at(wake, padding, None)
        }

        fn count(&self, counter: impl Fn(&Shared) -> &AtomicU64) -> u64 {
            counter(&self.shared).load(Ordering::Relaxed)
        }
    }

    const FADE_IN: [f32; 8] = [0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0];

    fn close(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
        }
    }

    #[test]
    fn an_endpoint_starts_at_the_asio_input_of_the_same_name() {
        let inputs = |names: &[&str]| -> Vec<asio::ChannelEntry> {
            names
                .iter()
                .map(|name| asio::ChannelEntry {
                    name: (*name).into(),
                    sample_type: 18,
                    group: 0,
                })
                .collect()
        };
        let evo8 = inputs(&[
            "Mic | Line | Instrument 1",
            "Mic | Line 2",
            "Mic | Line 3",
            "Mic | Line 4",
            "Loop-back 1 (L)",
            "Loop-back 2 (R)",
        ]);
        assert_eq!(first_channel("Mic | Line 1/2 (Audient EVO8)", &evo8), 0);
        assert_eq!(first_channel("Mic | Line 3/4 (Audient EVO8)", &evo8), 2);
        assert_eq!(first_channel("Mic | Line 4 (Audient EVO8)", &evo8), 3);
        assert_eq!(first_channel("Loop-back 1/2 (Audient EVO8)", &evo8), 4);
        assert_eq!(first_channel("Loop-back 2 (Audient EVO8)", &evo8), 5);
        let focusrite = inputs(&["Mic/Line/Inst 1", "Mic/Line/Inst 2"]);
        assert_eq!(
            first_channel("Analogue 1 + 2 (3- Focusrite USB Audio)", &focusrite),
            0
        );
    }

    #[test]
    fn the_plan_covers_one_packet_two_output_periods_and_late_wakes() {
        let plan = BufferPlan::new(&info(48_000, 480), &info(48_000, 480), None);
        assert_eq!(plan.start_fill, 480 + 960 + 240);
        assert_eq!((plan.headroom, plan.packet, plan.margin), (960, 480, 48));
        // Exclusive periods start far lower, and the slower side sets the headroom.
        let plan = BufferPlan::new(&info(48_000, 240), &info(48_000, 480), Some(2.0));
        assert_eq!(plan.start_fill, 240 + 960 + 240);
        assert_eq!((plan.headroom, plan.margin), (960, 96));
    }

    #[test]
    fn a_measured_delay_splits_into_parts_that_add_up_to_it() {
        let parts = DelayParts {
            input_ms: 3.0,
            output_ms: 1.5,
            margin_ms: 1.0,
            packet_ms: 10.0,
            cable: false,
            cable_measured: true,
        };
        let delay = PathDelay::split(12.0, true, parts);
        assert_eq!(
            (
                delay.input_ms,
                delay.margin_ms,
                delay.output_buffer_ms,
                delay.output_ms
            ),
            (3.0, 1.0, 6.5, 1.5)
        );
        assert!(delay.measured);
        assert!(
            !delay.cable_measured,
            "only a cable is measured on its other side"
        );
        let sum = delay.input_ms + delay.margin_ms + delay.output_buffer_ms + delay.output_ms;
        assert!((sum - delay.path_ms).abs() < 1e-4);
    }

    #[test]
    fn parts_never_add_up_to_more_than_the_delay() {
        // Measurements from different moments can overlap; the later parts give way.
        let parts = DelayParts {
            input_ms: 4.0,
            output_ms: 3.0,
            margin_ms: 2.0,
            cable: true,
            ..DelayParts::default()
        };
        let delay = PathDelay::split(6.0, true, parts);
        assert_eq!(
            (
                delay.input_ms,
                delay.output_ms,
                delay.margin_ms,
                delay.output_buffer_ms
            ),
            (4.0, 2.0, 0.0, 0.0)
        );
        assert!(delay.cable && !delay.cable_measured);
    }

    #[test]
    fn before_a_measurement_the_estimate_is_a_packet_plus_the_queue() {
        let parts = DelayParts {
            input_ms: 9.0,
            output_ms: 9.0,
            margin_ms: 1.0,
            packet_ms: 10.0,
            cable: true,
            cable_measured: true,
        };
        let delay = PathDelay::split(25.0, false, parts);
        assert!(!delay.measured);
        assert_eq!(
            (
                delay.input_ms,
                delay.margin_ms,
                delay.output_buffer_ms,
                delay.output_ms
            ),
            (10.0, 0.0, 15.0, 0.0)
        );
        assert!(delay.cable_measured);
    }

    #[test]
    fn the_margin_in_frames_follows_the_rate_and_the_limits() {
        assert_eq!(margin_frames(48_000, None), 48);
        assert_eq!(margin_frames(44_100, Some(2.0)), 88);
        assert_eq!(margin_frames(48_000, Some(500.0)), 2400);
        assert_eq!(margin_frames(48_000, Some(-1.0)), 0);
    }

    #[test]
    fn audio_that_piled_up_before_playback_starts_is_discarded_not_played_late() {
        // Capture starts first, so a backlog is waiting. It used to be played
        // and then worked off for half a minute.
        let plan = BufferPlan::new(&info(48_000, 480), &info(48_000, 480), None);
        let mut replay = RenderReplay::new(plan, 480, 1056, 48_000, false);
        replay.capture(9600);
        let first = replay.wake(Wake::Endpoint, 0);
        assert_eq!(first.len(), 1056 * ENGINE_CHANNELS);
        let left = replay.cycle.feed.samples.slots() / ENGINE_CHANNELS;
        assert_eq!(left, 1680 - 1056);
        assert_eq!(
            replay.count(|s| &s.dropped_frames),
            0,
            "nothing was heard yet"
        );
        assert_eq!(replay.count(|s| &s.underruns), 0);
    }

    #[test]
    fn new_audio_goes_to_the_endpoint_on_arrival_not_at_its_next_period() {
        let plan = BufferPlan::new(&info(48_000, 480), &info(48_000, 480), None);
        let mut replay = RenderReplay::new(plan, 480, 1056, 48_000, false);
        replay.capture(1680);
        replay.wake(Wake::Endpoint, 0);
        // The endpoint took a period: refilled from what the ring still had.
        assert_eq!(
            replay.wake(Wake::Endpoint, 576).len(),
            480 * ENGINE_CHANNELS
        );
        let pulled = replay.wake(Wake::Endpoint, 576);
        let short = pulled.len() / ENGINE_CHANNELS;
        assert!(short < 480, "the ring has run low: {short}");
        replay.capture(480);
        let pushed = replay.wake(Wake::Data, 576 + short as u32);
        assert_eq!(pushed.len() / ENGINE_CHANNELS, 480 - short);
        assert!(pushed.iter().all(|&v| v > 0.99));
        assert_eq!(replay.count(|s| &s.underruns), 0);
    }

    /// Runs 60 s against a shared device. `capture` and `take` say how many
    /// frames arrive before, and are taken at, each callback.
    fn run_shared(
        period: u32,
        capture: impl Fn(u32) -> u32,
        take: impl Fn(u32) -> u32,
    ) -> (u64, u64) {
        let plan = BufferPlan::new(&info(48_000, period), &info(48_000, period), None);
        let capacity = 2 * period + 96;
        let mut replay = RenderReplay::new(plan, period, capacity, 48_000, false);
        replay.capture(plan.start_fill);
        let mut padding = (replay.wake(Wake::Endpoint, 0).len() / ENGINE_CHANNELS) as u32;
        for callback in 0..6000 {
            let arrived = capture(callback);
            if arrived > 0 {
                replay.capture(arrived);
                let output = replay.wake(Wake::Data, padding);
                padding += (output.len() / ENGINE_CHANNELS) as u32;
            }
            padding = padding.saturating_sub(take(callback));
            let output = replay.wake(Wake::Endpoint, padding);
            assert!(output.iter().all(|&v| v > 0.0), "callback {callback}");
            padding += (output.len() / ENGINE_CHANNELS) as u32;
        }
        (
            replay.count(|s| &s.underruns),
            replay.count(|s| &s.dropped_frames),
        )
    }

    #[test]
    fn an_endpoint_that_takes_two_periods_at_once_is_kept_fed() {
        // Steam's cable does this about once a second.
        let result = run_shared(
            480,
            |_| 480,
            |callback| match callback % 100 {
                30 => 960,
                31 => 0,
                _ => 480,
            },
        );
        assert_eq!(result, (0, 0));
    }

    #[test]
    fn a_capture_packet_that_arrives_one_period_late_is_ridden_out() {
        for period in [480, 144] {
            let result = run_shared(
                period,
                |callback| match callback % 100 {
                    90 => 0,
                    91 => 2 * period,
                    _ => period,
                },
                |_| period,
            );
            assert_eq!(result, (0, 0), "{period}");
        }
    }

    #[test]
    fn running_out_is_counted_and_playback_refills_before_fading_back_in() {
        let mut replay = RenderReplay::small(true);
        assert_eq!(
            replay.wake(Wake::Endpoint, 0),
            [0.0; 8],
            "silence until filled"
        );
        assert_eq!(replay.count(|s| &s.underruns), 0);
        replay.capture(TAPS as u32 + 8);
        close(&replay.wake(Wake::Endpoint, 0), &FADE_IN);
        close(&replay.wake(Wake::Endpoint, 0), &[1.0; 8]);

        assert_eq!(replay.wake(Wake::Endpoint, 0), [0.0; 8]);
        assert_eq!(replay.count(|s| &s.underruns), 1);
        assert_eq!(replay.count(|s| &s.underrun_frames), 4);
        assert_eq!(replay.count(|s| &s.render_frames), 8);

        // The next start needs more than the first one did.
        replay.capture(8);
        assert_eq!(replay.wake(Wake::Endpoint, 0), [0.0; 8]);
        replay.capture(4);
        close(&replay.wake(Wake::Endpoint, 0), &FADE_IN);
        assert_eq!(replay.count(|s| &s.underruns), 1, "one gap counts once");
    }

    #[test]
    fn a_shared_endpoint_that_comes_up_short_counts_only_the_missing_frames() {
        let plan = BufferPlan::new(&info(48_000, 480), &info(48_000, 480), None);
        let mut replay = RenderReplay::new(plan, 480, 1056, 48_000, false);
        replay.capture(1680);
        replay.wake(Wake::Endpoint, 0);
        let queued = replay.cycle.queued;
        assert_eq!(queued, 1056);
        // 1056 frames are two whole periods and 96 frames of a third.
        replay.wake(Wake::Endpoint, 0);
        assert_eq!(replay.count(|s| &s.underruns), 1);
        assert_eq!(replay.count(|s| &s.underrun_frames), 480 - 96);
    }

    #[test]
    fn output_follows_the_gain_and_mute_with_ramps() {
        let mut replay = RenderReplay::small(true);
        let gain = &replay.shared.gain_bits;
        gain.store(0.8f32.to_bits(), Ordering::Relaxed);
        replay.capture(TAPS as u32 + 8);
        close(
            &replay.wake(Wake::Endpoint, 0),
            &FADE_IN.map(|sample| sample * 0.8),
        );
        replay.capture(16);
        close(&replay.wake(Wake::Endpoint, 0), &[0.8; 8]);
        replay.shared.muted.store(true, Ordering::Relaxed);
        close(
            &replay.wake(Wake::Endpoint, 0),
            &[0.6, 0.6, 0.4, 0.4, 0.2, 0.2, 0.0, 0.0],
        );
        assert_eq!(replay.wake(Wake::Endpoint, 0), [0.0; 8]);
    }

    #[test]
    fn a_mix_output_follows_yaps_mute_and_gain_and_its_own_mute() {
        let state = |shared: &Shared| {
            (
                shared.muted.load(Ordering::Relaxed),
                f32::from_bits(shared.gain_bits.load(Ordering::Relaxed)),
            )
        };
        let mix = Shared::new(1.0, true);
        // yap's mute silences the mix whatever the mix's own mute says.
        for (main, own, silent) in [
            (false, false, false),
            (true, false, true),
            (false, true, true),
            (true, true, true),
        ] {
            follow_main(&mix, &Shared::new(0.5, main), own);
            assert_eq!(state(&mix), (silent, 0.5), "yap {main}, mix {own}");
        }
    }

    /// The cable check compares what yap plays with what arrives on the
    /// cable's recording side. Muted, nothing arrives, so the meter must not
    /// be handed the sound either, or every check counts it as missed.
    #[test]
    fn a_muted_output_hands_the_cable_meter_silence() {
        let mut replay = RenderReplay::small(true);
        let (meter, mut reader) = cable_meter::meter_feed(1_000);
        replay.cycle.cable = Some(CableRender { meter: Some(meter) });
        replay.shared.muted.store(true, Ordering::Relaxed);
        replay.capture(TAPS as u32 + 16);
        replay.wake(Wake::Endpoint, 0);
        replay.wake(Wake::Endpoint, 0);
        let muted = reader.drain();
        assert!(!muted.is_empty(), "the meter was handed the output");
        assert!(muted.iter().all(|&sample| sample == 0.0), "{muted:?}");

        replay.shared.muted.store(false, Ordering::Relaxed);
        replay.capture(8);
        replay.wake(Wake::Endpoint, 0);
        assert_eq!(reader.drain(), [1.0; 4], "unmuted, it gets the sound");
    }

    #[test]
    fn boosted_output_preserves_the_waveform_instead_of_clipping() {
        let shared = Shared::new(2.0, false);
        let mut last_gain = 2.0;
        let mut limiter = OutputLimiter::new(48_000);
        let mut input = [0.0; 480 * ENGINE_CHANNELS];
        for (index, frame) in input
            .as_chunks_mut::<ENGINE_CHANNELS>()
            .0
            .iter_mut()
            .enumerate()
        {
            let sample = 0.75 * (index as f32 * std::f32::consts::TAU / 48.0).sin();
            *frame = [sample, sample * -0.5];
        }
        let mut rendered = [0.0; 480 * ENGINE_CHANNELS];
        for _ in 0..4 {
            RenderBlock {
                frames: 480,
                stereo: &input,
                last_gain: &mut last_gain,
                limiter: &mut limiter,
                shared: &shared,
            }
            .write(Some(&mut rendered), ENGINE_CHANNELS);
        }

        let peak = rendered
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        let mut pcm = [0; 480 * ENGINE_CHANNELS * 2];
        SampleFormat::Int16.write(&rendered, &mut pcm);
        SampleFormat::Int16.read(&pcm, &mut rendered);
        let error = rendered
            .iter()
            .zip(input)
            .map(|(out, dry)| (out - dry / 0.75).powi(2))
            .sum::<f32>();
        let power = input
            .iter()
            .map(|sample| (sample / 0.75).powi(2))
            .sum::<f32>();
        let error_db = 10.0 * (error / power).log10();
        assert!(
            peak <= 1.0 && error_db < -55.0,
            "peak {peak:.3}, PCM error {error_db:.1} dB"
        );
    }

    #[test]
    fn exclusive_24_bit_samples_in_a_32_bit_container_round_to_the_valid_bits() {
        let format = EXCLUSIVE_LAYOUTS
            .iter()
            .find(|(sample, bits, _)| sample.bytes() == 4 && *bits == 24)
            .unwrap()
            .0;
        let step = 1.0 / 8_388_608.0;
        let mut bytes = [0; 8];
        format.write(&[0.75 * step, -0.75 * step], &mut bytes);
        assert_eq!(bytes, [0, 1, 0, 0, 0, 255, 255, 255]);
        let mut samples = [0.0; 2];
        format.read(&bytes, &mut samples);
        assert_eq!(samples, [step, -step]);
    }

    #[test]
    fn a_missing_endpoint_buffer_makes_the_next_audio_fade_in() {
        let mut replay = RenderReplay::small(true);
        replay.capture(TAPS as u32 + 8);
        replay.wake(Wake::Endpoint, 0);
        replay.capture(16);
        replay
            .cycle
            .render(
                Wake::Endpoint,
                0,
                || None,
                &replay.shared,
                |block| {
                    block.write(None, ENGINE_CHANNELS);
                    Ok::<(), std::convert::Infallible>(())
                },
            )
            .unwrap();
        close(&replay.wake(Wake::Endpoint, 0), &FADE_IN);
    }

    #[test]
    fn a_wider_endpoint_gets_stereo_in_its_first_two_channels() {
        let mut replay = RenderReplay::small(true);
        replay.channels = 6;
        replay.capture(TAPS as u32 + 16);
        replay.wake(Wake::Endpoint, 0);
        let output = replay.wake(Wake::Endpoint, 0);
        assert_eq!(output.len(), 4 * 6);
        for frame in output.as_chunks::<6>().0 {
            close(frame, &[1.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn a_failed_submit_is_reported_and_leaves_the_counters_alone() {
        let mut replay = RenderReplay::small(true);
        replay.capture(TAPS as u32 + 8);
        replay.wake(Wake::Endpoint, 0);
        let before = replay.count(|s| &s.render_frames);
        let result = replay.cycle.render(
            Wake::Endpoint,
            0,
            || None,
            &replay.shared,
            |_| Err("device lost"),
        );
        assert_eq!(result, Err("device lost"));
        assert_eq!(replay.count(|s| &s.render_frames), before);
    }

    /// A capture device and a shared output device on their own clocks.
    /// Returns the delay shown each second and the underruns and drops.
    /// `stall` is when the output device stops taking audio, and for how long,
    /// in seconds.
    fn run_clocked(
        seconds: u32,
        output_ppm: f64,
        stall: Option<(f64, f64)>,
    ) -> (Vec<f32>, u64, u64) {
        run_clocked_on(seconds, output_ppm, stall, None)
    }

    /// An output that is a virtual cable: its clock reads `late_ms` behind,
    /// and the meter reports `reading` (milliseconds) at a second, if given.
    struct ClockedCable {
        late_ms: f64,
        reading: Option<(u32, f32)>,
    }

    fn run_clocked_on(
        seconds: u32,
        output_ppm: f64,
        stall: Option<(f64, f64)>,
        cable: Option<ClockedCable>,
    ) -> (Vec<f32>, u64, u64) {
        const PERIOD: u32 = 480;
        let plan = BufferPlan::new(&info(48_000, PERIOD), &info(48_000, PERIOD), None);
        let mut replay = RenderReplay::new(plan, PERIOD, 1056, 48_000, false);
        if cable.is_some() {
            replay.cycle.cable = Some(CableRender { meter: None });
        }
        let late = cable.as_ref().map_or(0.0, |cable| cable.late_ms * 48.0);
        let reading = cable.and_then(|cable| cable.reading);
        let packet = vec![0.5; PERIOD as usize * ENGINE_CHANNELS];
        let capture_step = 100_000.0;
        let output_step = capture_step / (1.0 + output_ppm / 1e6);
        let (mut next_capture, mut next_output) = (capture_step, capture_step * 1.3);
        let (mut padding, mut played) = (0u32, 0u64);
        let mut shown = Vec::new();
        let mut skipped = false;
        let end = f64::from(seconds) * 1e7;
        while next_capture.min(next_output) < end {
            if next_capture <= next_output {
                // A packet is delivered once it is full; its stamp is its start.
                let stamp = (next_capture - capture_step) as u64;
                let shared = &replay.shared;
                let now = next_capture as u64;
                replay.capture.push(&packet, Some((stamp, now)), shared);
                let output = replay.wake(Wake::Data, padding);
                padding += (output.len() / ENGINE_CHANNELS) as u32;
                next_capture += capture_step;
                if (next_capture as u64).is_multiple_of(10_000_000) {
                    let bits = replay.shared.delay_bits.load(Ordering::Relaxed);
                    shown.push(f32::from_bits(bits));
                    if let Some((_, ms)) = reading.filter(|&(at, _)| at as usize == shown.len()) {
                        replay
                            .shared
                            .cable_reading_bits
                            .store(ms.to_bits(), Ordering::Relaxed);
                    }
                }
            } else {
                let now = next_output;
                next_output += output_step;
                if let Some((_, length)) = stall.filter(|&(at, _)| now > at * 1e7 && !skipped) {
                    next_output += length * 1e7;
                    skipped = true;
                }
                let taken = padding.min(PERIOD);
                padding -= taken;
                // What it takes now starts playing now. Only what it took
                // before has been played.
                let clock = PlayClock {
                    played: played as f64 - late,
                    time: now as u64,
                };
                played += u64::from(taken);
                let output = replay.wake_at(Wake::Endpoint, padding, Some(clock));
                assert!(output.iter().all(|v| *v >= 0.0 && *v < 0.51));
                padding += (output.len() / ENGINE_CHANNELS) as u32;
            }
        }
        (
            shown,
            replay.count(|s| &s.underruns),
            replay.count(|s| &s.dropped_frames),
        )
    }

    #[test]
    fn the_delay_settles_without_gaps_whichever_clock_is_faster() {
        for ppm in [-120.0, 0.0, 120.0] {
            let (shown, underruns, dropped) = run_clocked(240, ppm, None);
            let (early, late) = (shown[3], shown[shown.len() - 1]);
            assert_eq!((underruns, dropped), (0, 0), "{ppm} ppm");
            // A packet takes 10 ms to fill, and one that just misses a take
            // waits 10 ms for the next. The clocks drift into that alignment
            // sooner or later, so it is covered from the start.
            assert!((20.0..24.0).contains(&late), "{ppm} ppm: {late} ms");
            assert!(late < early, "{ppm} ppm: {early} -> {late} ms");
        }
    }

    #[test]
    fn a_cable_shows_its_delay_whatever_its_clock_says() {
        let honest = run_clocked(60, 40.0, None).0;
        for late_ms in [-8.0, 0.0, 17.0] {
            let cable = ClockedCable {
                late_ms,
                reading: None,
            };
            let (shown, underruns, _) = run_clocked_on(60, 40.0, None, Some(cable));
            assert_eq!(underruns, 0, "{late_ms} ms late");
            for second in [10, 30, 59] {
                // This output passes audio on as it takes it, a period at a
                // time, like a cable, so its true delay is the estimate.
                let (true_delay, shown) = (honest[second], shown[second]);
                assert!(
                    (shown - true_delay).abs() < 1.0,
                    "{late_ms} ms late, {second} s: {shown} ms, truly {true_delay} ms"
                );
            }
        }
    }

    #[test]
    fn a_measured_cable_delay_corrects_the_estimate_from_then_on() {
        let honest = run_clocked(60, 40.0, None).0;
        // Reported right after the 20th second is shown.
        let measured = honest[19] + 5.0;
        let cable = ClockedCable {
            late_ms: 17.0,
            reading: Some((20, measured)),
        };
        let (shown, _, _) = run_clocked_on(60, 40.0, None, Some(cable));
        assert!((shown[15] - honest[15]).abs() < 1.0, "{} ms", shown[15]);
        for second in [25, 59] {
            let expected = honest[second] + 5.0;
            assert!(
                (shown[second] - expected).abs() < 1.0,
                "{second} s: {} ms, expected {expected} ms",
                shown[second]
            );
        }
    }

    #[test]
    fn a_backlog_left_by_a_stalled_output_is_skipped_within_a_second() {
        let (shown, underruns, dropped) = run_clocked(60, 40.0, Some((30.0, 0.1)));
        let (before, after, settled) = (shown[28], shown[33], shown[50]);
        assert_eq!(underruns, 0);
        assert!(after < before + 20.0, "{before} -> {after} ms");
        assert!(settled < before + 11.0, "{before} -> {settled} ms");
        assert!((3000..6000).contains(&dropped), "{dropped} frames");
    }

    #[test]
    fn a_backlog_from_a_stall_while_playback_settles_is_skipped_too() {
        // Under heavy load the output can stall before the pacing has taken
        // its first measurement. That backlog must not become the target.
        let quiet = run_clocked(60, 40.0, None).0;
        for (at, length) in [(0.3, 0.5), (0.9, 0.25)] {
            let (shown, underruns, dropped) = run_clocked(60, 40.0, Some((at, length)));
            assert_eq!(underruns, 0, "stall at {at} s");
            assert!(dropped > 0, "stall at {at} s");
            // At most the start allowance above a quiet start, then the same.
            assert!(
                shown[5] < quiet[5] + 70.0,
                "stall at {at} s: {} ms",
                shown[5]
            );
            assert!(
                shown[55] < quiet[55] + 5.0,
                "stall at {at} s: {} ms",
                shown[55]
            );
        }
    }

    #[test]
    fn a_skip_is_crossfaded_and_survives_overlapping_reads() {
        let splice: Vec<f32> = vec![1.0; 10 * ENGINE_CHANNELS];
        let mut at = Some(100);
        let mut whole = vec![0.0; 10 * ENGINE_CHANNELS];
        blend_splice(&splice, &mut at, 100, &mut whole);
        let steps: Vec<f32> = whole.as_chunks::<2>().0.iter().map(|f| f[0]).collect();
        assert!(steps[0] > 0.9 && steps[9] < 0.1);
        assert!(steps.windows(2).all(|pair| pair[1] < pair[0]));
        // Frames read again for the interpolator get the same blend.
        let mut again = vec![0.0; 10 * ENGINE_CHANNELS];
        blend_splice(&splice, &mut at, 104, &mut again);
        close(&again[..12], &whole[8..]);
        assert!(again[12..].iter().all(|&v| v == 0.0));
        blend_splice(&splice, &mut at, 110, &mut again);
        assert_eq!(at, None);
    }

    #[test]
    fn frames_that_do_not_fit_the_ring_are_dropped_and_counted() {
        let shared = test_shared();
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(4);
        let input = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        assert_eq!(push_frames(&mut producer, &input, &shared), 2);
        assert_eq!(shared.dropped_frames.load(Ordering::Relaxed), 1);
        let kept: Vec<f32> = std::iter::from_fn(|| consumer.pop().ok()).collect();
        assert_eq!(kept, input[..4]);
    }

    #[test]
    fn frames_wrap_around_the_ring_intact() {
        let shared = test_shared();
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(6);
        push_frames(&mut producer, &[1.0, 1.0, 2.0, 2.0], &shared);
        consumer.read_chunk(4).unwrap().commit_all();
        push_frames(&mut producer, &[3.0, 3.0, 4.0, 4.0], &shared);
        let all: Vec<f32> = std::iter::from_fn(|| consumer.pop().ok()).collect();
        assert_eq!(all, [3.0, 3.0, 4.0, 4.0]);
        assert_eq!(shared.dropped_frames.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_cable_known_to_take_ten_milliseconds_is_not_tried_shorter() {
        assert_eq!(periods(30_000, true).collect::<Vec<_>>(), [100_000]);
        assert_eq!(periods(200_000, true).collect::<Vec<_>>(), [200_000]);
        assert_eq!(periods(30_000, false).count(), 2);
    }

    #[test]
    fn exclusive_periods_clamp_and_deduplicate() {
        assert_eq!(
            exclusive_periods(30_000).collect::<Vec<_>>(),
            vec![50_000, 100_000]
        );
        assert_eq!(
            exclusive_periods(50_000).collect::<Vec<_>>(),
            vec![50_000, 100_000]
        );
        assert_eq!(
            exclusive_periods(100_000).collect::<Vec<_>>(),
            vec![100_000]
        );
        assert_eq!(
            exclusive_periods(200_000).collect::<Vec<_>>(),
            vec![200_000]
        );
    }

    #[test]
    fn render_open_mode_restricts_auto_cable_exclusive_to_selected_mic_outputs() {
        let mut config = PassthroughConfig {
            chain: ChainConfig::default(),
            capture_device: None,
            loopback: false,
            render_device: Some("cable".into()),
            input_channels: InputChannels::Stereo,
            low_latency: true,
            exclusive_capture: false,
            exclusive_render: false,
            asio: true,
            asio_driver: None,
            asio_long_buffer: false,
            direct_monitor: None,
            asio_buffer: Default::default(),
            margin_ms: Some(1.0),
            cable_delay: CableDelay::Estimate,
            gain: 1.0,
            muted: false,
        };
        assert_eq!(
            render_open_mode(&config, true),
            OpenMode {
                low_latency: true,
                exclusive: false,
                prefer_exclusive_cable: true,
                asio: false,
                loopback: false,
            }
        );
        // Custom preset keeps shared mode when exclusive_render is off.
        assert!(!render_open_mode(&config, false).prefer_exclusive_cable);
        // Following Windows default output never triggers auto exclusive cable.
        config.render_device = None;
        assert!(!render_open_mode(&config, true).prefer_exclusive_cable);
        // Loopback (headphone path) never uses exclusive render or cable preference.
        config.render_device = Some("headphones".into());
        config.loopback = true;
        config.exclusive_render = true;
        let loopback = render_open_mode(&config, true);
        assert!(!loopback.exclusive && !loopback.prefer_exclusive_cable);
    }

    #[test]
    fn a_traced_stream_reports_each_refill() {
        let (trace, mut traced) = RingBuffer::new(4);
        let mut replay = RenderReplay::small(true);
        replay.cycle.trace = Some(trace);
        replay.wake(Wake::Endpoint, 0);
        replay.capture(TAPS as u32 + 8);
        replay.wake(Wake::Endpoint, 0);
        let waiting = traced.pop().unwrap();
        assert_eq!(
            (waiting.want, waiting.played, waiting.primed),
            (4, 0, false)
        );
        let playing = traced.pop().unwrap();
        assert_eq!((playing.want, playing.played, playing.primed), (4, 4, true));
        assert!(playing.needed as usize >= 4 + TAPS);
        assert!(traced.pop().is_err());
    }
}
