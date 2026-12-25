//! Stability harness: runs the live capture-to-render path for a fixed time
//! on selected or default endpoints and reports what happened. This is the tool behind
//! the "N-minute soak with zero dropouts" milestone criteria. With `--monitor`
//! it also attaches the shared monitor tap, so the cost of the fan-out can be
//! compared against a run without it (`bench/monitor-cost.ps1`).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use micchain_core::cable::CableDelay;
use micchain_core::dsp::InputChannels;
use micchain_core::passthrough::{
    MonitorStats, Passthrough, PassthroughConfig, PassthroughInfo, PassthroughStats, RenderTrace,
    StreamInfo,
};
use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HLOCAL, LocalFree};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, GetThreadDescription, GetThreadTimes,
    OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::WindowsProgramming::QueryThreadCycleTime;

#[derive(Debug, Clone)]
pub struct SoakOptions {
    pub duration: Duration,
    /// Play the microphone through the output device. Off by default so an
    /// unattended run cannot cause feedback through speakers.
    pub audible: bool,
    pub low_latency: bool,
    pub exclusive_capture: bool,
    pub exclusive_render: bool,
    /// Use the input device's ASIO driver when it has one.
    pub asio: bool,
    /// Record through this registered ASIO driver instead.
    pub asio_driver: Option<String>,
    /// Use ASIO even when its buffer adds delay.
    pub asio_long_buffer: bool,
    pub asio_buffer: micchain_core::asio::BufferChoice,
    /// Reserve beyond the worst case seen; `None` is what the app uses.
    pub margin_ms: Option<f32>,
    /// How the delay to a virtual cable is worked out. Measuring needs sound
    /// on the cable, so it only works with `audible`.
    pub cable_delay: CableDelay,
    pub capture_device: Option<String>,
    pub render_device: Option<String>,
    pub input_channels: InputChannels,
    pub trace_render: bool,
    /// Attach the monitor tap: `Some(None)` uses the default playback device.
    /// It plays at zero gain unless `audible` is set.
    pub monitor: Option<Option<String>>,
    /// Play that monitor, a chosen device, through the input's ASIO driver.
    pub direct: bool,
}

/// The monitor output of a soak run.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorReport {
    pub stream: StreamInfo,
    pub gain: f32,
    pub stats: Option<MonitorStats>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoakReport {
    pub seconds: f64,
    pub engine_version: &'static str,
    /// Process CPU from before the streams opened to the end.
    pub cpu_seconds: Option<f64>,
    /// Process CPU from after start-up (and monitor attach) to the end.
    pub steady_cpu_seconds: Option<f64>,
    pub audible: bool,
    pub streams: PassthroughInfo,
    pub stats: PassthroughStats,
    /// Highest input peak seen at any sample point, linear.
    pub max_input_peak: f32,
    pub min_buffered_frames: u32,
    pub max_buffered_frames: u32,
    pub max_latency_ms: f32,
    /// Average frames in the output's Windows buffer, after the first moments.
    pub mean_render_padding_frames: f64,
    /// The latency at the end of each second.
    pub latency_series_ms: Vec<f32>,
    /// The same for the monitor, when there is one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub monitor_latency_series_ms: Vec<f32>,
    /// Second in which each underrun was noticed.
    pub underrun_seconds: Vec<u32>,
    /// Message from the stream if it died before the time was up.
    pub failure: Option<String>,
    /// `true` when the run lasted its full time with no gaps of any kind.
    pub clean: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<MonitorReport>,
    /// CPU per stream thread from after start-up (and monitor attach) to the end.
    pub threads: Vec<ThreadCpu>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub render_trace: Vec<RenderTrace>,
}

