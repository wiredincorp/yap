//! What the way out of an ASIO driver costs, measured through an interface's
//! digital loop-back. Plays very quiet noise to a pair of outputs, records
//! every input for a few seconds and says where the noise comes back, how
//! late and how loud. Nothing is written to disk.
//!
//! `direct_probe DRIVER [--frames N] [--out FIRST] [--seconds S] [--db LEVEL]
//! [--also FILE]`: `--also` looks for the first channel of a WAV file of
//! 16-bit samples too, which another program plays through Windows meanwhile.

use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use micchain_core::asio::{self, AsioStream, Driver, Process, StreamConfig};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

/// Noise that is the same every time.
fn noise(frames: usize) -> Vec<f32> {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    (0..frames)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u32 << 23) as f32 - 1.0
        })
        .collect()
}

struct Loop {
    noise: Vec<f32>,
    level: f32,
    at: usize,
    heard: Vec<Vec<f32>>,
    longest_100ns: u64,
    late: u32,
    last: Option<u64>,
    done: Arc<Mutex<Option<Loop>>>,
}

impl Process for Loop {
    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], now: Option<u64>) {
        let frames = inputs.first().map_or(0, |input| input.len());
        for (heard, input) in self.heard.iter_mut().zip(inputs) {
            if heard.len() + frames <= heard.capacity() {
                heard.extend_from_slice(input);
            }
        }
        for output in outputs {
            for (index, sample) in output.iter_mut().enumerate() {
                *sample = self.level * self.noise[(self.at + index) % self.noise.len()];
            }
        }
        self.at += frames;
        if let Some((now, last)) = now.zip(self.last) {
            self.longest_100ns = self.longest_100ns.max(now - last);
            self.late += u32::from(now - last > 10_000);
        }
        self.last = now;
    }
}

impl Drop for Loop {
    fn drop(&mut self) {
        if self.at > 0 {
            let me = Loop {
                noise: Vec::new(),
                heard: std::mem::take(&mut self.heard),
                done: Arc::clone(&self.done),
                ..*self
            };
            *self.done.lock().unwrap() = Some(me);
        }
    }
}

/// Keeps the highest sounds: music has little there, so noise stands out.
fn bright(sound: &[f32]) -> Vec<f32> {
    let mut sound = sound.to_vec();
    for _ in 0..4 {
        for i in (1..sound.len()).rev() {
            sound[i] -= sound[i - 1];
        }
    }
    sound
}

/// The delay of `sent` in `heard`, how sure that is (against chance) and its
/// level there.
fn find(sent: &[f32], heard: &[f32], longest: usize) -> (usize, f64, f64) {
    let from = longest;
    let frames = heard.len().min(sent.len()).saturating_sub(from).min(96_000);
    let mean = |x: &[f32]| x.iter().map(|v| f64::from(*v)).sum::<f64>() / x.len().max(1) as f64;
    let middle = mean(&heard[from..from + frames]);
    let power = |x: &[f32], m: f64| x.iter().map(|v| (f64::from(*v) - m).powi(2)).sum::<f64>();
    let there = power(&heard[from..from + frames], middle);
    let mut best = (0, 0.0f64, 0.0);
    for delay in 0..longest {
        let sent = &sent[from - delay..from - delay + frames];
        let both: f64 = sent
            .iter()
            .zip(&heard[from..from + frames])
            .map(|(a, b)| f64::from(*a) * (f64::from(*b) - middle))
            .sum();
        let own = power(sent, 0.0);
        let sure = both.abs() / (own * there).sqrt().max(1e-30) * (frames as f64).sqrt();
        if sure > best.1 {
            best = (delay, sure, both / own.max(1e-30));
        }
    }
    best
}

