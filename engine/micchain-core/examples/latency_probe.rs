//! Black-box audio route probe. It knows nothing about yap's internals, so it
//! measures any build the same way (see `bench/latency.ps1`).
//!
//! * `sessions ID` lists the sessions on an endpoint, one JSON line.
//! * `formats ID` reports shared and exclusive periods and exclusive formats.
//!   It only asks; it never opens an exclusive stream.
//! * `exclusive ID [--capture] [--period-ms N] [--seconds N]` opens an exclusive
//!   stream (playing silence, unless `--capture`) and checks that it really
//!   runs at its period and loses nothing. Some drivers advertise periods they
//!   do not keep. It interrupts every other app on that endpoint.
//! * `measure --reference ID --output ID [--loopback] [--seconds N]` records two
//!   endpoints at once with the device timestamps WASAPI gives each packet and
//!   cross-correlates them. The lag is the time between a sound reaching
//!   Windows at the reference endpoint and the same sound appearing at the
//!   output endpoint. `--loopback` taps a playback endpoint instead.
//!
//! * `cable PLAYBACK_ID RECORDING_ID [--seconds N]` plays a click every 200 ms
//!   into a virtual cable's playback endpoint and records its recording
//!   endpoint. It reports, for each click, when the playback endpoint's own
//!   clock says it was played, when the recording endpoint stamped it and when
//!   it could be read, which shows whether the cable's clock can be trusted.
//!   Only use it on a cable nobody else is listening to.
//!
//! Audio stays in memory and is dropped at exit; only lag figures are printed.
//! `measure` aborts (exit code 3) as soon as any other process has an active
//! session on a recording endpoint used as `--output`, because that process
//! would hear the test signal.
//!
//! Not covered: the converter and USB time before the driver stamps a packet,
//! and whatever the receiving app buffers after reading it.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, SPEAKER_FRONT_CENTER, SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT,
    WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    WaitForSingleObject,
};
use windows::core::{HSTRING, Interface, w};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Rate everything is compared at.
const RATE: f64 = 48_000.0;

fn device(id: &str) -> Result<IMMDevice> {
    // SAFETY: COM is initialized on every thread that calls this.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        Ok(devices.GetDevice(&HSTRING::from(id))?)
    }
}

/// `(process ID, active)` for every session on the endpoint except our own.
fn sessions(id: &str) -> Result<Vec<(u32, bool)>> {
    let mut found = Vec::new();
    // SAFETY: read-only session enumeration.
    unsafe {
        let manager: IAudioSessionManager2 = device(id)?.Activate(CLSCTX_ALL, None)?;
        let list = manager.GetSessionEnumerator()?;
        for index in 0..list.GetCount()? {
            let session = list.GetSession(index)?;
            let pid = session
                .cast::<IAudioSessionControl2>()?
                .GetProcessId()
                .unwrap_or(0);
            if pid != std::process::id() {
                found.push((pid, session.GetState()? == AudioSessionStateActive));
            }
        }
    }
    Ok(found)
}

fn formats(id: &str) -> Result<serde_json::Value> {
    // SAFETY: capability queries only; no stream is initialized.
    unsafe {
        let client: IAudioClient = device(id)?.Activate(CLSCTX_ALL, None)?;
        let (mut default_hns, mut minimum_hns) = (0i64, 0i64);
        client.GetDevicePeriod(Some(&mut default_hns), Some(&mut minimum_hns))?;
        let mut exclusive = Vec::new();
        for rate in [44_100u32, 48_000, 96_000, 192_000] {
            for channels in [1u16, 2] {
                for (bits, valid, float) in [
                    (16u16, 16u16, false),
                    (24, 24, false),
                    (32, 24, false),
                    (32, 32, false),
                    (32, 32, true),
                ] {
                    let align = channels * bits / 8;
                    let format = WAVEFORMATEXTENSIBLE {
                        Format: WAVEFORMATEX {
                            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                            nChannels: channels,
                            nSamplesPerSec: rate,
                            nAvgBytesPerSec: rate * u32::from(align),
                            nBlockAlign: align,
                            wBitsPerSample: bits,
                            cbSize: 22,
                        },
                        Samples: WAVEFORMATEXTENSIBLE_0 {
                            wValidBitsPerSample: valid,
                        },
                        dwChannelMask: if channels == 1 {
                            SPEAKER_FRONT_CENTER
                        } else {
                            SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
                        },
                        SubFormat: if float {
                            KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
                        } else {
                            KSDATAFORMAT_SUBTYPE_PCM
                        },
                    };
                    let supported = client
                        .IsFormatSupported(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            (&raw const format).cast(),
                            None,
                        )
                        .is_ok();
                    if supported {
                        let kind = if float { "float" } else { "pcm" };
                        exclusive.push(format!("{rate}/{channels}ch/{kind}{valid}in{bits}"));
                    }
                }
            }
        }
        Ok(json!({
            "defaultPeriodMs": default_hns as f64 / 10_000.0,
            "minimumExclusivePeriodMs": minimum_hns as f64 / 10_000.0,
            "exclusiveFormats": exclusive,
        }))
    }
}

