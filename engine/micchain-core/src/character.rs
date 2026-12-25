//! Compressors with a character of their own, beside the plain one in
//! [`crate::chain`]: how they hear the level and how they let go.
//!
//! All of them work on the level in dB, hear both sides as one, and add no
//! delay.

use crate::saturation::soft_clip;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Character {
    /// Does just what its settings say.
    #[default]
    Clean,
    /// Follows the loudness rather than the peaks and lets go in two steps:
    /// quickly at first, then slowly. For singing.
    Smooth,
    /// Grabs peaks at once and adds a little grit. For words that must cut
    /// through.
    Punchy,
    /// Lets go as slowly as the passage allows, so a whole take sits
    /// together.
    Glue,
}

impl Character {
    pub fn is_clean(&self) -> bool {
        *self == Self::Clean
    }
}

pub struct Settings {
    pub character: Character,
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
    pub mix: f32,
}

#[derive(Clone, Copy)]
pub struct Compressor {
    character: Character,
    threshold_db: f32,
    slope: f32,
    knee_db: f32,
    /// Smooths the level it hears; 0 hears peaks.
    hearing: f32,
    attack: f32,
    fast: f32,
    slow: f32,
    makeup: f32,
    mix: f32,
    /// Peaks below this need no work at all.
    quiet: f32,
    heard: f32,
    /// How far it turns down now, in dB: what lets go quickly and slowly.
    reduction: [f32; 2],
    before: [f32; 2],
}

/// Share of the reduction that a smooth one lets go of slowly.
const SLOW_SHARE: f32 = 0.45;
/// How hard and how much a punchy one drives what it lets through.
const GRIT_PUSH: f32 = 1.6;
const GRIT: f32 = 0.35;

impl Compressor {
    pub fn new(settings: &Settings, rate: u32) -> Self {
        let coefficient = |ms: f32| (-1000.0 / (ms * rate as f32)).exp();
        let (attack, release) = (settings.attack_ms, settings.release_ms);
        // Hearing, attack, quick and slow release, and knee.
        let (hearing, attack, fast, slow, knee_db) = match settings.character {
            Character::Clean => (0.0, attack, release, release, settings.knee_db),
            Character::Smooth => (
                coefficient(8.0),
                attack.max(5.0),
                release * 0.6,
                release * 6.0,
                settings.knee_db.max(10.0),
            ),
            Character::Punchy => (
                0.0,
                attack * 0.2,
                release * 0.7,
                release * 0.7,
                settings.knee_db,
            ),
            Character::Glue => (
                coefficient(4.0),
                attack.max(3.0),
                release * 0.7,
                release * 5.0,
                settings.knee_db.max(6.0),
            ),
        };
        let quiet = 10f32.powf((settings.threshold_db - knee_db * 0.5) / 20.0);
        Self {
            character: settings.character,
            threshold_db: settings.threshold_db,
            slope: 1.0 - 1.0 / settings.ratio,
            knee_db,
            hearing,
            attack: coefficient(attack.max(0.02)),
            fast: coefficient(fast),
            slow: coefficient(slow),
            makeup: 10f32.powf(settings.makeup_db / 20.0),
            mix: settings.mix / 100.0,
            quiet,
            heard: 0.0,
            reduction: [0.0; 2],
            before: [0.0; 2],
        }
    }

    /// Goes on from where another one was.
    pub fn keep_history(&mut self, old: &Self) {
        self.heard = old.heard;
        self.reduction = old.reduction;
        self.before = old.before;
    }

    /// How far a steady level is turned down, in dB.
    fn wanted(&self, level: f32) -> f32 {
        if level <= self.quiet {
            return 0.0;
        }
        let over = 20.0 * level.log10() - self.threshold_db;
        let half = self.knee_db * 0.5;
        if over >= half {
            self.slope * over
        } else {
            let into = over + half;
            self.slope * into * into / (2.0 * self.knee_db.max(1e-3))
        }
    }