fn wav(path: &str) -> Option<Vec<f32>> {
    let bytes = std::fs::read(path).ok()?;
    let at = bytes.windows(4).position(|w| w == b"data")? + 8;
    let channels = usize::from(u16::from_le_bytes([bytes[22], bytes[23]]));
    let samples = bytes[at..].as_chunks::<2>().0;
    Some(
        samples
            .iter()
            .step_by(channels)
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect(),
    )
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| {
        let at = args.iter().position(|a| a == name)?;
        args.get(at + 1).cloned()
    };
    let number = |name: &str, usual: f64| value(name).and_then(|v| v.parse().ok()).unwrap_or(usual);
    let Some(entry) = asio::drivers().into_iter().find(|d| {
        args.first()
            .is_some_and(|name| d.name.eq_ignore_ascii_case(name))
    }) else {
        eprintln!("name a driver");
        return ExitCode::FAILURE;
    };
    // SAFETY: once, on this thread, before any other COM call.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let run = || -> Result<(), String> {
        let driver = Driver::open(&entry)?;
        let info = driver.info()?;
        let rate = info.sample_rate;
        let frames = number("--frames", f64::from(info.preferred_buffer)) as i32;
        let first = number("--out", 0.0) as i32;
        let seconds = number("--seconds", 4.0);
        let level = 10f64.powf(number("--db", -60.0) / 20.0) as f32;
        let length = (seconds * rate) as usize;
        let done = Arc::new(Mutex::new(None));
        let handler = Loop {
            noise: noise(length + 4096),
            level,
            at: 0,
            heard: info
                .inputs
                .iter()
                .map(|_| Vec::with_capacity(length))
                .collect(),
            longest_100ns: 0,
            late: 0,
            last: None,
            done: Arc::clone(&done),
        };
        let config = StreamConfig {
            rate,
            frames,
            inputs: (0..info.inputs.len() as i32).collect(),
            outputs: vec![first, first + 1],
        };
        let mut stream = AsioStream::create(driver, &config, Box::new(handler))?;
        let (input, output) = stream.latencies;
        println!(
            "{frames} samples at {rate} Hz. The driver says {:.2} ms in, {:.2} ms out",
            f64::from(input) * 1e3 / rate,
            f64::from(output) * 1e3 / rate
        );
        stream.start()?;
        std::thread::sleep(std::time::Duration::from_secs_f64(seconds + 0.2));
        let counters = stream.counters();
        drop(stream);
        let heard = done.lock().unwrap().take().ok_or("no buffer arrived")?;
        println!(
            "{} buffers, longest gap {:.2} ms, {} gaps over 1 ms",
            counters.buffers.load(std::sync::atomic::Ordering::Relaxed),
            heard.longest_100ns as f64 / 1e4,
            heard.late
        );
        let sent = bright(&noise(length + 4096));
        let also = value("--also").and_then(|path| wav(&path));
        for (channel, samples) in info.inputs.iter().zip(&heard.heard) {
            let loud = samples.iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
            let (delay, sure, gain) = find(&sent, &bright(samples), 600);
            let back = if sure > 12.0 {
                format!(
                    "noise back after {:.2} ms ({delay} samples) at {:.1} dB",
                    delay as f64 * 1e3 / rate,
                    20.0 * (gain.abs() / f64::from(level)).log10()
                )
            } else {
                "no noise".to_owned()
            };
            let windows = also.as_ref().map(|also| {
                // It started at some other time: look for one stretch of it.
                let part = &also[also.len() / 2..(also.len() / 2 + 1024).min(also.len())];
                let own: f64 = part.iter().map(|x| f64::from(*x).powi(2)).sum();
                let best = samples
                    .windows(part.len())
                    .map(|w| {
                        let both: f64 = w
                            .iter()
                            .zip(part)
                            .map(|(a, b)| f64::from(*a) * f64::from(*b))
                            .sum();
                        both / own
                    })
                    .fold(
                        0.0f64,
                        |best, x| if x.abs() > best.abs() { x } else { best },
                    );
                format!(
                    ", the file at {:.1} dB",
                    20.0 * best.abs().max(1e-9).log10()
                )
            });
            println!(
                "  {:<26} peak {:>6.1} dB, {back}{}",
                channel.name,
                20.0 * loud.max(1e-9).log10(),
                windows.unwrap_or_default()
            );
        }
        Ok(())
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