/// Runs an exclusive stream and reports how well it keeps its period.
fn exclusive(id: &str, capture: bool, period_ms: f64, seconds: u64) -> Result<serde_json::Value> {
    // SAFETY: a private exclusive stream on this thread; the event outlives it.
    unsafe {
        let device = device(id)?;
        let shared: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mix = shared.GetMixFormat()?;
        let (rate, channels) = ((*mix).nSamplesPerSec, (*mix).nChannels);
        CoTaskMemFree(Some(mix.cast()));
        let align = channels * 3;
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(align),
                nBlockAlign: align,
                wBitsPerSample: 24,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 24,
            },
            dwChannelMask: if channels == 1 {
                SPEAKER_FRONT_CENTER
            } else {
                SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
            },
            SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
        };
        let mut period = (period_ms * 10_000.0) as i64;
        let mut client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let open = |client: &IAudioClient, period: i64| {
            client.Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                period,
                period,
                (&raw const format).cast(),
                None,
            )
        };
        if let Err(error) = open(&client, period) {
            if error.code() != AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED {
                return Err(error.into());
            }
            let frames = client.GetBufferSize()?;
            period = (1e7 / f64::from(rate) * f64::from(frames)).round() as i64;
            client = device.Activate(CLSCTX_ALL, None)?;
            open(&client, period)?;
        }
        let frames = client.GetBufferSize()?;
        let event = CreateEventW(None, false, false, None)?;
        client.SetEventHandle(event)?;
        let mut task = 0;
        let mmcss = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task)?;
        let recorder: Option<IAudioCaptureClient> =
            capture.then(|| client.GetService()).transpose()?;
        let player: Option<IAudioRenderClient> =
            (!capture).then(|| client.GetService()).transpose()?;
        let clock: IAudioClock = client.GetService()?;
        let frequency = clock.GetFrequency()? as f64;
        let silence = |player: &IAudioRenderClient| -> windows::core::Result<()> {
            player.GetBuffer(frames)?;
            player.ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
        };
        if let Some(player) = &player {
            silence(player)?;
        }
        client.Start()?;
        let (mut gaps_ms, mut flagged, mut lost, mut jumps) = (Vec::new(), 0u32, 0i64, 0u32);
        let (mut total, mut expected, mut packets) = (0u64, None::<u64>, 0u64);
        let started = Instant::now();
        let mut last = started;
        while started.elapsed() < Duration::from_secs(seconds) {
            if WaitForSingleObject(event, 500).0 != 0 {
                break;
            }
            let now = Instant::now();
            gaps_ms.push((now - last).as_secs_f64() * 1000.0);
            last = now;
            if let Some(player) = &player {
                silence(player)?;
                total += u64::from(frames);
            }
            if let Some(recorder) = &recorder {
                while recorder.GetNextPacketSize()? > 0 {
                    let (mut data, mut count, mut flags, mut position) =
                        (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                    recorder.GetBuffer(
                        &mut data,
                        &mut count,
                        &mut flags,
                        Some(&mut position),
                        None,
                    )?;
                    if packets > 0 && flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                        flagged += 1;
                    }
                    if let Some(expected) = expected
                        && position != expected
                    {
                        jumps += 1;
                        lost += position as i64 - expected as i64;
                    }
                    expected = Some(position + u64::from(count));
                    packets += 1;
                    total += u64::from(count);
                    recorder.ReleaseBuffer(count)?;
                }
            }
        }
        let elapsed = started.elapsed().as_secs_f64();
        let mut position = 0u64;
        clock.GetPosition(&mut position, None)?;
        client.Stop()?;
        let _ = AvRevertMmThreadCharacteristics(mmcss);
        gaps_ms.sort_by(f64::total_cmp);
        let at = |q: f64| gaps_ms[((gaps_ms.len() - 1) as f64 * q) as usize];
        Ok(json!({
            "periodMs": period as f64 / 10_000.0,
            "bufferFrames": frames,
            "events": gaps_ms.len(),
            "eventGapMs": { "p1": at(0.01), "median": at(0.5), "p99": at(0.99), "max": at(1.0) },
            "framesMovedPerSecond": total as f64 / elapsed,
            "deviceFramesPerSecond": position as f64 / frequency * f64::from(rate) / elapsed,
            "expectedPerSecond": rate,
            "discontinuityFlags": flagged,
            "positionJumps": jumps,
            "framesLostByPosition": lost,
        }))
    }
}

struct Recording {
    /// The device's sample rate. Recordings are compared at `RATE`.
    rate: f64,
    samples: Vec<f32>,
    /// `(index of the packet's first sample, its device time in seconds)`.
    stamps: Vec<(f64, f64)>,
    /// `(index of the packet's first sample, when it was read in seconds)`.
    arrivals: Vec<(f64, f64)>,
    discontinuities: u32,
}

