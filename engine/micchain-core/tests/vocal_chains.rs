//! The vocal chains the app offers, run through the engine.

mod common;

use common::{RATE, clean_voice, loudness, vocal_chains, voice};
use micchain_core::chain::{ChainConfig, ChainProcessor};

fn play(config: &ChainConfig, input: &[f32]) -> Vec<f32> {
    let mut processor = ChainProcessor::new(config.prepare(RATE).unwrap(), RATE);
    let mut out = input.to_vec();
    for block in out.chunks_mut(960) {
        processor.process(block);
    }
    out
}

#[test]
fn they_fit_the_engine_and_add_no_delay() {
    let chains = vocal_chains();
    assert_eq!(chains.len(), 6);
    for chain in &chains {
        assert!(!chain.detail.is_empty());
        chain.config().validate().unwrap();
        assert_eq!(
            chain.config().effect_latency_samples(RATE),
            0,
            "{}",
            chain.name
        );
        // The click itself comes out in the very sample it went in.
        let mut click = vec![0.0f32; 9600];
        click[2000] = 0.25;
        click[2001] = 0.25;
        let out = play(&chain.config(), &click);
        assert!(out[..2000].iter().all(|x| x.abs() < 1e-4));
        let first = out[2000].abs();
        assert!(first > 0.05, "{}: {first}", chain.name);
    }
}

#[test]
fn switching_between_them_keeps_the_volume() {
    // A normal voice; a quiet or loud one moves them together.
    let input = voice(16, -26.0);
    let reference = loudness(&play(&clean_voice(), &input));
    for chain in vocal_chains() {
        let out = play(&chain.config(), &input);
        let off = loudness(&out) - reference;
        let peak = out.iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
        println!("{:<11} {off:+.2} LU, peak {:.1} dB", chain.name, 20.0 * peak.log10());
        assert!(off.abs() <= 1.0, "{}: {off:+.2} LU", chain.name);
        // The limiter is last and holds.
        assert!(peak <= 0.892, "{}: {peak}", chain.name);
    }
}

#[test]
fn they_hold_from_one_speaker() {
    let input = voice(12, -26.0);
    for chain in vocal_chains() {
        let out = play(&chain.config(), &input);
        let mono: Vec<f32> = out
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|f| [0.5 * (f[0] + f[1]); 2])
            .collect();
        let lost = loudness(&out) - loudness(&mono);
        assert!(lost < 1.5, "{} loses {lost:.2} LU in mono", chain.name);
    }
}
