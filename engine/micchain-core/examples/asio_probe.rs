//! Lists ASIO drivers and checks what one driver does. Nothing is played (the
//! outputs, if any, get silence) and nothing recorded is written to disk.
//!
//! * `asio_probe` lists drivers.
//! * `asio_probe NAME [--buffers N]` opens one driver and prints its
//!   channels, buffer sizes and latencies. `--buffers` also creates buffers of
//!   N frames (0 = preferred) to read the latencies drivers only give then.
//! * `asio_probe NAME --run SECONDS --frames N [--outputs] [--wasapi ID]`
//!   streams every input (and, with `--outputs`, silence to every output) and
//!   reports callback timing. `--wasapi` records that capture endpoint at the
//!   same time, in shared mode, and reports how each ASIO input correlates
//!   with it and whether the endpoint kept delivering.

use micchain_core::asio::{self, BufferInfo, Callbacks, Driver, Process, StreamConfig};
use std::ffi::{c_long, c_void};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::HSTRING;

unsafe extern "C" fn buffer_switch(_index: c_long, _direct: c_long) {}
unsafe extern "C" fn rate_changed(_rate: f64) {}
unsafe extern "C" fn message(_s: c_long, _v: c_long, _m: *mut c_void, _o: *mut f64) -> c_long {
    0
}
unsafe extern "C" fn switch_time(_p: *mut c_void, _i: c_long, _d: c_long) -> *mut c_void {
    std::ptr::null_mut()
}
static CALLBACKS: Callbacks = Callbacks {
    buffer_switch,
    sample_rate_changed: rate_changed,
    message,
    buffer_switch_time_info: switch_time,
};

/// Keeps every input sample and the time between callbacks.
/// The samples of each channel, and the interval between callbacks in ms.
type Recorded = (Vec<Vec<f32>>, Vec<f64>);

struct Recorder {
    channels: Vec<Vec<f32>>,
    intervals: Vec<f64>,
    last: Option<u64>,
    shared: Arc<Mutex<Option<Recorded>>>,
}

impl Process for Recorder {
    fn process(&mut self, inputs: &[&[f32]], _outputs: &mut [&mut [f32]], now: Option<u64>) {
        for (store, input) in self.channels.iter_mut().zip(inputs) {
            if store.len() + input.len() <= store.capacity() {
                store.extend_from_slice(input);
            }
        }
        if let (Some(now), Some(last)) = (now, self.last)
            && self.intervals.len() < self.intervals.capacity()
        {
            self.intervals.push((now - last) as f64 / 10_000.0);
        }
        self.last = now;
        // Handed over at the end; the lock is uncontended until then.
        if self
            .channels
            .first()
            .is_some_and(|c| c.len() == c.capacity())
            && let Ok(mut slot) = self.shared.try_lock()
            && slot.is_none()
        {
            *slot = Some((
                std::mem::take(&mut self.channels),
                std::mem::take(&mut self.intervals),
            ));
        }
    }
}

/// Records the first channel of a shared capture endpoint, polled.
fn record_wasapi(id: String, seconds: f64) -> Result<(Vec<f32>, u32), String> {
    // SAFETY: COM calls on this thread with buffers that outlive them.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDevice(&HSTRING::from(id))
            .map_err(|e| e.to_string())?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        let mix = client.GetMixFormat().map_err(|e| e.to_string())?;
        let channels = usize::from((*mix).nChannels);
        let rate = (*mix).nSamplesPerSec;
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, mix, None)
            .map_err(|e| e.to_string())?;
        let capture: IAudioCaptureClient = client.GetService().map_err(|e| e.to_string())?;
        client.Start().map_err(|e| e.to_string())?;
        let mut samples = Vec::new();
        let (mut gaps, mut packets) = (0u32, 0u32);
        let began = std::time::Instant::now();
        while began.elapsed().as_secs_f64() < seconds {
            std::thread::sleep(std::time::Duration::from_millis(5));
            while capture.GetNextPacketSize().map_err(|e| e.to_string())? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(|e| e.to_string())?;
                packets += 1;
                if flags & 1 != 0 && packets > 1 {
                    gaps += 1;
                }
                let floats =
                    std::slice::from_raw_parts(data.cast::<f32>(), frames as usize * channels);
                samples.extend(floats.chunks_exact(channels).map(|frame| frame[0]));
                capture.ReleaseBuffer(frames).map_err(|e| e.to_string())?;
            }
        }
        let _ = client.Stop();
        let _ = rate;
        Ok((samples, gaps))
    }
}

