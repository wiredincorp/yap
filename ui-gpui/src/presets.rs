//! Chains and compressor settings that come with yap. They use only built-in
//! effects; saving one keeps a copy of your own.

use crate::chain_types::{ChainConfig, EffectConfig, EffectKind, EqBand, EqShape};

/// Threshold, ratio, knee, attack, release.
pub const STYLES: [(&str, [f32; 5]); 5] = [
    ("Gentle", [-18.0, 2.0, 8.0, 20.0, 150.0]),
    ("Vocal", [-22.0, 3.0, 6.0, 8.0, 120.0]),
    ("Broadcast", [-26.0, 4.0, 6.0, 4.0, 80.0]),
    ("Squash", [-32.0, 8.0, 3.0, 1.0, 50.0]),
    ("Peaks", [-10.0, 10.0, 0.0, 1.0, 60.0]),
];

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

fn compressor(style: usize) -> EffectConfig {
    let mut effect = EffectConfig {
        kind: EffectKind::Compressor,
        ..Default::default()
    };
    apply_style(&mut effect, style);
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

pub const STARTERS: [(&str, &str); 6] = [
    ("Start fresh", "No effects"),
    ("Clean voice", "Less rumble, clear and even"),
    ("Broadcast", "Close and warm, like radio"),
    ("Podcast", "Natural, softer S sounds"),
    ("Noisy room", "Less fan noise and hum"),
    ("Game chat", "Stands out over game audio"),
];

pub fn starter(index: usize) -> ChainConfig {
    let effects = match index {
        1 => vec![
            high_pass(80.0, 12.0),
            eq(vec![bell(300.0, -2.0, 1.0), bell(3500.0, 2.0, 0.9)]),
            compressor(0),
            limiter(0.0, -1.0, 150.0),
        ],
        2 => vec![
            high_pass(90.0, 18.0),
            gate(-50.0, -20.0, 60.0, 150.0),
            eq(vec![
                band(EqShape::LowShelf, 120.0, 2.0, 0.707),
                bell(350.0, -3.0, 1.2),
                bell(4000.0, 3.0, 0.9),
                band(EqShape::HighShelf, 10_000.0, 2.0, 0.707),
                de_ess(6500.0, -6.0, -32.0),
            ]),
            compressor(2),
            limiter(4.0, -1.0, 120.0),
        ],
        3 => vec![
            high_pass(70.0, 12.0),
            eq(vec![
                bell(250.0, -2.0, 1.0),
                bell(5000.0, 1.5, 0.8),
                de_ess(6000.0, -5.0, -30.0),
            ]),
            compressor(1),
            limiter(2.0, -1.5, 150.0),
        ],
        4 => vec![
            high_pass(100.0, 24.0),
            EffectConfig {
                kind: EffectKind::NoiseSuppression,
                ..Default::default()
            },
            gate(-40.0, -100.0, 80.0, 150.0),
            eq(vec![
                bell(400.0, -2.0, 1.0),
                bell(3000.0, 2.0, 1.0),
                de_ess(6500.0, -6.0, -30.0),
            ]),
            compressor(1),
            limiter(4.0, -1.0, 120.0),
        ],
        5 => vec![
            high_pass(120.0, 24.0),
            gate(-45.0, -30.0, 60.0, 120.0),
            eq(vec![
                bell(2500.0, 3.0, 0.8),
                band(EqShape::HighCut, 12_000.0, 0.0, 0.707),
            ]),
            compressor(2),
            limiter(8.0, -1.0, 80.0),
        ],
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

    #[test]
    fn makeup_rounds_to_half_decibels() {
        assert_eq!(auto_makeup(-18.0, 2.0), 3.0);
        assert_eq!(auto_makeup(-10.0, 10.0), 0.0);
        assert_eq!(style_of(&new_effect(EffectKind::Compressor)), Some(0));
    }
}