pub fn run(options: &SoakOptions) -> Result<SoakReport, String> {
    if options.duration.is_zero() {
        return Err("the soak duration must be greater than zero".into());
    }
    let cpu_before = process_cpu_seconds();
    let failed = Arc::new(AtomicBool::new(false));
    let failure = Arc::new(std::sync::Mutex::new(None::<String>));
    let (mut passthrough, mut trace) = {
        let failed = Arc::clone(&failed);
        let failure = Arc::clone(&failure);
        let config = PassthroughConfig {
            chain: Default::default(),
            capture_device: options.capture_device.clone(),
            render_device: options.render_device.clone(),
            loopback: false,
            input_channels: options.input_channels,
            low_latency: options.low_latency,
            exclusive_capture: options.exclusive_capture,
            exclusive_render: options.exclusive_render,
            asio: options.asio,
            asio_driver: options.asio_driver.clone(),
            asio_long_buffer: options.asio_long_buffer,
            direct_monitor: options.monitor.clone().flatten().filter(|_| options.direct),
            asio_buffer: options.asio_buffer,
            margin_ms: options.margin_ms,
            cable_delay: options.cable_delay,
            gain: 1.0,
            muted: !options.audible,
        };
        let on_failure = move |error: micchain_core::passthrough::AudioError| {
            *failure.lock().unwrap() = Some(error.to_string());
            failed.store(true, Ordering::Relaxed);
        };
        if options.trace_render {
            let (path, trace) =
                Passthrough::start_traced(config, on_failure).map_err(|e| e.to_string())?;
            (path, Some(trace))
        } else {
            (
                Passthrough::start(config, on_failure).map_err(|e| e.to_string())?,
                None,
            )
        }
    };
    let mut render_trace = Vec::new();

    let monitor_gain = if options.audible { 1.0 } else { 0.0 };
    let monitor_stream = match &options.monitor {
        Some(device) => {
            if options.direct {
                let refused = passthrough.info().capture.direct_refused.clone();
                passthrough
                    .attach_direct_monitor(monitor_gain)
                    .map_err(|e| refused.unwrap_or_else(|| e.to_string()))
            } else {
                passthrough
                    .attach_monitor(device.as_deref(), monitor_gain)
                    .map_err(|e| e.to_string())
            }
            .map_err(|e| format!("the monitor could not be attached: {e}"))?;
            passthrough.monitor_info().cloned()
        }
        None => None,
    };
    // Steady-state cost: measured from here, after every stream is running.
    let steady_cpu_before = process_cpu_seconds();
    let threads_before = sample_stream_threads();

    let started = Instant::now();
    let (mut max_input_peak, mut max_latency_ms) = (0.0f32, 0.0f32);
    let (mut min_buffered, mut max_buffered) = (u32::MAX, 0u32);
    let (mut padding_sum, mut padding_count) = (0u64, 0u64);
    let mut stats = passthrough.stats();
    let (mut latency_series, mut monitor_series) = (Vec::new(), Vec::new());
    let (mut underrun_seconds, mut underruns_seen) = (Vec::new(), 0);
    // Skip the first moments while the path primes, so the buffer range
    // reflects steady state.
    let settle = Duration::from_millis(500).min(options.duration / 2);
    while started.elapsed() < options.duration && !failed.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
        stats = passthrough.stats();
        if let Some(trace) = &mut trace {
            while let Ok(sample) = trace.pop() {
                // Retain at most 100k samples even for an accidentally long run.
                if render_trace.len() < 100_000 {
                    render_trace.push(sample);
                }
            }
        }
        let second = started.elapsed().as_secs();
        if second > latency_series.len() as u64 {
            latency_series.push(stats.latency_ms);
            if let Some(monitor) = passthrough.monitor_stats() {
                monitor_series.push(monitor.latency_ms);
            }
        }
        for _ in underruns_seen..stats.underruns {
            underrun_seconds.push(second as u32);
        }
        underruns_seen = stats.underruns;
        max_input_peak = max_input_peak.max(stats.input_peak);
        if started.elapsed() >= settle {
            min_buffered = min_buffered.min(stats.buffered_frames);
            max_buffered = max_buffered.max(stats.buffered_frames);
            max_latency_ms = max_latency_ms.max(stats.latency_ms);
            padding_sum += u64::from(stats.render_padding_frames);
            padding_count += 1;
        }
    }

    let threads = thread_cpu(&threads_before, &sample_stream_threads());
    let steady_cpu_seconds = process_cpu_seconds()
        .zip(steady_cpu_before)
        .map(|(after, before)| after - before);
    let failure = failure.lock().unwrap().take();
    let monitor = monitor_stream.map(|stream| MonitorReport {
        stream,
        gain: monitor_gain,
        stats: passthrough.monitor_stats(),
    });
    let monitor_clean = monitor.as_ref().is_none_or(|monitor| {
        monitor.stats.as_ref().is_some_and(|stats| {
            !stats.failed
                && stats.render_frames > 0
                && stats.underruns == 0
                && stats.dropped_frames == 0
        })
    });
    let clean = failure.is_none()
        && stats.capture_glitches == 0
        && stats.dropped_frames == 0
        && stats.underruns == 0
        && stats.render_frames > 0
        && monitor_clean;
    Ok(SoakReport {
        seconds: started.elapsed().as_secs_f64(),
        engine_version: env!("CARGO_PKG_VERSION"),
        cpu_seconds: process_cpu_seconds()
            .zip(cpu_before)
            .map(|(after, before)| after - before),
        audible: options.audible,
        streams: passthrough.info().clone(),
        stats,
        max_input_peak,
        min_buffered_frames: if min_buffered == u32::MAX {
            0
        } else {
            min_buffered
        },
        max_buffered_frames: max_buffered,
        max_latency_ms,
        mean_render_padding_frames: padding_sum as f64 / padding_count.max(1) as f64,
        latency_series_ms: latency_series,
        monitor_latency_series_ms: monitor_series,
        underrun_seconds,
        failure,
        clean,
        monitor,
        threads,
        steady_cpu_seconds,
        render_trace,
    })
}