/// Highest normalized cross-correlation of `b` against `a` within ±`span`.
fn best_correlation(a: &[f32], b: &[f32], span: usize) -> (f64, isize) {
    let n = a.len().min(b.len()).saturating_sub(2 * span);
    let energy = |x: &[f32]| x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
    let mut best = (0.0f64, 0isize);
    for lag in -(span as isize)..=(span as isize) {
        let (x, y) = if lag >= 0 {
            (
                &a[span..span + n],
                &b[span - lag as usize..span - lag as usize + n],
            )
        } else {
            (
                &a[span..span + n],
                &b[span + (-lag) as usize..span + (-lag) as usize + n],
            )
        };
        let dot: f64 = x
            .iter()
            .zip(y)
            .map(|(p, q)| f64::from(*p) * f64::from(*q))
            .sum();
        let r = dot / (energy(x) * energy(y)).sqrt().max(1e-30);
        if r.abs() > best.0.abs() {
            best = (r, lag);
        }
    }
    best
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

fn main() -> ExitCode {
    // SAFETY: COM for this thread, as ASIO hosts set it up.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let drivers = asio::drivers();
    let Some(name) = args.first() else {
        for driver in &drivers {
            println!("{} {}", driver.clsid, driver.name);
        }
        return ExitCode::SUCCESS;
    };
    let Some(entry) = drivers.iter().find(|d| &d.name == name) else {
        eprintln!("no driver named '{name}'");
        return ExitCode::FAILURE;
    };
    let driver = match Driver::open(entry) {
        Ok(driver) => driver,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let info = match driver.info() {
        Ok(info) => info,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    if let Some(rate) = value("--set-rate").and_then(|s| s.parse::<f64>().ok()) {
        let result = driver.set_sample_rate(rate);
        println!(
            "set rate {rate}: {result:?}; now {:?}",
            driver.info().map(|i| i.sample_rate)
        );
        return ExitCode::SUCCESS;
    }
    if let Some(seconds) = value("--run").and_then(|s| s.parse::<f64>().ok()) {
        let frames: i32 = value("--frames")
            .and_then(|n| n.parse().ok())
            .unwrap_or(info.preferred_buffer);
        let rate = info.sample_rate;
        let total = (seconds * rate) as usize;
        let shared = Arc::new(Mutex::new(None));
        let recorder = Recorder {
            channels: (0..info.inputs.len())
                .map(|_| Vec::with_capacity(total))
                .collect(),
            intervals: Vec::with_capacity(total / frames as usize + 16),
            last: None,
            shared: Arc::clone(&shared),
        };
        let config = StreamConfig {
            rate,
            frames,
            inputs: (0..info.inputs.len() as i32).collect(),
            outputs: if args.iter().any(|a| a == "--outputs") {
                (0..info.outputs.len() as i32).collect()
            } else {
                Vec::new()
            },
        };
        let wasapi = value("--wasapi")
            .map(|id| std::thread::spawn(move || record_wasapi(id, seconds + 0.5)));
        let mut stream = match asio::AsioStream::create(driver, &config, Box::new(recorder)) {
            Ok(stream) => stream,
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::from(2);
            }
        };
        println!("frames {frames}, latencies {:?}", stream.latencies);
        let counters = stream.counters();
        if let Err(error) = stream.start() {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
        let began = std::time::Instant::now();
        let result = loop {
            std::thread::sleep(std::time::Duration::from_millis(20));
            if let Some(result) = shared.lock().unwrap().take() {
                break Some(result);
            }
            if began.elapsed().as_secs_f64() > seconds + 3.0 {
                break None;
            }
        };
        let buffers = counters.buffers.load(std::sync::atomic::Ordering::Relaxed);
        let elapsed = began.elapsed().as_secs_f64();
        drop(stream);
        println!(
            "buffers {buffers} in {elapsed:.2}s (expected {:.0}), overloads {}, reset {}",
            elapsed * rate / f64::from(frames),
            counters
                .overloads
                .load(std::sync::atomic::Ordering::Relaxed),
            counters
                .reset_requested
                .load(std::sync::atomic::Ordering::Relaxed)
        );
        let Some((channels, mut intervals)) = result else {
            eprintln!("the stream did not deliver {seconds}s of audio");
            return ExitCode::from(3);
        };
        intervals.sort_by(f64::total_cmp);
        let pick = |q: f64| intervals[((intervals.len() - 1) as f64 * q) as usize];
        println!(
            "callback interval ms: median {:.3} p99 {:.3} max {:.3} (nominal {:.3})",
            pick(0.5),
            pick(0.99),
            pick(1.0),
            1000.0 * f64::from(frames) / rate
        );
        for (index, samples) in channels.iter().enumerate() {
            println!("input {} rms {:.2e}", index + 1, rms(samples));
        }
        if let Some(handle) = wasapi {
            match handle.join().unwrap() {
                Ok((samples, gaps)) => {
                    println!(
                        "wasapi kept delivering: {} samples, {gaps} gaps, rms {:.2e}",
                        samples.len(),
                        rms(&samples)
                    );
                    for (index, asio) in channels.iter().enumerate() {
                        let (r, lag) = best_correlation(asio, &samples, 4800);
                        println!("input {} vs wasapi: r {r:.3} at lag {lag}", index + 1);
                    }
                    if channels.len() >= 2 {
                        let mean: Vec<f32> = channels[0]
                            .iter()
                            .zip(&channels[1])
                            .map(|(a, b)| (a + b) / 2.0)
                            .collect();
                        let (r, lag) = best_correlation(&mean, &samples, 4800);
                        println!("mean of inputs 1+2 vs wasapi: r {r:.3} at lag {lag}");
                    }
                }
                Err(error) => println!("wasapi recording failed: {error}"),
            }
        }
        return ExitCode::SUCCESS;
    }
    println!("{info:#?}");
    println!("48000 supported: {}", driver.can_sample_rate(48_000.0));
    if let Some(index) = args.iter().position(|a| a == "--buffers") {
        let frames = args
            .get(index + 1)
            .and_then(|n| n.parse().ok())
            .filter(|&n: &i32| n > 0)
            .unwrap_or(info.preferred_buffer);
        let mut infos = vec![
            BufferInfo {
                is_input: 1,
                channel: 0,
                buffers: [std::ptr::null_mut(); 2],
            },
            BufferInfo {
                is_input: 0,
                channel: 0,
                buffers: [std::ptr::null_mut(); 2],
            },
            BufferInfo {
                is_input: 0,
                channel: 1,
                buffers: [std::ptr::null_mut(); 2],
            },
        ];
        // SAFETY: `infos` outlives the buffers, which are disposed below; the
        // driver is never started, so the callbacks never run.
        match unsafe { driver.create_buffers(&mut infos, frames, &CALLBACKS) } {
            Ok(()) => {
                println!("buffers of {frames}: latencies {:?}", driver.latencies());
                driver.dispose_buffers();
            }
            Err(error) => println!("buffers of {frames}: {error}"),
        }
    }
    ExitCode::SUCCESS
}
