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
        let before = out[..2000].iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
        assert!(before < 1e-4, "{}: {before}", chain.name);
        let first = out[2000].abs();
        assert!(first > 0.05, "{}: {first}", chain.name);
    }
}

#[test]
fn switching_between_them_keeps_the_volume() {
    // A normal voice; a quiet or loud one moves them together.
    let input = voice(16, -26.0);
    let reference = loudness(&play(&clean_voice(), &input));
    let mut wrong = Vec::new();
    for chain in vocal_chains() {
        let out = play(&chain.config(), &input);
        let off = loudness(&out) - reference;
        let peak = out.iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
        println!(
            "{:<11} {off:+.2} LU, peak {:.1} dB",
            chain.name,
            20.0 * peak.log10()
        );
        if off.abs() > 1.0 {
            wrong.push(chain.name.clone());
        }
        // The limiter is last and holds.
        assert!(peak <= 0.892, "{}: {peak}", chain.name);
    }
    assert!(wrong.is_empty(), "too loud or too quiet: {wrong:?}");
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

/// The app describes chains with types of its own.
#[path = "../../../ui-gpui/src/chain_types.rs"]
#[allow(dead_code)]
mod app;

#[test]
fn the_app_and_the_engine_mean_the_same() {
    use app::EffectKind as Kind;
    // Everything filled in, and nothing at a value that is left out.
    let mut effect = app::EffectConfig {
        parallel: true,
        reverb: Some(app::ReverbConfig::default()),
        delay: Some(app::DelayConfig {
            ping_pong: true,
            throw: true,
            throwing: true,
            ..Default::default()
        }),
        doubler: Some(app::DoublerConfig::default()),
        saturation: Some(app::SaturationConfig::default()),
        ..Default::default()
    };
    for kind in [Kind::Reverb, Kind::Delay, Kind::Doubler, Kind::Saturation] {
        for (style, saturation) in [
            (app::ReverbStyle::Plate, app::SaturationStyle::Tube),
            (app::ReverbStyle::Hall, app::SaturationStyle::Console),
            (app::ReverbStyle::Room, app::SaturationStyle::Tape),
            (app::ReverbStyle::Room, app::SaturationStyle::Exciter),
        ] {
            effect.kind = kind;
            effect.reverb.as_mut().unwrap().style = style;
            effect.saturation.as_mut().unwrap().style = saturation;
            let sent = serde_json::to_value(&effect).unwrap();
            let read: micchain_core::chain::EffectConfig =
                serde_json::from_value(sent.clone()).unwrap();
            assert_eq!(serde_json::to_value(&read).unwrap(), sent);
        }
    }
    use app::{Character, Note};
    for character in [Character::Smooth, Character::Punchy, Character::Glue] {
        effect.character = character;
        for note in [
            Note::Free,
            Note::Half,
            Note::Quarter,
            Note::DottedEighth,
            Note::Eighth,
            Note::EighthTriplet,
            Note::Sixteenth,
        ] {
            effect.delay.as_mut().unwrap().note = note;
            let sent = serde_json::to_value(&effect).unwrap();
            let read: micchain_core::chain::EffectConfig =
                serde_json::from_value(sent.clone()).unwrap();
            assert_eq!(serde_json::to_value(&read).unwrap(), sent);
        }
    }
    // What one leaves out, the other fills in with the same.
    let same = |ours: serde_json::Value, theirs: serde_json::Value| assert_eq!(ours, theirs);
    use micchain_core::{saturation as s, space};
    same(
        serde_json::to_value(app::ReverbConfig::default()).unwrap(),
        serde_json::to_value(space::ReverbConfig::default()).unwrap(),
    );
    same(
        serde_json::to_value(app::DelayConfig::default()).unwrap(),
        serde_json::to_value(space::DelayConfig::default()).unwrap(),
    );
    same(
        serde_json::to_value(app::DoublerConfig::default()).unwrap(),
        serde_json::to_value(space::DoublerConfig::default()).unwrap(),
    );
    same(
        serde_json::to_value(app::SaturationConfig::default()).unwrap(),
        serde_json::to_value(s::SaturationConfig::default()).unwrap(),
    );
}