impl Recording {
    /// Least-squares line through the packet stamps: time of a sample index.
    fn clock(&self) -> (f64, f64) {
        let n = self.stamps.len() as f64;
        let (mean_x, mean_y) = self
            .stamps
            .iter()
            .fold((0.0, 0.0), |(x, y), s| (x + s.0 / n, y + s.1 / n));
        let (mut xy, mut xx) = (0.0, 0.0);
        for (x, y) in &self.stamps {
            xy += (x - mean_x) * (y - mean_y);
            xx += (x - mean_x) * (x - mean_x);
        }
        let slope = if xx > 0.0 { xy / xx } else { 1.0 / self.rate };
        (mean_y - slope * mean_x, slope)
    }
}

/// Collects one ASIO input with the moment each buffer's first sample reached
/// the interface: the callback time less the input latency the driver reports.
struct AsioRecorder {
    shared: Arc<std::sync::Mutex<Recording>>,
    latency_100ns: u64,
}

impl micchain_core::asio::Process for AsioRecorder {
    fn process(&mut self, inputs: &[&[f32]], _: &mut [&mut [f32]], now: Option<u64>) {
        // Only the main thread takes the lock, once recording has stopped.
        let Ok(mut recording) = self.shared.try_lock() else {
            return;
        };
        let Some(input) = inputs.first() else { return };
        if recording.samples.len() + input.len() > recording.samples.capacity() {
            return;
        }
        if let Some(now) = now {
            let at = recording.samples.len() as f64;
            recording
                .stamps
                .push((at, now.saturating_sub(self.latency_100ns) as f64 / 1e7));
        }
        recording.samples.extend_from_slice(input);
    }
}

/// Records input `channel` (0-based) of an ASIO driver until `stop`, at the
/// buffer size the driver is set to.
fn record_asio(name: &str, channel: i32, stop: &AtomicBool) -> Result<Recording> {
    use micchain_core::asio;
    // SAFETY: COM for this thread, as ASIO hosts set it up.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let entry = asio::drivers()
        .into_iter()
        .find(|d| d.name == name)
        .ok_or_else(|| format!("no ASIO driver named '{name}'"))?;
    let driver = asio::Driver::open(&entry)?;
    let info = driver.info()?;
    if info.sample_rate != RATE {
        return Err(format!("{name} runs at {} Hz, not 48 kHz", info.sample_rate).into());
    }
    let shared = Arc::new(std::sync::Mutex::new(Recording {
        rate: RATE,
        samples: Vec::with_capacity(RATE as usize * 120),
        stamps: Vec::with_capacity(RATE as usize * 120 / 16),
        arrivals: Vec::new(),
        discontinuities: 0,
    }));
    let config = asio::StreamConfig {
        rate: RATE,
        frames: info.preferred_buffer,
        inputs: vec![channel],
        outputs: Vec::new(),
    };
    // The latency is known once buffers exist; the recorder needs it first.
    let latency = asio::AsioStream::create(
        asio::Driver::open(&entry)?,
        &config,
        Box::new(AsioRecorder {
            shared: Arc::clone(&shared),
            latency_100ns: 0,
        }),
    )?
    .latencies
    .0;
    let mut stream = asio::AsioStream::create(
        driver,
        &config,
        Box::new(AsioRecorder {
            shared: Arc::clone(&shared),
            latency_100ns: (f64::from(latency) * 1e7 / RATE) as u64,
        }),
    )?;
    stream.start()?;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(stream);
    let mut recording = shared.lock().unwrap();
    Ok(std::mem::replace(
        &mut *recording,
        Recording {
            rate: RATE,
            samples: Vec::new(),
            stamps: Vec::new(),
            arrivals: Vec::new(),
            discontinuities: 0,
        },
    ))
}

/// Records the first channel until `stop`. Polled, so it adds no event-driven
/// client that could change how the endpoint is scheduled.
fn record(id: &str, loopback: bool, stop: &AtomicBool) -> Result<Recording> {
    let mut recording = Recording {
        rate: RATE,
        samples: Vec::with_capacity(RATE as usize * 60),
        stamps: Vec::new(),
        arrivals: Vec::new(),
        discontinuities: 0,
    };
    // SAFETY: standard shared-mode capture; buffers are read between
    // GetBuffer and ReleaseBuffer only.
    unsafe {
        let client: IAudioClient = device(id)?.Activate(CLSCTX_ALL, None)?;
        let mix = client.GetMixFormat()?;
        let (rate, channels, bits) = (
            (*mix).nSamplesPerSec,
            (*mix).nChannels as usize,
            (*mix).wBitsPerSample,
        );
        if bits != 32 {
            return Err(format!("{id}: expected a float mix format, got {rate}/{bits}").into());
        }
        recording.rate = f64::from(rate);
        let flags = if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 10_000_000, 0, mix, None)?;
        CoTaskMemFree(Some(mix.cast()));
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut first = true;
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(3));
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut qpc) =
                    (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
                if let Some(now) = micchain_core::asio::now_100ns() {
                    recording
                        .arrivals
                        .push((recording.samples.len() as f64, now as f64 / 1e7));
                }
                if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 {
                    recording
                        .stamps
                        .push((recording.samples.len() as f64, qpc as f64 / 1e7));
                }
                if !first && flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                    recording.discontinuities += 1;
                }
                first = false;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    recording
                        .samples
                        .resize(recording.samples.len() + frames as usize, 0.0);
                } else {
                    let data =
                        std::slice::from_raw_parts(data.cast::<f32>(), frames as usize * channels);
                    recording.samples.extend(data.iter().step_by(channels));
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
        client.Stop()?;
    }
    Ok(recording)
}

