//! The quick version against the careful one, on the same voices: how much of
//! a note's start is off, what is left of a vibrato, and wrong octaves.
//!
//!     cargo run --release --example versions [voice.wav]

#[path = "../tests/common/mod.rs"]
mod common;
use common::*;
use yap_tune::{Settings, State, Tuner, Version};

const RATE: f64 = 48_000.0;
const VERSIONS: [Version; 2] = [Version::Quick, Version::Careful];

/// Robot, and every reading with the moment that plays with it.
fn run(version: Version, voice: &[f32], mut each: impl FnMut(f64, yap_tune::Reading)) -> Vec<f32> {
    let mut tuner = Tuner::new(RATE as u32, version);
    tuner.set(Settings {
        speed_ms: 0.0,
        ..Settings::default()
    });
    let mut out = voice.to_vec();
    out.extend([0.0; 2400]);
    for (index, part) in out.chunks_mut(12).enumerate() {
        tuner.process(part, None);
        let reading = tuner.reading();
        let now = (index * 12) as f64 / RATE;
        each(now - f64::from(reading.delay_ms) / 1000.0, reading);
    }
    out
}

fn at(values: &mut [f64], share: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * share) as usize]
}

/// The pitch around each 2 ms of a talking or singing voice between 90 and
/// 500 Hz, from 40 ms around it, or `None` where that isn't clear.
fn reference(voice: &[f32]) -> Vec<Option<f64>> {
    // Every fourth sample will do for telling octaves apart.
    let thin: Vec<f64> = voice
        .chunks(4)
        .map(|c| c.iter().map(|x| f64::from(*x)).sum())
        .collect();
    let rate = RATE / 4.0;
    let (short, long) = ((rate / 500.0) as usize, (rate / 90.0) as usize);
    let half = (0.020 * rate) as usize;
    (0..thin.len() / 24)
        .map(|index| {
            let from = (index * 24).checked_sub(half + long / 2)?;
            let part = thin.get(from..from + 2 * half + long)?;
            let fit = |lag: usize| {
                let (mut both, mut energy) = (0.0, 1e-3);
                for (a, b) in part[..2 * half].iter().zip(&part[lag..]) {
                    both += a * b;
                    energy += a * a + b * b;
                }
                2.0 * both / energy
            };
            let fits: Vec<f64> = (short..=long).map(fit).collect();
            let best = fits.iter().copied().fold(0.0, f64::max);
            let lag = (1..fits.len() - 1).find(|i| {
                fits[*i] > best * 0.92 && fits[*i] >= fits[i - 1] && fits[*i] >= fits[i + 1]
            })?;
            (best > 0.85).then(|| note(rate / (short + lag) as f64))
        })
        .collect()
}

fn main() {
    println!("how much of a note's start plays as sung, ms (45 cents off, Robot)");
    for note in [40.0, 43.0, 48.0, 55.0, 64.0, 74.0] {
        let sung = note + 0.45;
        let voice = sing(RATE, 0.6, 0, |t| if t < 0.1 { f64::NAN } else { sung });
        let raw = VERSIONS.map(|version| {
            let mut off = 0.0;
            run(version, &voice, |moment, reading| {
                let on = (0.1..0.5).contains(&moment);
                let right = reading.state == State::Tuned
                    && (f64::from(reading.heard - reading.sung) + 0.45).abs() < 0.1;
                if on && !right {
                    off += 0.25;
                }
            });
            off
        });
        println!(
            "{:6.0} Hz: {:5.1} quick, {:5.1} careful",
            hz(sung),
            raw[0],
            raw[1]
        );
    }
    println!("\npitch error in a vibrato of 100 cents at 5.5 Hz, cents, typical and 95th");
    for centre in [43.0, 48.0, 55.0, 59.0, 71.0] {
        let sung = |t: f64| centre + (std::f64::consts::TAU * 5.5 * t).sin();
        let voice = sing(RATE, 2.0, 0, sung);
        let [quick, careful] = VERSIONS.map(|version| {
            let mut errors = Vec::new();
            run(version, &voice, |moment, reading| {
                if (0.3..1.9).contains(&moment) && reading.state == State::Tuned {
                    errors.push((f64::from(reading.sung) - sung(moment)).abs() * 100.0);
                }
            });
            (at(&mut errors, 0.5), at(&mut errors, 0.95))
        });
        println!(
            "{:6.0} Hz: {:4.1} / {:4.1} quick, {:4.1} / {:4.1} careful",
            hz(centre),
            quick.0,
            quick.1,
            careful.0,
            careful.1
        );
    }
    println!("\nroughest step against the voice's own, and delay average / most, ms");
    for (vowel, sung) in [(0, 40.45), (0, 45.45), (1, 57.4), (2, 64.55)] {
        let voice = sing(RATE, 1.0, vowel, |_| sung);
        for version in VERSIONS {
            let mut late = Vec::new();
            let out = run(version, &voice, |_, reading| {
                if reading.state == State::Tuned {
                    late.push(f64::from(reading.delay_ms));
                }
            });
            let average = late.iter().sum::<f64>() / late.len() as f64;
            println!(
                "{:6.0} Hz {version:?}: {:.2}, {average:.1} / {:.1}",
                hz(sung),
                roughest(&out[..RATE as usize]) / roughest(&voice),
                at(&mut late, 1.0)
            );
        }
    }
    let Some(path) = std::env::args().nth(1) else {
        return;
    };
    // 16-bit mono or stereo; read as if at 48 kHz, which only shifts it.
    let bytes = std::fs::read(path).expect("a WAV file");
    let start = bytes.windows(4).position(|w| w == b"data").expect("sound") + 8;
    let channels = usize::from(bytes[22]);
    let voice: Vec<f32> = bytes[start..]
        .as_chunks::<2>()
        .0
        .iter()
        .step_by(channels)
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
        .collect();
    let truth = reference(&voice);
    println!("\nthe recording");
    for version in VERSIONS {
        let (mut wrong, mut missed, mut clear) = (0.0, 0.0, 0.0);
        let (mut voiced, mut flips) = (0.0, 0);
        let mut before: Option<i32> = None;
        run(version, &voice, |moment, reading| {
            let real = (moment >= 0.0)
                .then(|| {
                    truth
                        .get((moment * 500.0).round() as usize)
                        .copied()
                        .flatten()
                })
                .flatten();
            if let Some(real) = real {
                clear += 0.25;
                if reading.state != State::Tuned {
                    missed += 0.25;
                } else if (f64::from(reading.sung) - real).abs() > 3.0 {
                    wrong += 0.25;
                }
            }
            if reading.state != State::Tuned {
                before = None;
                return;
            }
            voiced += 0.25;
            if let Some(note) = before {
                flips += u32::from(reading.note != note);
            }
            before = Some(reading.note);
        });
        println!(
            "{version:?}: of {clear:.0} ms that are clearly a note, {wrong:.0} on a wrong pitch and {missed:.0} not noticed; {flips} note changes in {voiced:.0} ms"
        );
    }
}
