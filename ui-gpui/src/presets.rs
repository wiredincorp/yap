//! Chains and compressor settings that come with yap. They use only built-in
//! effects; saving one keeps a copy of your own.

use std::sync::LazyLock;

use serde::Deserialize;

use crate::chain_types::{
    ChainConfig, DelayConfig, DoublerConfig, EffectConfig, EffectKind, EqBand, EqShape, Note,
    ReverbConfig, SaturationConfig,
};

/// A whole vocal sound, kept as data in `assets/vocal-chains.json`. The
/// engine's tests check that each one fits it and how loud it is.
#[derive(Debug, Clone, Deserialize)]
pub struct VocalChain {
    pub name: String,
    pub detail: String,
    pub effects: Vec<EffectConfig>,
}

pub static VOCAL_CHAINS: LazyLock<Vec<VocalChain>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/vocal-chains.json")).unwrap_or_default()
});

pub fn vocal_chain(index: usize) -> ChainConfig {
    ChainConfig {
        bypassed: false,
        effects: VOCAL_CHAINS
            .get(index)
            .map(|chain| chain.effects.clone())
            .unwrap_or_default(),
    }
}

/// Threshold, ratio, knee, attack, release.
pub const STYLES: [(&str, [f32; 5]); 5] = [
    ("Gentle", [-18.0, 2.0, 10.0, 25.0, 180.0]),
    ("Vocal", [-20.0, 3.0, 8.0, 12.0, 140.0]),
    ("Broadcast", [-22.0, 3.5, 6.0, 8.0, 110.0]),
    ("Squash", [-28.0, 6.0, 4.0, 3.0, 90.0]),
    ("Peaks", [-12.0, 8.0, 2.0, 2.0, 80.0]),
];

/// What a delay is called, told from its settings: one short echo, repeating
/// ones, or ones that take turns on each side.
pub const DELAYS: [&str; 3] = ["Slap", "Echo", "Ping-pong"];

pub fn delay_style(delay: &DelayConfig) -> usize {
    if delay.ping_pong {
        2
    } else if delay.note == Note::Free && delay.time_ms <= 180.0 && delay.feedback <= 15.0 {
        0
    } else {
        1
    }
}

/// Switches between them, and leaves alone what already fits.
pub fn set_delay_style(delay: &mut DelayConfig, style: usize) {
    if delay_style(delay) == style {
        return;
    }
    let was_slap = delay_style(delay) == 0;
    delay.ping_pong = style == 2;
    if style == 0 {
        delay.note = Note::Free;
        delay.time_ms = 110.0;
        delay.feedback = 0.0;
        delay.duck_db = 0.0;
    } else if was_slap {
        let usual = DelayConfig::default();
        delay.time_ms = usual.time_ms;
        delay.feedback = usual.feedback;
        delay.duck_db = usual.duck_db;
    }
}

/// The gain that makes up for what a threshold and ratio take away.
pub fn auto_makeup(threshold: f32, ratio: f32) -> f32 {
    let lost = (-12.0 - threshold).max(0.0) * (1.0 - 1.0 / ratio.max(1.0));
    ((lost * 2.0).round() / 2.0).clamp(0.0, 24.0)
}

pub fn apply_style(effect: &mut EffectConfig, style: usize) {
    let [threshold, ratio, knee, attack, release] = STYLES[style].1;
    effect.threshold_db = threshold;
    effect.ratio = ratio;
    effect.knee_db = knee;
    effect.attack_ms = attack;
    effect.release_ms = release;
    effect.gain_db = auto_makeup(threshold, ratio);
}

pub fn style_of(effect: &EffectConfig) -> Option<usize> {
    STYLES
        .iter()
        .position(|(_, [threshold, ratio, knee, attack, release])| {
            effect.threshold_db == *threshold
                && effect.ratio == *ratio
                && effect.knee_db == *knee
                && effect.attack_ms == *attack
                && effect.release_ms == *release
        })
}

