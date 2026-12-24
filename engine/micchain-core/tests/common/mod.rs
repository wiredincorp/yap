//! A stand-in for a voice and a loudness meter, for judging whole chains.

use micchain_core::chain::{ChainConfig, EffectConfig, EffectKind, EqBand, EqShape};
use serde::Deserialize;
use yap_eq_design::Section;

pub const RATE: u32 = 48_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VocalChain {
    pub name: String,
    /// Not every program that uses this looks at it.
    #[allow(dead_code)]
    pub detail: String,
    pub effects: Vec<EffectConfig>,
}

impl VocalChain {
    pub fn config(&self) -> ChainConfig {
        ChainConfig {
            bypassed: false,
            effects: self.effects.clone(),
        }
    }
}

/// The chains the app offers. The engine refuses fields it doesn't know, so
/// reading them checks that both agree.
pub fn vocal_chains() -> Vec<VocalChain> {
    serde_json::from_str(include_str!("../../../../assets/vocal-chains.json")).unwrap()
}

/// What the app calls "Clean voice", the level its starters agree on.
pub fn clean_voice() -> ChainConfig {
    let bell = |frequency_hz, gain_db, q| EffectConfig {
        kind: EffectKind::Equalizer,
        bands: Some(vec![EqBand {
            shape: EqShape::Bell,
            frequency_hz,
            gain_db,
            q,
            ..Default::default()
        }]),
        ..Default::default()
    };
    ChainConfig {
        bypassed: false,
        effects: vec![
            EffectConfig {
                kind: EffectKind::HighPass,
                frequency_hz: 75.0,
                ..Default::default()
            },
            bell(300.0, -1.5, 1.0),
            EffectConfig {
                kind: EffectKind::Compressor,
                threshold_db: -18.0,
                ratio: 2.0,
                knee_db: 10.0,
                attack_ms: 25.0,
                release_ms: 180.0,
                gain_db: 3.0,
                ..Default::default()
            },
            bell(3500.0, 1.5, 0.9),
            EffectConfig {
                kind: EffectKind::Limiter,
                gain_db: 3.0,
                ceiling_db: -1.0,
                release_ms: 150.0,
                ..Default::default()
            },
        ],
    }
}

/// Syllables of a synthetic voice: pulses at a gliding pitch and some breath
/// through three formants, with pauses between phrases. Both sides alike, as
/// a mono microphone is. `db` is its loudness.
pub fn voice(seconds: usize, db: f32) -> Vec<f32> {
    let rate = f64::from(RATE);
    let formants = [(500.0f32, 0.0f64), (1500.0, -8.0), (2700.0, -12.0)];
    let mut filters = formants.map(|(hz, gain)| {
        let section = Section::design(EqShape::BandPass, hz, 0.0, 6.0, rate);
        (section, 10f64.powf(gain / 20.0), [0.0f64; 2])
    });
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut phase = 0.0f64;
    let mono: Vec<f32> = (0..seconds * RATE as usize)
        .map(|index| {
            let t = index as f64 / rate;
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let noise = (state >> 11) as f64 / (1u64 << 52) as f64 - 1.0;
            // Four syllables a second; every fourth second is a pause.
            let syllable = (t * 4.0).fract();
            let loud = 0.6 + 0.4 * (t * 1.7).sin();
            let envelope = if t % 4.0 > 3.2 {
                0.0
            } else {
                (syllable * std::f64::consts::PI).sin().powi(2) * loud
            };
            phase += (150.0 + 40.0 * (t * 2.3).sin()) / rate;
            let pulse = if phase >= 1.0 {
                phase -= 1.0;
                12.0
            } else {
                0.0
            };
            let source = (pulse + 0.15 * noise) * envelope;
            let mut out = 0.03 * noise * envelope;
            for (section, gain, z) in &mut filters {
                let y = section.b[0] * source + z[0];
                z[0] = section.b[1] * source - section.a[0] * y + z[1];
                z[1] = section.b[2] * source - section.a[1] * y;
                out += y * *gain;
            }
            out as f32
        })
        .collect();
    let stereo: Vec<f32> = mono.iter().flat_map(|x| [*x; 2]).collect();
    at_loudness(stereo, db)
}

pub fn at_loudness(mut stereo: Vec<f32>, db: f32) -> Vec<f32> {
    let gain = 10f64.powf((f64::from(db) - loudness(&stereo)) / 20.0) as f32;
    stereo.iter_mut().for_each(|x| *x *= gain);
    stereo
}

/// How loud interleaved stereo at 48 kHz is, in LUFS as in ITU-R BS.1770:
/// weighted like an ear, and without the pauses.
pub fn loudness(stereo: &[f32]) -> f64 {
    let rate = f64::from(RATE);
    let shape = [
        Section::design(EqShape::HighShelf, 1682.0, 4.0, 0.7072, rate),
        Section::design(EqShape::LowCut, 38.0, 0.0, 0.5, rate),
    ];
    let mut z = [[[0.0f64; 2]; 2]; 2];
    let weighted: Vec<f64> = stereo
        .as_chunks::<2>()
        .0
        .iter()
        .map(|frame| {
            let mut power = 0.0;
            for side in 0..2 {
                let mut x = f64::from(frame[side]);
                for (section, z) in shape.iter().zip(&mut z) {
                    let z = &mut z[side];
                    let y = section.b[0] * x + z[0];
                    z[0] = section.b[1] * x - section.a[0] * y + z[1];
                    z[1] = section.b[2] * x - section.a[1] * y;
                    x = y;
                }
                power += x * x;
            }
            power
        })
        .collect();
    let blocks: Vec<f64> = weighted
        .windows(19_200)
        .step_by(4800)
        .map(|w| w.iter().sum::<f64>() / w.len() as f64)
        .collect();
    let mean = |over: f64| {
        let (sum, count) = blocks
            .iter()
            .filter(|b| **b > over)
            .fold((0.0, 0), |(sum, count), b| (sum + b, count + 1));
        if count == 0 {
            0.0
        } else {
            sum / f64::from(count)
        }
    };
    let gate = mean(1e-7) * 0.1;
    -0.691 + 10.0 * mean(gate.max(1e-7)).max(1e-12).log10()
}
