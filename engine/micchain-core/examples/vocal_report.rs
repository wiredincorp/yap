//! What the vocal effects and chains cost and how loud they are.
//!
//! `cargo run --release -p micchain-core --example vocal_report [voice.wav] [folder]`
//!
//! With a recording (16-bit PCM at 48 kHz) it judges loudness on that instead
//! of a synthetic voice, and with a folder it writes what each chain makes of
//! it there.

#[path = "../tests/common/mod.rs"]
mod common;

use common::{RATE, at_loudness, clean_voice, loudness, vocal_chains, voice};
use micchain_core::chain::{ChainConfig, ChainProcessor, EffectConfig, EffectKind};
use std::path::Path;
use std::time::{Duration, Instant};

/// Reads a 16-bit PCM file as stereo.
fn read(path: &str) -> Vec<f32> {
    let data = std::fs::read(path).expect("the recording opens");
    let channels = u16::from_le_bytes([data[22], data[23]]);
    let rate = u32::from_le_bytes([data[24], data[25], data[26], data[27]]);
    assert_eq!(rate, RATE, "the recording must be at 48 kHz");
    let start = data
        .windows(4)
        .position(|w| w == b"data")
        .expect("it is a wave file")
        + 8;
    let samples = data[start..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0);
    if channels == 1 {
        samples.flat_map(|x| [x, x]).collect()
    } else {
        samples.collect()
    }
}

fn write(path: &Path, stereo: &[f32]) {
    let bytes = stereo.len() as u32 * 2;
    let mut out = Vec::with_capacity(bytes as usize + 44);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 4).to_le_bytes());
    out.extend(4u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    for x in stereo {
        out.extend(((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, out).expect("the folder can be written to");
}

/// The quietest of three goes, as other programs only ever make it slower.
fn play(config: &ChainConfig, input: &[f32], frames: usize) -> (Vec<f32>, f64, Duration) {
    let mut goes: Vec<_> = (0..3).map(|_| play_once(config, input, frames)).collect();
    goes.sort_by(|a, b| a.1.total_cmp(&b.1));
    let longest = goes.iter().map(|go| go.2).min().unwrap_or_default();
    let (out, share, _) = goes.swap_remove(0);
    (out, share, longest)
}

/// Plays `input` in blocks of `frames` and returns it with the share of one
/// core it took and the longest block.
fn play_once(config: &ChainConfig, input: &[f32], frames: usize) -> (Vec<f32>, f64, Duration) {
    let mut processor = ChainProcessor::new(config.prepare(RATE).unwrap(), RATE);
    let mut out = input.to_vec();
    let (mut total, mut longest) = (Duration::ZERO, Duration::ZERO);
    for block in out.chunks_mut(frames * 2) {
        let start = Instant::now();
        processor.process(block);
        let took = start.elapsed();
        total += took;
        longest = longest.max(took);
    }
    let seconds = input.len() as f64 / 2.0 / f64::from(RATE);
    (out, total.as_secs_f64() / seconds * 100.0, longest)
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let recording = arguments.next();
    let folder = arguments.next();
    let input = match &recording {
        Some(path) => at_loudness(read(path), -26.0),
        None => voice(20, -26.0),
    };

    println!("Share of one core at 48 kHz, in blocks of 10 ms and of 1.3 ms (64 frames)\n");
    let one = |kind| ChainConfig {
        bypassed: false,
        effects: vec![EffectConfig {
            kind,
            mix: 50.0,
            ..Default::default()
        }],
    };
    for (name, kind) in [
        ("Reverb", EffectKind::Reverb),
        ("Delay", EffectKind::Delay),
        ("Doubler", EffectKind::Doubler),
        ("Saturation", EffectKind::Saturation),
        ("Tune", EffectKind::Tune),
    ] {
        let (_, long, _) = play(&one(kind), &input, 480);
        let (_, short, longest) = play(&one(kind), &input, 64);
        println!("{name:<12} {long:.2}%  {short:.2}%  longest short block {longest:.0?}");
    }

    let clean = clean_voice();
    let (reference, ..) = play(&clean, &input, 480);
    let reference = loudness(&reference);
    println!("\nWhole chains; loudness against Clean voice ({reference:.1} LUFS)\n");
    for chain in vocal_chains() {
        let config = chain.config();
        let (out, long, _) = play(&config, &input, 480);
        let (_, short, longest) = play(&config, &input, 64);
        let off = loudness(&out) - reference;
        let delay = config.effect_latency_samples(RATE);
        println!(
            "{:<12} {long:.2}%  {short:.2}%  longest short block {longest:.0?}  delay {delay}  {off:+.2} LU",
            chain.name
        );
        if let Some(folder) = &folder {
            write(&Path::new(folder).join(format!("{}.wav", chain.name)), &out);
        }
    }
}
