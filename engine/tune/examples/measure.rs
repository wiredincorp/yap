//! What Tune costs: delay, time to the first correction, how far off the
//! note it ends up, and processing time.
//!
//!     cargo run --release --example measure

#[path = "../tests/common/mod.rs"]
mod common;
use common::*;
use std::time::Instant;
use yap_tune::{Settings, State, Tuner, Version};

fn robot() -> Settings {
    Settings {
        speed_ms: 0.0,
        ..Settings::default()
    }
}

fn at(sorted: &[f64], share: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * share) as usize]
}

/// Runs `voice` in blocks of a quarter millisecond and hands every reading on.
fn run(rate: f64, voice: &[f32], mut each: impl FnMut(f64, yap_tune::Reading)) -> Vec<f32> {
    let mut tuner = Tuner::new(rate as u32, Version::Quick);
    tuner.set(robot());
    let block = (rate / 4000.0) as usize;
    let mut out = voice.to_vec();
    for (index, part) in out.chunks_mut(block).enumerate() {
        tuner.process(part, None);
        each(((index + 1) * block) as f64 / rate, tuner.reading());
    }
    out
}

fn main() {
    let rate = 48_000.0;
    println!(
        "fixed delay: {} samples\n",
        Tuner::fixed_delay(48_000, Version::Quick)
    );

    println!("a steady note 45 cents off, Robot, 48 kHz");
    println!("    Hz  period  delay avg / p95 ms  first correction ms  off the note, cents");
    for target in [40.0, 43.0, 48.0, 55.0, 59.0, 64.0, 71.0, 77.0] {
        for side in [-0.45, 0.45] {
            let sung = target + side;
            let voice = sing(rate, 2.0, 0, |t| if t < 0.1 { f64::NAN } else { sung });
            let (mut late, mut first) = (Vec::new(), None);
            let out = run(rate, &voice, |t, reading| {
                if reading.state == State::Tuned {
                    first.get_or_insert(t - 0.1);
                    late.push(f64::from(reading.delay_ms));
                }
            });
            late.sort_by(f64::total_cmp);
            let off: Vec<f64> = (4..18)
                .map(|i| (listen(&out, rate, f64::from(i) * 0.1, target) - target).abs() * 100.0)
                .collect();
            println!(
                "{:6.0} {:6.1}  {:7.1} / {:4.1}  {:18.1}  {:10.1} avg {:5.1} most",
                hz(sung),
                1000.0 / hz(sung),
                late.iter().sum::<f64>() / late.len() as f64,
                at(&late, 0.95),
                first.unwrap_or(f64::NAN) * 1000.0,
                off.iter().sum::<f64>() / off.len() as f64,
                off.iter().copied().fold(0.0, f64::max),
            );
        }
    }

    println!("\na vibrato of 100 cents either way at 5.5 Hz, Robot: what is left of it");
    for centre in [43.0, 48.0, 55.0, 59.0, 71.0] {
        let sung = |t: f64| centre + (std::f64::consts::TAU * 5.5 * t).sin();
        let voice = sing(rate, 2.0, 0, sung);
        // Only what the detector got wrong: which note it chose is another matter.
        let mut errors = Vec::new();
        run(rate, &voice, |t, reading| {
            if t > 0.3 && reading.state == State::Tuned {
                let playing = sung(t - f64::from(reading.delay_ms) / 1000.0);
                errors.push((f64::from(reading.sung) - playing).abs() * 100.0);
            }
        });
        errors.sort_by(f64::total_cmp);
        println!(
            "{:6.0} Hz: {:5.1} cents typical, {:5.1} at the 95th",
            hz(centre),
            at(&errors, 0.5),
            at(&errors, 0.95)
        );
    }

    println!("\na step to another note: time until it is followed");
    for (from, to) in [
        (45.0, 48.0),
        (45.0, 57.0),
        (57.0, 45.0),
        (57.0, 59.0),
        (69.0, 76.0),
    ] {
        let voice = sing(rate, 1.0, 0, |t| if t < 0.5 { from } else { to });
        let mut there = None;
        run(rate, &voice, |t, reading| {
            if reading.state == State::Tuned && reading.note == to as i32 {
                if there.is_none() && t > 0.5 {
                    there = Some(t);
                }
            } else {
                there = None;
            }
        });
        println!(
            "{from} to {to}: {:.1} ms",
            (there.unwrap_or(9.0) - 0.5) * 1000.0
        );
    }

    println!("\nprocessing time, while correcting");
    for (rate, version) in [
        (48_000.0, Version::Quick),
        (48_000.0, Version::Careful),
        (96_000.0, Version::Quick),
        (96_000.0, Version::Careful),
    ] {
        let voice = sing(rate, 4.0, 0, |t| {
            45.4 + (std::f64::consts::TAU * 0.3 * t).sin() * 3.0
        });
        let stereo: Vec<f32> = voice.iter().flat_map(|x| [*x, *x]).collect();
        for block in [8, 64, 480] {
            let mut tuner = Tuner::new(rate as u32, version);
            tuner.set(robot());
            let mut sound = stereo.clone();
            let mut times = Vec::new();
            for part in sound.chunks_mut(block * 2) {
                let start = Instant::now();
                tuner.process_interleaved(part);
                times.push(start.elapsed().as_nanos() as f64 / 1000.0);
            }
            let total: f64 = times.iter().sum();
            times.sort_by(f64::total_cmp);
            println!(
                "{version:?}, {:3.0} kHz, blocks of {block:3}: {:.2}% of one core; p50 {:.1} µs, p99 {:.1} µs, most {:.1} µs (a block lasts {:.0} µs)",
                rate / 1000.0,
                total / 4e6 * 100.0,
                at(&times, 0.5),
                at(&times, 0.99),
                times[times.len() - 1],
                block as f64 * 1e6 / rate
            );
        }
    }
}