/// Band-pass around 5 kHz. Removes rumble and hum, whose periodic correlation
/// would hide the true peak, and the top octave, which a fraction of a sample
/// of misalignment decorrelates.
fn whiten(samples: &[f32]) -> Vec<f32> {
    samples
        .windows(6)
        .map(|v| (v[5] + v[4] + v[3]) - (v[2] + v[1] + v[0]))
        .collect()
}

/// The recording on an exact 48 kHz timeline starting at its first stamp, so
/// two devices whose clocks differ can be compared sample by sample. A faster
/// device is low-passed at 24 kHz on the way down.
fn on_common_clock(recording: &Recording) -> (f64, Vec<f32>) {
    let (start, step) = recording.clock();
    let samples = &recording.samples;
    let ratio = 1.0 / (RATE * step);
    let count = (samples.len().saturating_sub(2) as f64 / ratio) as usize;
    // 128-tap Hann-windowed sinc at 48 kHz, wider in proportion at higher
    // rates. Anything cheaper would colour the treble of the two recordings
    // differently and show up as a level difference.
    let stretch = ratio.max(1.0);
    let half = (64.0 * stretch).ceil() as isize;
    let pi = std::f64::consts::PI;
    let resampled = (0..count)
        .map(|index| {
            let position = index as f64 * ratio;
            let whole = position.floor() as isize;
            let part = position - whole as f64;
            let (mut sum, mut weight) = (0.0f64, 0.0f64);
            for k in 1 - half..=half {
                let x = (part - k as f64) / stretch;
                let sinc = if x.abs() < 1e-9 {
                    1.0
                } else {
                    (pi * x).sin() / (pi * x)
                };
                let tap = sinc * (0.5 + 0.5 * (pi * x * stretch / (half as f64 + 1.0)).cos());
                weight += tap;
                if let Some(sample) = usize::try_from(whole + k).ok().and_then(|i| samples.get(i)) {
                    sum += f64::from(*sample) * tap;
                }
            }
            (sum / weight) as f32
        })
        .collect();
    (start, resampled)
}

/// In-place radix-2 FFT of `(re, im)` pairs; the length is a power of two.
fn fft(data: &mut [(f64, f64)]) {
    let n = data.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            data.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -2.0 * std::f64::consts::PI / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (sin, cos) = (angle * k as f64).sin_cos();
                let (a, b) = (data[start + k], data[start + k + len / 2]);
                let t = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                data[start + k] = (a.0 + t.0, a.1 + t.1);
                data[start + k + len / 2] = (a.0 - t.0, a.1 - t.1);
            }
        }
        len *= 2;
    }
}

const SEGMENT: usize = 1024;

/// Frequency bands whose level is compared, in Hz.
const BANDS: [(f64, f64); 8] = [
    (300.0, 1_000.0),
    (1_000.0, 2_000.0),
    (2_000.0, 4_000.0),
    (4_000.0, 8_000.0),
    (8_000.0, 12_000.0),
    (12_000.0, 15_000.0),
    (15_000.0, 17_000.0),
    (17_000.0, 19_000.0),
];

/// Level and coherence of `output` against `reference` per band. Both are
/// aligned to within a sample. Coherence is magnitude-squared, averaged over
/// the window's segments, so it falls when the output carries anything the
/// reference does not.
fn compare_bands(reference: &[f32], output: &[f32]) -> Vec<(f64, f64, f64, f64)> {
    let bin = RATE / SEGMENT as f64;
    let mut totals = vec![(0.0, 0.0, (0.0, 0.0)); SEGMENT / 2];
    for start in (0..reference.len().saturating_sub(SEGMENT)).step_by(SEGMENT / 2) {
        let transform = |signal: &[f32]| {
            let mut data: Vec<(f64, f64)> = signal[start..start + SEGMENT]
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let turn = 2.0 * std::f64::consts::PI * i as f64 / SEGMENT as f64;
                    (f64::from(*v) * (0.5 - 0.5 * turn.cos()), 0.0)
                })
                .collect();
            fft(&mut data);
            data
        };
        let (x, y) = (transform(reference), transform(output));
        for (k, (xx, yy, xy)) in totals.iter_mut().enumerate() {
            *xx += x[k].0 * x[k].0 + x[k].1 * x[k].1;
            *yy += y[k].0 * y[k].0 + y[k].1 * y[k].1;
            xy.0 += x[k].0 * y[k].0 + x[k].1 * y[k].1;
            xy.1 += x[k].1 * y[k].0 - x[k].0 * y[k].1;
        }
    }
    BANDS
        .iter()
        .map(|(low, high)| {
            let range = (low / bin) as usize..((high / bin) as usize).min(SEGMENT / 2);
            let (mut xx, mut yy, mut coherence) = (0.0, 0.0, 0.0);
            for (x, y, xy) in &totals[range.clone()] {
                xx += x;
                yy += y;
                coherence += (xy.0 * xy.0 + xy.1 * xy.1) / (x * y).max(1e-300);
            }
            (*low, xx, yy, coherence / range.len().max(1) as f64)
        })
        .collect()
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    let mut lanes = [0.0f32; 16];
    let (a, b) = (a.as_chunks::<16>().0, b.as_chunks::<16>().0);
    for (a, b) in a.iter().zip(b) {
        for lane in 0..16 {
            lanes[lane] += a[lane] * b[lane];
        }
    }
    lanes.iter().map(|&v| f64::from(v)).sum()
}