    /// Returns the highest input and the furthest it turned down, in dB.
    pub fn process(&mut self, left: &mut [f64], right: &mut [f64]) -> (f32, f32) {
        let (mut peak, mut furthest) = (0.0f32, 0.0f32);
        for (l, r) in left.iter_mut().zip(right) {
            let input = l.abs().max(r.abs()) as f32;
            peak = peak.max(input);
            // Loudness is power; √2 makes a steady tone read as its peak.
            let level = if self.hearing > 0.0 {
                let power = 2.0 * input * input * 0.5;
                self.heard = power + self.hearing * (self.heard - power);
                (self.heard * 2.0).sqrt()
            } else {
                input
            };
            let wanted = self.wanted(level);
            let turn = |now: f32, release: f32| {
                let rate = if wanted > now { self.attack } else { release };
                let next = wanted + rate * (now - wanted);
                if next < 1e-6 { 0.0 } else { next }
            };
            let [fast, slow] = self.reduction;
            self.reduction = [turn(fast, self.fast), turn(slow, self.slow)];
            let [fast, slow] = self.reduction;
            let reduction = match self.character {
                Character::Smooth => fast + (slow - fast) * SLOW_SHARE,
                Character::Glue => fast.max(slow * 0.7),
                _ => fast,
            };
            furthest = furthest.max(reduction);
            let gain = if reduction > 0.0 {
                (-reduction * (std::f32::consts::LN_10 / 20.0)).exp()
            } else {
                1.0
            };
            let gain = f64::from(1.0 + self.mix * (gain * self.makeup - 1.0));
            *l *= gain;
            *r *= gain;
            if self.character == Character::Punchy {
                // Only as gritty as it is busy.
                let grit = GRIT * self.mix * (reduction / 6.0).min(1.0);
                for (sample, before) in [l, r].into_iter().zip(&mut self.before) {
                    let x = *sample as f32 * GRIT_PUSH;
                    let bent = soft_clip(x, *before) - 0.5 * (x + *before);
                    *before = x;
                    *sample += f64::from(grit * bent / GRIT_PUSH);
                }
            }
        }
        (peak, furthest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const ALL: [Character; 3] = [Character::Smooth, Character::Punchy, Character::Glue];

    fn compressor(character: Character) -> Compressor {
        Compressor::new(
            &Settings {
                character,
                threshold_db: -20.0,
                ratio: 4.0,
                knee_db: 6.0,
                attack_ms: 10.0,
                release_ms: 100.0,
                makeup_db: 0.0,
                mix: 100.0,
            },
            RATE,
        )
    }

    /// Plays a tone at `db` (peak) and returns the reduction after each ms.
    fn play(compressor: &mut Compressor, db: f32, ms: usize) -> Vec<f32> {
        let gain = 10f64.powf(f64::from(db) / 20.0);
        (0..ms)
            .map(|at| {
                let mut left: Vec<f64> = (0..48)
                    .map(|i| {
                        gain * (std::f64::consts::TAU * 1000.0 * (at * 48 + i) as f64 / 48_000.0)
                            .sin()
                    })
                    .collect();
                let mut right = left.clone();
                compressor.process(&mut left, &mut right);
                assert_eq!(left, right);
                match compressor.character {
                    Character::Smooth => {
                        compressor.reduction[0]
                            + (compressor.reduction[1] - compressor.reduction[0]) * SLOW_SHARE
                    }
                    Character::Glue => compressor.reduction[0].max(compressor.reduction[1] * 0.7),
                    _ => compressor.reduction[0],
                }
            })
            .collect()
    }

    #[test]
    fn each_settles_near_its_ratio_and_leaves_quiet_alone() {
        for character in ALL {
            let mut quiet = compressor(character);
            assert!(play(&mut quiet, -40.0, 300).iter().all(|r| *r == 0.0));
            let settled = *play(&mut compressor(character), -8.0, 600).last().unwrap();
            // 12 dB over at 4:1 is 9 dB; a detector on peaks rides a little lower.
            assert!((6.5..=9.5).contains(&settled), "{character:?}: {settled}");
        }
    }

    #[test]
    fn they_grab_and_let_go_in_their_own_ways() {
        let after = |character: Character, ms: usize| {
            let mut c = compressor(character);
            let full = *play(&mut c, -8.0, 600).last().unwrap();
            play(&mut c, -60.0, ms).last().unwrap() / full
        };
        let grabbed = |character| {
            let trace = play(&mut compressor(character), -8.0, 600);
            let full = *trace.last().unwrap();
            trace.iter().position(|r| *r > full * 0.6).unwrap()
        };
        assert!(grabbed(Character::Punchy) < grabbed(Character::Glue));
        assert!(grabbed(Character::Punchy) < grabbed(Character::Smooth));
        // After 300 ms the punchy one is done; the others still hold on.
        assert!(after(Character::Punchy, 300) < 0.05);
        assert!(after(Character::Smooth, 300) > 0.15);
        assert!(after(Character::Glue, 300) > 0.2);
        // And let go in the end.
        assert!(after(Character::Smooth, 4000) < 0.05);
        assert!(after(Character::Glue, 4000) < 0.05);
    }
}
