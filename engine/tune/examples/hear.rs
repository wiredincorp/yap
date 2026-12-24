//! Runs a 16-bit mono WAV through Tune and writes what comes out, with a line
//! per millisecond of what Tune heard. For real voices, which the synthetic
//! ones in the tests cannot stand in for.
//!
//!     cargo run --release --example hear -- in.wav out.wav heard.csv [speed]

use std::{fs, io::Write};
use yap_tune::{Settings, Tuner, Version};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytes = fs::read(&args[0]).expect("the WAV");
    let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let data = bytes
        .windows(4)
        .position(|w| w == b"data")
        .expect("a data chunk")
        + 8;
    let mut voice: Vec<f32> = bytes[data..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
        .collect();
    let mut tuner = Tuner::new(rate, Version::Quick);
    tuner.set(Settings {
        speed_ms: args.get(3).map_or(0.0, |s| s.parse().expect("a speed")),
        ..Settings::default()
    });
    let mut heard = fs::File::create(&args[2]).expect("the CSV");
    let block = rate as usize / 1000;
    for (index, part) in voice.chunks_mut(block).enumerate() {
        tuner.process(part, None);
        writeln!(heard, "{index},{:?}", tuner.reading()).unwrap();
    }
    let mut out = bytes[..data].to_vec();
    for sample in voice {
        out.extend(((sample * 32767.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes());
    }
    fs::write(&args[1], out).expect("the output");
}