fn measure(
    reference: &str,
    output: &str,
    loopback: bool,
    seconds: u64,
    before: f64,
    // A process allowed to record the output too: yap measuring its own cable delay.
    allowed: Option<u32>,
) -> Result<serde_json::Value> {
    let stop = Arc::new(AtomicBool::new(false));
    // `asio:NAME:INPUT` records input INPUT (1-based) of an ASIO driver.
    let start = |id: &str, loopback: bool| {
        let (id, stop) = (id.to_owned(), Arc::clone(&stop));
        std::thread::spawn(move || match id.strip_prefix("asio:") {
            Some(spec) => {
                let (name, input) = spec.rsplit_once(':').unwrap_or((spec, "1"));
                let input: i32 = input.parse().unwrap_or(1);
                record_asio(name, input - 1, &stop)
            }
            None => record(&id, loopback, &stop),
        })
    };
    let (reference_thread, output_thread) = (start(reference, false), start(output, loopback));
    let started = Instant::now();
    let mut intruder = None;
    while started.elapsed() < Duration::from_secs(seconds) && intruder.is_none() {
        std::thread::sleep(Duration::from_millis(100));
        if !loopback {
            intruder = sessions(output)?
                .into_iter()
                .find(|&(pid, active)| active && Some(pid) != allowed);
        }
    }
    stop.store(true, Ordering::Relaxed);
    let reference = reference_thread.join().expect("recorder does not panic")?;
    let output = output_thread.join().expect("recorder does not panic")?;
    if let Some((pid, _)) = intruder {
        return Err(format!("listener: process {pid} opened the output endpoint").into());
    }

    // Seconds per second of each device's own clock, whatever its rate.
    let clock_ratio = (reference.clock().1 * reference.rate) / (output.clock().1 * output.rate);
    let (ref_start, ref_signal) = on_common_clock(&reference);
    let (out_start, out_signal) = on_common_clock(&output);
    let (ref_audio, out_audio) = (ref_signal, out_signal);
    let (ref_signal, out_signal) = (whiten(&ref_audio), whiten(&out_audio));
    let mut bands = vec![(0.0, 0.0, 0.0, Vec::new()); BANDS.len()];
    let window = (RATE * 0.15) as usize;
    let mut lags = Vec::new();
    let mut strengths = Vec::new();
    // Skip the first second and a half: the engine is unmuting and settling.
    let mut at = (RATE * 1.5) as usize;
    while at + window < ref_signal.len() {
        let pattern = &ref_signal[at..at + window];
        let captured_at = ref_start + at as f64 / RATE;
        // Search from `before` (20 ms unless set) before to 400 ms after the reference.
        let first = (captured_at - before - out_start) * RATE;
        let count = ((0.400 + before) * RATE) as usize;
        at += window * 2;
        if first < 0.0 || first as usize + count + window > out_signal.len() {
            continue;
        }
        let first = first as usize;
        let energy = dot(pattern, pattern);
        let (mut best, mut best_at) = (0.0f64, 0usize);
        for offset in 0..count {
            let candidate = &out_signal[first + offset..first + offset + window];
            let score = dot(pattern, candidate).abs();
            if score > best {
                (best, best_at) = (score, first + offset);
            }
        }
        let matched = &out_signal[best_at..best_at + window];
        let strength = best / (energy * dot(matched, matched)).sqrt().max(1e-30);
        strengths.push(strength);
        // Unrelated noise peaks near 0.08 over this many lags and samples.
        if strength > 0.2 {
            lags.push((out_start + best_at as f64 / RATE - captured_at) * 1000.0);
            // The second half of the recording, once the path has settled.
            if at > ref_signal.len() / 2 {
                let start = at - window * 2;
                let aligned = compare_bands(
                    &ref_audio[start..start + window],
                    &out_audio[best_at..best_at + window],
                );
                for (total, band) in bands.iter_mut().zip(aligned) {
                    total.0 = band.0;
                    total.1 += band.1;
                    total.2 += band.2;
                    total.3.push(band.3);
                }
            }
        }
    }
    let tried = strengths.len();
    // Relative to 1-2 kHz, so gain in the chain drops out.
    let level = |band: &(f64, f64, f64, Vec<f64>)| 10.0 * (band.2 / band.1.max(1e-300)).log10();
    let base = level(&bands[1]);
    let bands: Vec<_> = bands
        .iter_mut()
        .zip(BANDS)
        .map(|(band, (low, high))| {
            let relative = level(band) - base;
            band.3.sort_by(f64::total_cmp);
            let coherence = band.3.get(band.3.len() / 2).copied();
            json!({ "hz": format!("{low:.0}-{high:.0}"), "levelDb": relative, "coherence": coherence })
        })
        .collect();
    lags.sort_by(f64::total_cmp);
    strengths.sort_by(f64::total_cmp);
    let at = |list: &[f64], q: f64| {
        list.get(((list.len().max(1) - 1) as f64 * q).round() as usize)
            .copied()
    };
    let rms = |samples: &[f32]| {
        (samples.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / samples.len().max(1) as f64)
            .sqrt()
    };
    Ok(json!({
        "windows": tried,
        "matched": lags.len(),
        "lagMs": { "min": at(&lags, 0.0), "median": at(&lags, 0.5), "max": at(&lags, 1.0) },
        "bands": bands,
        "correlationMedian": at(&strengths, 0.5),
        "referenceRms": rms(&reference.samples),
        "outputRms": rms(&output.samples),
        "referenceDiscontinuities": reference.discontinuities,
        "outputDiscontinuities": output.discontinuities,
        "clockRatioPpm": (clock_ratio - 1.0) * 1e6,
    }))
}