/// A new effect with settings that suit a voice.
pub fn new_effect(kind: EffectKind) -> EffectConfig {
    let mut effect = EffectConfig {
        kind,
        ..Default::default()
    };
    match kind {
        EffectKind::Compressor => apply_style(&mut effect, 0),
        EffectKind::Equalizer => {
            effect.frequency_hz = 1000.0;
            effect.bands = Some(vec![
                EqBand {
                    shape: EqShape::LowCut,
                    frequency_hz: 80.0,
                    q: 0.707,
                    ..Default::default()
                },
                EqBand {
                    frequency_hz: 300.0,
                    ..Default::default()
                },
                EqBand {
                    frequency_hz: 3000.0,
                    ..Default::default()
                },
                EqBand {
                    shape: EqShape::HighShelf,
                    frequency_hz: 10_000.0,
                    q: 0.707,
                    ..Default::default()
                },
            ]);
        }
        EffectKind::Gate => effect.hold_ms = 60.0,
        EffectKind::Reverb => {
            effect.mix = 25.0;
            effect.reverb = Some(ReverbConfig::default());
        }
        EffectKind::Delay => {
            effect.mix = 25.0;
            effect.delay = Some(DelayConfig::default());
        }
        EffectKind::Doubler => {
            effect.mix = 35.0;
            effect.doubler = Some(DoublerConfig::default());
        }
        EffectKind::Saturation => effect.saturation = Some(SaturationConfig::default()),
        EffectKind::Tune => crate::tune_editor::new_tune(&mut effect),
        _ => {}
    }
    effect
}

fn high_pass(frequency_hz: f32, slope_db: f32) -> EffectConfig {
    EffectConfig {
        kind: EffectKind::HighPass,
        frequency_hz,
        slope_db,
        ..Default::default()
    }
}

fn gate(threshold_db: f32, range_db: f32, hold_ms: f32, release_ms: f32) -> EffectConfig {
    EffectConfig {
        kind: EffectKind::Gate,
        threshold_db,
        range_db,
        attack_ms: 1.0,
        hold_ms,
        release_ms,
        ..Default::default()
    }
}

fn eq(bands: Vec<EqBand>) -> EffectConfig {
    EffectConfig {
        kind: EffectKind::Equalizer,
        frequency_hz: 1000.0,
        bands: Some(bands),
        ..Default::default()
    }
}

fn band(shape: EqShape, frequency_hz: f32, gain_db: f32, q: f32) -> EqBand {
    EqBand {
        shape,
        frequency_hz,
        gain_db,
        q,
        ..Default::default()
    }
}

fn bell(frequency_hz: f32, gain_db: f32, q: f32) -> EqBand {
    band(EqShape::Bell, frequency_hz, gain_db, q)
}

/// Turns down sibilance only when it gets loud.
fn de_ess(frequency_hz: f32, range_db: f32, threshold_db: f32) -> EqBand {
    EqBand {
        frequency_hz,
        q: 2.0,
        range_db,
        threshold_db,
        ..Default::default()
    }
}

/// A starter's compressor. Makeup is set for the preset, not auto, so every
/// starter lands at the same level when you switch between them; a compressor
/// you add yourself still gets auto makeup from `apply_style`.
fn compressor(style: usize, makeup_db: f32) -> EffectConfig {
    let mut effect = EffectConfig {
        kind: EffectKind::Compressor,
        ..Default::default()
    };
    apply_style(&mut effect, style);
    effect.gain_db = makeup_db;
    effect
}

fn limiter(gain_db: f32, ceiling_db: f32, release_ms: f32) -> EffectConfig {
    EffectConfig {
        kind: EffectKind::Limiter,
        gain_db,
        ceiling_db,
        release_ms,
        ..Default::default()
    }
}

/// The first six keep their names and places, so saved chains and the guide
/// keep pointing at the same starter; Meeting and Singing join at the end.
pub const STARTERS: [(&str, &str); 8] = [
    ("Start fresh", "No effects"),
    ("Clean voice", "Clear and even, for everyday calls"),
    ("Broadcast", "Close and warm, like radio"),
    ("Podcast", "Natural and steady, softer S sounds"),
    ("Noisy room", "Less fan, keyboard, and hum"),
    (
        "Game chat",
        "Cuts through game audio, still sounds like you",
    ),
    ("Meeting", "Steady and clear for work calls"),
    ("Singing", "Keeps your dynamics, gentle polish"),
];

