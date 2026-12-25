//! The app keeps its own copy of the chain types and its starter presets, so it
//! does not link the audio engine. This holds that copy to the engine's: it
//! compiles the app's files and passes what they make through the real types.

use micchain_core::chain as engine;
use serde_json::{Value, json};

#[allow(dead_code)]
#[path = "../../../ui-gpui/src/chain_types.rs"]
mod chain_types;
#[allow(dead_code)]
#[path = "../../../ui-gpui/src/presets.rs"]
mod presets;
/// What presets.rs needs of the app's editor, which draws and so stays out.
mod tune_editor {
    pub fn new_tune(effect: &mut crate::chain_types::EffectConfig) {
        effect.tune = Some(crate::chain_types::TuneConfig::default());
    }
}

use chain_types::EffectKind as App;
use engine::EffectKind as Engine;

/// A kind added to the app stops this from compiling until the engine has it.
fn to_engine(kind: App) -> Engine {
    match kind {
        App::Gain => Engine::Gain,
        App::HighPass => Engine::HighPass,
        App::Equalizer => Engine::Equalizer,
        App::Gate => Engine::Gate,
        App::Compressor => Engine::Compressor,
        App::Limiter => Engine::Limiter,
        App::Plugin => Engine::Plugin,
        App::NoiseSuppression => Engine::NoiseSuppression,
        App::Pitch => Engine::Pitch,
        App::Reverb => Engine::Reverb,
        App::Delay => Engine::Delay,
        App::Doubler => Engine::Doubler,
        App::Saturation => Engine::Saturation,
        App::Tune => Engine::Tune,
    }
}

/// And one added to the engine, until the app has it.
fn to_app(kind: Engine) -> App {
    match kind {
        Engine::Gain => App::Gain,
        Engine::HighPass => App::HighPass,
        Engine::Equalizer => App::Equalizer,
        Engine::Gate => App::Gate,
        Engine::Compressor => App::Compressor,
        Engine::Limiter => App::Limiter,
        Engine::Plugin => App::Plugin,
        Engine::NoiseSuppression => App::NoiseSuppression,
        Engine::Pitch => App::Pitch,
        Engine::Reverb => App::Reverb,
        Engine::Delay => App::Delay,
        Engine::Doubler => App::Doubler,
        Engine::Saturation => App::Saturation,
        Engine::Tune => App::Tune,
    }
}

const KINDS: [App; 14] = [
    App::Gain,
    App::HighPass,
    App::Equalizer,
    App::Gate,
    App::Compressor,
    App::Limiter,
    App::Plugin,
    App::NoiseSuppression,
    App::Pitch,
    App::Reverb,
    App::Delay,
    App::Doubler,
    App::Saturation,
    App::Tune,
];

/// What the engine makes of a chain from the app, and the other way around.
fn both_ways(chain: &Value) -> (Value, Value) {
    let in_engine: engine::ChainConfig = serde_json::from_value(chain.clone()).unwrap();
    let in_app: chain_types::ChainConfig = serde_json::from_value(chain.clone()).unwrap();
    (
        serde_json::to_value(in_engine).unwrap(),
        serde_json::to_value(in_app).unwrap(),
    )
}

#[test]
fn every_kind_has_the_same_name_and_defaults() {
    for kind in KINDS {
        assert_eq!(to_app(to_engine(kind)), kind);
        assert_eq!(
            serde_json::to_value(kind).unwrap(),
            serde_json::to_value(to_engine(kind)).unwrap()
        );
        let (in_engine, in_app) =
            both_ways(&json!({ "bypassed": false, "effects": [{ "kind": kind }] }));
        assert_eq!(in_engine, in_app, "{kind:?}");
    }
}

#[test]
fn every_setting_survives_the_way_to_the_engine() {
    // Nothing at its default, so a setting only one side knows shows up.
    let effect = chain_types::EffectConfig {
        kind: App::Equalizer,
        enabled: false,
        gain_db: 1.5,
        frequency_hz: 2.5,
        q: 3.5,
        threshold_db: -4.5,
        ratio: 5.5,
        attack_ms: 6.5,
        release_ms: 7.5,
        ceiling_db: -8.5,
        slope_db: 24.0,
        knee_db: 9.5,
        mix: 10.5,
        range_db: -11.5,
        hold_ms: 12.5,
        inline: true,
        high_quality: true,
        voice_aware: true,
        bands: Some(vec![chain_types::EqBand {
            shape: chain_types::EqShape::HighShelf,
            enabled: false,
            frequency_hz: 1.5,
            gain_db: 2.5,
            q: 3.5,
            slope_db: 24.0,
            range_db: 4.5,
            threshold_db: -5.5,
            placement: chain_types::Placement::Mid,
        }]),
        output_db: 13.5,
        semitones: 14.5,
        character: chain_types::Character::Glue,
        parallel: true,
        reverb: Some(chain_types::ReverbConfig {
            style: chain_types::ReverbStyle::Hall,
            decay_s: 1.5,
            pre_delay_ms: 2.5,
            size: 3.5,
            high_cut_hz: 4.5,
            low_cut_hz: 5.5,
            duck_db: 6.5,
        }),
        delay: Some(chain_types::DelayConfig {
            time_ms: 1.5,
            note: chain_types::Note::DottedEighth,
            bpm: 2.5,
            feedback: 3.5,
            ping_pong: true,
            low_cut_hz: 4.5,
            high_cut_hz: 5.5,
            drive: 6.5,
            duck_db: 7.5,
            throw: true,
            throwing: true,
        }),
        doubler: Some(chain_types::DoublerConfig {
            cents: 1.5,
            spacing_ms: 2.5,
            width: 3.5,
            low_cut_hz: 4.5,
        }),
        saturation: Some(chain_types::SaturationConfig {
            style: chain_types::SaturationStyle::Exciter,
            drive_db: 1.5,
            focus_hz: 2.5,
        }),
        tune: Some(chain_types::TuneConfig {
            speed_ms: 1.5,
            tonic: 2,
            scale: chain_types::Scale::Blues,
            notes: 3,
            through: 4,
            two_versions: true,
        }),
        label: Some("label".into()),
        plugin: Some(chain_types::PluginRef {
            id: "id".into(),
            path: "path".into(),
            class_id: "class".into(),
            name: "name".into(),
            vendor: "vendor".into(),
            state: Some("state".into()),
            controller_state: Some("controller".into()),
        }),
    };
    let chain = serde_json::to_value(chain_types::ChainConfig {
        bypassed: true,
        effects: vec![effect],
    })
    .unwrap();
    let (in_engine, in_app) = both_ways(&chain);
    assert_eq!(in_engine, chain, "the engine keeps every setting");
    assert_eq!(in_app, chain);
}

#[test]
fn the_engine_takes_every_starter_preset() {
    for (index, (name, _)) in presets::STARTERS.iter().enumerate() {
        let chain = serde_json::to_value(presets::starter(index)).unwrap();
        let chain: engine::ChainConfig = serde_json::from_value(chain).unwrap();
        assert_eq!(chain.validate(), Ok(()), "{name}");
    }
    for index in 0..presets::VOCAL_CHAINS.len() {
        let chain = serde_json::to_value(presets::vocal_chain(index)).unwrap();
        let chain: engine::ChainConfig = serde_json::from_value(chain).unwrap();
        assert_eq!(chain.validate(), Ok(()), "vocal chain {index}");
    }
}