/// Records one endpoint and compares the rate its packet timestamps imply
/// with the rate its samples arrive at by the wall clock.
fn stamps(id: &str, seconds: u64) -> Result<serde_json::Value> {
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let (id, stop) = (id.to_owned(), Arc::clone(&stop));
        std::thread::spawn(move || {
            let began = Instant::now();
            record(&id, false, &stop).map(|recording| (recording, began.elapsed()))
        })
    };
    std::thread::sleep(Duration::from_secs(seconds));
    stop.store(true, Ordering::Relaxed);
    let (recording, elapsed) = thread.join().expect("recorder does not panic")?;
    let (_, slope) = recording.clock();
    let first = recording.stamps.first().copied().unwrap_or_default();
    let last = recording.stamps.last().copied().unwrap_or_default();
    Ok(json!({
        "samples": recording.samples.len(),
        "wallSeconds": elapsed.as_secs_f64(),
        "rateByWallClock": recording.samples.len() as f64 / elapsed.as_secs_f64(),
        "rateByStamps": 1.0 / slope,
        "rateFirstToLastStamp": (last.0 - first.0) / (last.1 - first.1),
        "stamps": recording.stamps.len(),
        "discontinuities": recording.discontinuities,
        // From a packet's first sample, by its stamp, to the packet being read.
        // It cannot be less than the packet's own length if the stamp is right.
        "readAfterStampMs": median(
            recording
                .stamps
                .iter()
                .zip(&recording.arrivals)
                .filter(|(stamp, arrival)| stamp.0 == arrival.0)
                .map(|(stamp, arrival)| (arrival.1 - stamp.1) * 1000.0)
                .collect()
        ),
        "packetMs": median(
            recording
                .arrivals
                .windows(2)
                .map(|w| (w[1].0 - w[0].0) * 1000.0 / recording.rate)
                .collect()
        ),
        // Stamp time less the time the sample count implies, per second of
        // recording: a step shows the endpoint's delay changing.
        "residualMsBySecond": (0..seconds as usize)
            .filter_map(|second| {
                let index = second as f64 * recording.rate;
                recording
                    .stamps
                    .iter()
                    .find(|(at, _)| *at >= index)
                    .map(|(at, time)| ((time - first.1) - (at - first.0) / recording.rate) * 1000.0)
            })
            .map(|ms| (ms * 10.0).round() / 10.0)
            .collect::<Vec<_>>(),
        // The same with the moment each packet was read: a step shows the
        // audio itself arriving later.
        "arrivalResidualMsBySecond": (0..seconds as usize)
            .filter_map(|second| {
                let index = second as f64 * recording.rate;
                let base = recording.arrivals.first()?;
                recording
                    .arrivals
                    .iter()
                    .find(|(at, _)| *at >= index)
                    .map(|(at, time)| ((time - base.1) - (at - base.0) / recording.rate) * 1000.0)
            })
            .map(|ms| (ms * 10.0).round() / 10.0)
            .collect::<Vec<_>>(),
    }))
}

/// Times of one click through a virtual cable, in seconds on the QPC clock.
struct Click {
    released: f64,
    played: Option<f64>,
    stamped: f64,
    readable: f64,
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.retain(|v| v.is_finite());
    values.sort_by(f64::total_cmp);
    (!values.is_empty()).then(|| values[values.len() / 2])
}