/// Every starter runs high-pass, then suppression and an expander-style gate
/// where it has them, corrective cuts, the compressor, presence and de-ess
/// after compression so they stay put, and the limiter last. Makeup plus
/// limiter gain is +6 dB in each, +3 for Singing and none for Start fresh,
/// so switching mid-sentence does not jump in volume.
pub fn starter(index: usize) -> ChainConfig {
    let effects = match index {
        1 => vec![
            high_pass(75.0, 12.0),
            eq(vec![bell(300.0, -1.5, 1.0)]),
            compressor(0, 3.0),
            eq(vec![bell(3500.0, 1.5, 0.9)]),
            limiter(3.0, -1.0, 150.0),
        ],
        2 => vec![
            high_pass(80.0, 18.0),
            gate(-48.0, -14.0, 80.0, 180.0),
            eq(vec![
                band(EqShape::LowShelf, 110.0, 1.5, 0.707),
                bell(350.0, -2.5, 1.2),
            ]),
            compressor(2, 4.0),
            eq(vec![
                bell(4000.0, 2.0, 0.9),
                band(EqShape::HighShelf, 10_000.0, 1.5, 0.707),
                de_ess(6500.0, -5.0, -30.0),
            ]),
            limiter(2.0, -1.0, 120.0),
        ],
        3 => vec![
            high_pass(70.0, 12.0),
            eq(vec![bell(250.0, -1.5, 1.0)]),
            compressor(1, 3.5),
            eq(vec![bell(5000.0, 1.0, 0.8), de_ess(6000.0, -4.0, -28.0)]),
            limiter(2.5, -1.5, 150.0),
        ],
        4 => vec![
            high_pass(90.0, 18.0),
            EffectConfig {
                kind: EffectKind::NoiseSuppression,
                ..Default::default()
            },
            gate(-42.0, -18.0, 100.0, 200.0),
            eq(vec![bell(400.0, -2.0, 1.0)]),
            compressor(1, 3.0),
            eq(vec![bell(3000.0, 1.5, 1.0), de_ess(6500.0, -5.0, -30.0)]),
            limiter(3.0, -1.0, 120.0),
        ],
        5 => vec![
            high_pass(85.0, 18.0),
            gate(-45.0, -16.0, 60.0, 140.0),
            eq(vec![bell(300.0, -2.0, 1.0)]),
            compressor(2, 4.0),
            eq(vec![
                bell(2500.0, 2.5, 0.8),
                band(EqShape::HighCut, 13_000.0, 0.0, 0.707),
            ]),
            limiter(2.0, -1.0, 90.0),
        ],
        6 => vec![
            high_pass(80.0, 12.0),
            gate(-46.0, -12.0, 100.0, 220.0),
            eq(vec![bell(300.0, -1.5, 1.0)]),
            compressor(0, 3.0),
            eq(vec![bell(3000.0, 1.5, 0.9)]),
            limiter(3.0, -1.0, 150.0),
        ],
        7 => {
            // Gentle, but starting higher so loud notes keep their swing.
            // Tune is separate and stays off; this only polishes.
            let mut comp = compressor(0, 1.5);
            comp.threshold_db = -16.0;
            vec![
                high_pass(60.0, 12.0),
                eq(vec![bell(250.0, -1.0, 0.9)]),
                comp,
                eq(vec![
                    band(EqShape::HighShelf, 11_000.0, 1.5, 0.707),
                    de_ess(7000.0, -3.0, -26.0),
                ]),
                limiter(1.5, -1.5, 180.0),
            ]
        }
        _ => Vec::new(),
    };
    ChainConfig {
        bypassed: false,
        effects,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_at(chain: &ChainConfig, kind: EffectKind) -> Option<usize> {
        chain.effects.iter().position(|e| e.kind == kind)
    }

    #[test]
    fn delay_styles_can_be_told_apart_and_switched() {
        let mut delay = DelayConfig::default();
        assert_eq!(delay_style(&delay), 1);
        for style in [0, 1, 2, 0, 2, 1] {
            set_delay_style(&mut delay, style);
            assert_eq!(delay_style(&delay), style);
        }
        // An echo in step with a tempo stays in step on both sides.
        delay.note = Note::DottedEighth;
        set_delay_style(&mut delay, 2);
        assert_eq!((delay.note, delay_style(&delay)), (Note::DottedEighth, 2));
    }

    #[test]
    fn vocal_chains_are_there_and_end_safely() {
        let names: Vec<_> = VOCAL_CHAINS.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Confession",
                "Lucid",
                "Sugar Rush",
                "Halo",
                "Heartbreak",
                "Orbit"
            ]
        );
        for (index, chain) in VOCAL_CHAINS.iter().enumerate() {
            let effects = vocal_chain(index).effects;
            assert!(!chain.detail.is_empty());
            assert_eq!(effects[0].kind, EffectKind::HighPass, "{}", chain.name);
            assert_eq!(effects.last().unwrap().kind, EffectKind::Limiter);
            assert!(effects.iter().any(|e| e.kind.is_space()));
            // They show off what comes with yap, so they need no plugins.
            assert!(effects.iter().all(|e| e.kind != EffectKind::Plugin));
        }
        assert!(vocal_chain(99).effects.is_empty());
    }

    #[test]
    fn makeup_rounds_to_half_decibels() {
        assert_eq!(auto_makeup(-18.0, 2.0), 3.0);
        assert_eq!(auto_makeup(-20.0, 3.0), 5.5);
        assert_eq!(auto_makeup(-22.0, 3.5), 7.0);
        assert_eq!(auto_makeup(-28.0, 6.0), 13.5);
        assert_eq!(auto_makeup(-12.0, 8.0), 0.0);
        assert_eq!(style_of(&new_effect(EffectKind::Compressor)), Some(0));
    }

    #[test]
    fn apply_style_still_sets_auto_makeup() {
        // Starters override makeup to stay gain-matched; a compressor added
        // by hand, or restyled, still gets the style's auto makeup.
        for (index, (_, [threshold, ratio, ..])) in STYLES.iter().enumerate() {
            let mut effect = new_effect(EffectKind::Compressor);
            apply_style(&mut effect, index);
            assert_eq!(effect.gain_db, auto_makeup(*threshold, *ratio));
            assert_eq!(style_of(&effect), Some(index));
        }
    }

    #[test]
    fn starters_keep_their_places_and_gain_two() {
        let names: Vec<_> = STARTERS.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "Start fresh",
                "Clean voice",
                "Broadcast",
                "Podcast",
                "Noisy room",
                "Game chat",
                "Meeting",
                "Singing",
            ]
        );
        assert!(starter(0).effects.is_empty());
        for (index, (name, _)) in STARTERS.iter().enumerate().skip(1) {
            assert!(!starter(index).effects.is_empty(), "{name}");
        }
    }

    #[test]
    fn starters_round_trip_and_stay_in_range() {
        // Ranges mirror the engine's chain validation, which this crate
        // deliberately does not link.
        for (index, (name, _)) in STARTERS.iter().enumerate() {
            let chain = starter(index);
            let json = serde_json::to_string(&chain).unwrap();
            let back: ChainConfig = serde_json::from_str(&json).unwrap();
            assert_eq!(back, chain, "{name}");
            for effect in &chain.effects {
                assert!(
                    [6.0, 12.0, 18.0, 24.0, 36.0, 48.0, 72.0, 96.0].contains(&effect.slope_db),
                    "{} slope",
                    name
                );
                for (name, value, min, max) in [
                    ("gainDb", effect.gain_db, -60.0, 24.0),
                    ("frequencyHz", effect.frequency_hz, 20.0, 20_000.0),
                    ("q", effect.q, 0.1, 20.0),
                    ("thresholdDb", effect.threshold_db, -100.0, 0.0),
                    ("ratio", effect.ratio, 1.0, 20.0),
                    ("attackMs", effect.attack_ms, 0.1, 200.0),
                    ("releaseMs", effect.release_ms, 5.0, 2000.0),
                    ("ceilingDb", effect.ceiling_db, -24.0, 0.0),
                    ("kneeDb", effect.knee_db, 0.0, 24.0),
                    ("mix", effect.mix, 0.0, 100.0),
                    ("rangeDb", effect.range_db, -100.0, 0.0),
                    ("holdMs", effect.hold_ms, 0.0, 2000.0),
                    ("outputDb", effect.output_db, -30.0, 30.0),
                ] {
                    assert!(
                        value.is_finite() && (min..=max).contains(&value),
                        "{} {name} {value}",
                        name
                    );
                }
                for band in effect.bands.as_deref().unwrap_or_default() {
                    for (name, value, min, max) in [
                        ("band frequencyHz", band.frequency_hz, 20.0, 20_000.0),
                        ("band gainDb", band.gain_db, -30.0, 30.0),
                        ("band q", band.q, 0.1, 40.0),
                        ("band rangeDb", band.range_db, -30.0, 30.0),
                        ("band thresholdDb", band.threshold_db, -80.0, 0.0),
                    ] {
                        assert!(
                            value.is_finite() && (min..=max).contains(&value),
                            "{} {name} {value}",
                            name
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn starters_are_gain_matched() {
        // Makeup plus limiter gain: switching presets should not jump.
        let expected = [0.0, 6.0, 6.0, 6.0, 6.0, 6.0, 6.0, 3.0];
        for (index, want) in expected.iter().enumerate() {
            let chain = starter(index);
            let total: f32 = chain
                .effects
                .iter()
                .filter(|e| matches!(e.kind, EffectKind::Compressor | EffectKind::Limiter))
                .map(|e| e.gain_db)
                .sum();
            assert!(
                (total - want).abs() <= 0.5,
                "{} makeup+limiter {total}, want {want}",
                STARTERS[index].0
            );
        }
    }

    #[test]
    fn starters_keep_their_order_and_limits() {
        for (index, (name, _)) in STARTERS.iter().enumerate().skip(1) {
            let chain = starter(index);
            assert_eq!(chain.effects[0].kind, EffectKind::HighPass, "{name}");
            assert_eq!(
                chain.effects.last().unwrap().kind,
                EffectKind::Limiter,
                "{name}"
            );
            let comp = kind_at(&chain, EffectKind::Compressor).unwrap();
            // Suppression only where it belongs, ahead of the gate.
            match kind_at(&chain, EffectKind::NoiseSuppression) {
                Some(at) => {
                    assert_eq!(index, 4, "{name} suppresses");
                    assert!(at < kind_at(&chain, EffectKind::Gate).unwrap());
                }
                None => assert_ne!(index, 4, "{name} should suppress"),
            }
            if let Some(gate) = kind_at(&chain, EffectKind::Gate) {
                assert!(gate < comp, "{name} gate before compressor");
                // An expander, never a chop: word tails survive.
                let range = chain.effects[gate].range_db;
                assert!(
                    (-18.0..=-12.0).contains(&range),
                    "{name} gate range {range}"
                );
            }
            for (at, effect) in chain.effects.iter().enumerate() {
                for band in effect.bands.as_deref().unwrap_or_default() {
                    assert!(band.gain_db <= 2.5, "{name} boost {}", band.gain_db);
                    if band.is_dynamic() {
                        assert!(at > comp, "{name} de-ess after compressor");
                    }
                }
            }
        }
        // Game chat no longer cuts the voice itself.
        let game = starter(5);
        assert_eq!(game.effects[0].frequency_hz, 85.0);
        // Ceilings: -1 dB, a touch lower where dynamics matter more.
        for (index, ceiling) in [
            (1, -1.0),
            (2, -1.0),
            (3, -1.5),
            (4, -1.0),
            (5, -1.0),
            (6, -1.0),
            (7, -1.5),
        ] {
            let chain = starter(index);
            assert_eq!(chain.effects.last().unwrap().ceiling_db, ceiling);
        }
    }
}