fn process_cpu_seconds() -> Option<f64> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: querying this process with four valid output pointers.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    Some((ticks(kernel) + ticks(user)) as f64 / 10_000_000.0)
}

/// CPU use of one named stream thread over the measured run.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCpu {
    pub name: String,
    /// Kernel + user time from `GetThreadTimes` (clock-tick accounting).
    pub cpu_seconds: f64,
    /// `QueryThreadCycleTime` delta: CPU cycles charged to the thread.
    pub cycles: u64,
}

#[derive(Clone, Copy)]
struct ThreadSample {
    cpu_seconds: f64,
    cycles: u64,
}

/// Samples every `micchain-*` thread of this process by thread ID.
fn sample_stream_threads() -> HashMap<u32, (String, ThreadSample)> {
    let mut samples = HashMap::new();
    // SAFETY: a thread snapshot of the system; entries are read with a sized
    // struct and every handle opened here is closed before returning.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return samples;
        };
        let process = GetCurrentProcessId();
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut more = Thread32First(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == process
                && let Ok(thread) =
                    OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID)
            {
                let name = GetThreadDescription(thread)
                    .ok()
                    .map(|text| {
                        let name = text.to_string().unwrap_or_default();
                        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
                        name
                    })
                    .unwrap_or_default();
                if name.starts_with("micchain-") {
                    let (mut created, mut exited, mut kernel, mut user) = (
                        FILETIME::default(),
                        FILETIME::default(),
                        FILETIME::default(),
                        FILETIME::default(),
                    );
                    let mut cycles = 0u64;
                    let _ = QueryThreadCycleTime(thread, &mut cycles);
                    if GetThreadTimes(thread, &mut created, &mut exited, &mut kernel, &mut user)
                        .is_ok()
                    {
                        let cpu_seconds = (ticks(kernel) + ticks(user)) as f64 / 10_000_000.0;
                        samples.insert(
                            entry.th32ThreadID,
                            (
                                name,
                                ThreadSample {
                                    cpu_seconds,
                                    cycles,
                                },
                            ),
                        );
                    }
                }
                let _ = CloseHandle(thread);
            }
            more = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    samples
}

/// Per-thread use between two samples; threads missing from `before` count
/// from zero, threads gone by `after` are not reported.
fn thread_cpu(
    before: &HashMap<u32, (String, ThreadSample)>,
    after: &HashMap<u32, (String, ThreadSample)>,
) -> Vec<ThreadCpu> {
    let mut threads: Vec<ThreadCpu> = after
        .iter()
        .map(|(id, (name, now))| {
            let then = before.get(id).map_or(
                ThreadSample {
                    cpu_seconds: 0.0,
                    cycles: 0,
                },
                |(_, then)| *then,
            );
            ThreadCpu {
                name: name.clone(),
                cpu_seconds: now.cpu_seconds - then.cpu_seconds,
                cycles: now.cycles.saturating_sub(then.cycles),
            }
        })
        .collect();
    threads.sort_by(|a, b| a.name.cmp(&b.name));
    threads
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}