/// `stream_rate` plays at that rate with Windows converting it to the cable's
/// own, as yap does when the input runs at a different rate. `event` fills the
/// whole default-sized buffer on each event, as yap does.
fn cable(
    playback: &str,
    recording: &str,
    seconds: u64,
    stream_rate: Option<u32>,
    event: bool,
    late: bool,
) -> Result<serde_json::Value> {
    let srate = stream_rate.map_or(RATE, f64::from);
    // A click every 200 ms, 1/24 ms long so conversion keeps its peak.
    let spacing = (srate / 5.0) as u64;
    let click = (srate / 24_000.0).ceil() as u64;
    let target = (srate / 50.0) as u32;
    let stop = Arc::new(AtomicBool::new(false));
    // `late` opens the recording endpoint once playback has run for a second,
    // as when an app starts listening to a cable yap already plays into.
    let start_recorder = || {
        let (id, stop) = (recording.to_owned(), Arc::clone(&stop));
        std::thread::spawn(move || record(&id, false, &stop))
    };
    let mut recorder = (!late).then(start_recorder);
    let mut listening_since = f64::MAX;
    if !late {
        std::thread::sleep(Duration::from_millis(300));
    }
    let now = || micchain_core::asio::now_100ns().map_or(0.0, |t| t as f64 / 1e7);
    // (first frame, frames, release time, padding before the write)
    let mut writes: Vec<(u64, u32, f64, u32)> = Vec::new();
    // (frames played, device time, frames written, padding)
    let mut clock_log: Vec<(f64, f64, u64, u32)> = Vec::new();
    let mut written = 0u64;
    // SAFETY: shared-mode render; the buffer is written between GetBuffer and
    // ReleaseBuffer only.
    unsafe {
        let client: IAudioClient = device(playback)?.Activate(CLSCTX_ALL, None)?;
        let mix = client.GetMixFormat()?;
        let (rate, channels, bits) = (
            (*mix).nSamplesPerSec,
            (*mix).nChannels as usize,
            (*mix).wBitsPerSample,
        );
        if f64::from(rate) != RATE || bits != 32 {
            return Err(format!("{playback}: expected a 48 kHz float mix format").into());
        }
        let mut flags = 0;
        if let Some(stream_rate) = stream_rate.filter(|&r| r != rate) {
            (*mix).nSamplesPerSec = stream_rate;
            (*mix).nAvgBytesPerSec = stream_rate * u32::from((*mix).nBlockAlign);
            flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        }
        let duration = if event {
            flags |= AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            0
        } else {
            1_000_000
        };
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, duration, 0, mix, None)?;
        CoTaskMemFree(Some(mix.cast()));
        let wake = CreateEventW(None, false, false, None)?;
        let target = if event {
            client.SetEventHandle(wake)?;
            client.GetBufferSize()?
        } else {
            target
        };
        let render: IAudioRenderClient = client.GetService()?;
        let clock: IAudioClock = client.GetService()?;
        let frequency = clock.GetFrequency()? as f64;
        client.Start()?;
        let began = Instant::now();
        if !late {
            listening_since = 0.0;
        }
        while began.elapsed() < Duration::from_secs(seconds) {
            if recorder.is_none() && began.elapsed() > Duration::from_secs(1) {
                recorder = Some(start_recorder());
                // Clicks released before the recorder has surely started are left out.
                listening_since = now() + 0.5;
            }
            let padding = client.GetCurrentPadding()?;
            let (mut position, mut time) = (0u64, 0u64);
            if clock.GetPosition(&mut position, Some(&mut time)).is_ok() {
                clock_log.push((
                    position as f64 / frequency * srate,
                    time as f64 / 1e7,
                    written,
                    padding,
                ));
            }
            if padding < target {
                let frames = target - padding;
                let data = render.GetBuffer(frames)?;
                let out =
                    std::slice::from_raw_parts_mut(data.cast::<f32>(), frames as usize * channels);
                out.fill(0.0);
                for frame in 0..u64::from(frames) {
                    if (written + frame) % spacing < click && written + frame >= spacing {
                        for sample in &mut out[frame as usize * channels..][..channels] {
                            *sample = 0.5;
                        }
                    }
                }
                render.ReleaseBuffer(frames, 0)?;
                writes.push((written, frames, now(), padding));
                written += u64::from(frames);
            }
            if event {
                WaitForSingleObject(wake, 100);
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        client.Stop()?;
    }
    std::thread::sleep(Duration::from_millis(500));
    stop.store(true, Ordering::Relaxed);
    let recorded = recorder
        .ok_or("the recording never started")?
        .join()
        .expect("recorder does not panic")?;

    let heard: Vec<usize> = recorded
        .samples
        .iter()
        .enumerate()
        .filter(|(i, v)| v.abs() > 0.25 && (*i == 0 || recorded.samples[i - 1].abs() <= 0.25))
        .map(|(i, _)| i)
        .collect();
    let packet_of = |list: &[(f64, f64)], index: usize| {
        list.iter()
            .rev()
            .find(|(at, _)| *at <= index as f64)
            .map(|(at, time)| (*at, *time))
    };
    // Clicks are paired in order. Matching by time alone is ambiguous when the
    // cable's delay or clock is off by more than a spacing. A late recording
    // missed the first clicks, so it is matched by time, within half a spacing.
    let sent = (spacing..written).step_by(spacing as usize).count();
    if !late && heard.len() != sent {
        return Err(format!(
            "{} clicks heard for {sent} played; nothing paired",
            heard.len()
        )
        .into());
    }
    let mut clicks = Vec::new();
    let stamped_at = |j: usize| {
        let (at, stamp) = packet_of(&recorded.stamps, j)?;
        Some(stamp + (j as f64 - at) / recorded.rate)
    };
    for (index, k) in (spacing..written).step_by(spacing as usize).enumerate() {
        let Some(&(_, _, released, _)) =
            writes.iter().find(|w| w.0 <= k && k < w.0 + u64::from(w.1))
        else {
            continue;
        };
        let j = if late {
            if released < listening_since {
                continue;
            }
            let half = spacing as f64 / srate / 2.0;
            let Some(&j) = heard.iter().find(|&&j| {
                stamped_at(j).is_some_and(|t| (t - released - half / 2.0).abs() < half)
            }) else {
                continue;
            };
            j
        } else {
            heard[index]
        };
        let played = clock_log.windows(2).find_map(|w| {
            let (a, b) = (w[0], w[1]);
            (a.0 <= k as f64 && (k as f64) < b.0 && b.0 > a.0)
                .then_some(a.1 + (b.1 - a.1) * (k as f64 - a.0) / (b.0 - a.0))
        });
        let found = (|| {
            let (_, readable) = packet_of(&recorded.arrivals, j)?;
            Some((stamped_at(j)?, readable))
        })();
        if let Some((stamped, readable)) = found {
            clicks.push(Click {
                released,
                played,
                stamped,
                readable,
            });
        }
    }
    let ms = |f: &dyn Fn(&Click) -> Option<f64>| {
        median(clicks.iter().filter_map(f).collect()).map(|s| (s * 10_000.0).round() / 10.0)
    };
    // What the engine calls the time after the Windows buffer.
    let beyond = median(
        clock_log
            .iter()
            .map(|(played, _, written, padding)| {
                (*written as f64 - played - f64::from(*padding)) * 1000.0 / srate
            })
            .collect(),
    );
    Ok(json!({
        "clicksPlayed": sent,
        "streamRate": srate,
        "clicksHeard": heard.len(),
        "clicksMatched": clicks.len(),
        "medianMs": {
            "playedAfterRelease": ms(&|c| Some(c.played? - c.released)),
            "stampedAfterRelease": ms(&|c| Some(c.stamped - c.released)),
            "readableAfterRelease": ms(&|c| Some(c.readable - c.released)),
            "stampedAfterPlayed": ms(&|c| Some(c.stamped - c.played?)),
            "readableAfterPlayed": ms(&|c| Some(c.readable - c.played?)),
        },
        "engineBeyondMs": beyond.map(|v| (v * 10.0).round() / 10.0),
        "clockSamples": clock_log.len(),
        "discontinuities": recorded.discontinuities,
    }))
}

fn run() -> Result<serde_json::Value> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| {
        args.iter()
            .position(|arg| arg == name)
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
    };
    let second = args.get(1).map(String::as_str);
    match args.first().map(String::as_str) {
        Some("sessions") => Ok(json!(
            sessions(second.ok_or("sessions needs an endpoint ID")?)?
                .into_iter()
                .map(|(pid, active)| json!({ "pid": pid, "active": active }))
                .collect::<Vec<_>>()
        )),
        Some("formats") => formats(second.ok_or("formats needs an endpoint ID")?),
        Some("exclusive") => exclusive(
            second.ok_or("exclusive needs an endpoint ID")?,
            args.iter().any(|arg| arg == "--capture"),
            option("--period-ms").map_or(Ok(3.0), str::parse)?,
            option("--seconds").map_or(Ok(10), str::parse)?,
        ),
        Some("measure") => measure(
            option("--reference").ok_or("measure needs --reference ID")?,
            option("--output").ok_or("measure needs --output ID")?,
            args.iter().any(|arg| arg == "--loopback"),
            option("--seconds").map_or(Ok(12), str::parse)?,
            option("--before-ms").map_or(Ok(20.0), str::parse::<f64>)? / 1000.0,
            option("--allow-pid").map(str::parse).transpose()?,
        ),
        Some("stamps") => stamps(
            second.ok_or("stamps needs an endpoint ID")?,
            option("--seconds").map_or(Ok(10), str::parse)?,
        ),
        Some("cable") => cable(
            second.ok_or("cable needs a playback endpoint ID")?,
            args.get(2).ok_or("cable needs a recording endpoint ID")?,
            option("--seconds").map_or(Ok(10), str::parse)?,
            option("--rate").map(str::parse).transpose()?,
            args.iter().any(|arg| arg == "--event"),
            args.iter().any(|arg| arg == "--late"),
        ),
        _ => Err("usage: latency_probe sessions|formats|exclusive|measure|stamps|cable ...".into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(if error.to_string().starts_with("listener:") {
                3
            } else {
                1
            })
        }
    }
}
