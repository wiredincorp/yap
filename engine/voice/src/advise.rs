//! From measurements and a goal to a chain, by fixed rules: no model, no
//! network, the same answer every time. Each effect says why it is there and
//! whether a measurement or taste put it there.

use micchain_core::chain::{ChainConfig, EffectConfig, EffectKind, EqBand, EqShape};
use micchain_core::character::Character;
use micchain_core::saturation::{SaturationConfig, SaturationStyle};
use micchain_core::space::{ReverbConfig, ReverbStyle};
use serde::{Deserialize, Serialize};

use crate::measure::{Analysis, Confidence, analyze, loudness, true_peak};
use crate::{Clip, db, render, tenth};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Goal {
    /// Calls, streams, meetings.
    ClearSpeech,
    /// Close and full, for podcasts and voice-over.
    WarmVoice,
    /// Soft singing or talking with a little space.
    IntimateVocal,
    /// Up front, dense and bright.
    PolishedRap,
    /// Singing with room around it.
    OpenSinging,
}

impl Goal {
    pub const ALL: [Self; 5] = [
        Self::ClearSpeech,
        Self::WarmVoice,
        Self::IntimateVocal,
        Self::PolishedRap,
        Self::OpenSinging,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ClearSpeech => "Clear speaking",
            Self::WarmVoice => "Warm voice",
            Self::IntimateVocal => "Intimate vocal",
            Self::PolishedRap => "Polished rap",
            Self::OpenSinging => "Open singing",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Strength {
    Subtle,
    #[default]
    Balanced,
    Bold,
}

impl Strength {
    pub const ALL: [Self; 3] = [Self::Subtle, Self::Balanced, Self::Bold];

    fn of(self, values: [f32; 3]) -> f32 {
        values[self as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Basis {
    /// The recording asked for it.
    Measured,
    /// The goal did.
    Goal,
    /// It keeps the rest safe.
    Safety,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// Its place in the chain.
    pub effect: usize,
    pub why: String,
    pub basis: Basis,
}

#[derive(Debug, Clone)]
pub struct Advice {
    pub chain: ChainConfig,
    pub steps: Vec<Step>,
    /// What an effect can't mend, or what was left out and why.
    pub notes: Vec<String>,
}

/// How loud the result should be. yap's own starters land about here with a
/// microphone set to a usual level.
fn target_lufs(goal: Goal) -> f64 {
    match goal {
        Goal::IntimateVocal => -20.0,
        Goal::PolishedRap => -16.0,
        _ => -18.0,
    }
}

struct Builder {
    effects: Vec<EffectConfig>,
    steps: Vec<Step>,
}

impl Builder {
    fn add(&mut self, basis: Basis, why: impl Into<String>, effect: EffectConfig) {
        self.steps.push(Step {
            effect: self.effects.len(),
            why: why.into(),
            basis,
        });
        self.effects.push(effect);
    }
}

fn bell(frequency_hz: f32, gain_db: f32, q: f32) -> EqBand {
    EqBand {
        frequency_hz,
        gain_db,
        q,
        ..Default::default()
    }
}

fn shelf(shape: EqShape, frequency_hz: f32, gain_db: f32) -> EqBand {
    EqBand {
        shape,
        q: 0.707,
        ..bell(frequency_hz, gain_db, 0.707)
    }
}

fn half(value: f32) -> f32 {
    (value * 2.0).round() / 2.0
}

/// Suggests a chain. `allow_delay` permits up to about 55 ms more delay for
/// cleaner noise suppression; without it nothing here adds any.
pub fn advise(
    clip: &Clip,
    a: &Analysis,
    reference: Option<&Analysis>,
    goal: Goal,
    strength: Strength,
    allow_delay: bool,
) -> Result<Advice, String> {
    let lufs = a.level.integrated_lufs.ok_or("the recording is silent")? as f32;
    // The most gain at the end. More would lift the room with the voice.
    let most = if a.has("noisy") { 9.0 } else { 15.0 };
    if a.duration_s < 2.0 {
        return Err("the recording is too short; 10 to 15 seconds are best".into());
    }
    let mut out = Builder {
        effects: Vec::new(),
        steps: Vec::new(),
    };
    let mut notes = Vec::new();
    if a.has("clipping") {
        notes.push("The recording is clipped. No effect mends that: turn the microphone's own gain down and record again.".into());
    }
    if a.has("quiet") {
        notes.push("The microphone is quiet. Turning up its own gain gives a cleaner result than gain in the chain.".into());
    }

    // Rumble, up to just under the lowest note.
    let low = a
        .pitch
        .low_hz
        .filter(|_| a.pitch.confidence != Confidence::Low);
    let cut = low.map_or(80.0, |hz| (hz as f32 * 0.7 / 5.0).round() * 5.0);
    let cut = cut.clamp(
        60.0,
        if goal == Goal::PolishedRap {
            120.0
        } else {
            100.0
        },
    );
    out.add(
        if low.is_some() {
            Basis::Measured
        } else {
            Basis::Goal
        },
        match low {
            Some(hz) => {
                format!("Cuts rumble below the voice, whose lowest notes are near {hz:.0} Hz.")
            }
            None => "Cuts rumble below where voices usually start.".into(),
        },
        EffectConfig {
            kind: EffectKind::HighPass,
            frequency_hz: cut,
            slope_db: if a.has("rumble") { 24.0 } else { 12.0 },
            ..Default::default()
        },
    );

    // Noise.
    if let Some(above) = a.noise.voice_above_floor_db.filter(|above| *above < 45.0) {
        let range = if above < 25.0 {
            strength.of([-18.0, -24.0, -36.0])
        } else {
            strength.of([-9.0, -12.0, -18.0])
        };
        let deep = allow_delay && above < 25.0;
        out.add(
            Basis::Measured,
            format!("The background is {above:.0} dB below the voice."),
            EffectConfig {
                kind: EffectKind::NoiseSuppression,
                range_db: range,
                high_quality: deep,
                ..Default::default()
            },
        );
        if above < 25.0 && !allow_delay {
            notes.push("High quality noise suppression would clean this better, for about 55 ms more delay. Ask for it with allowDelay.".into());
        }
    }

    // Tone: what the recording has too much or too little of, then the goal.
    let mut bands: Vec<EqBand> = Vec::new();
    let mut why = Vec::new();
    let scale = strength.of([0.6, 1.0, 1.5]);
    let mut measured = false;
    if let Some(reference) = reference {
        // Only the broad balance; a voice is not another voice.
        for (name, shape, hz, most) in [
            ("low", EqShape::LowShelf, 150.0, 4.0),
            ("lowMid", EqShape::Bell, 350.0, 4.0),
            ("presence", EqShape::Bell, 3200.0, 4.0),
            ("air", EqShape::HighShelf, 10_000.0, 4.0),
        ] {
            let differs = |a: &Analysis| a.band(name) - a.band("mid");
            let gain = (differs(reference) - differs(a)) as f32 * 0.5 * scale;
            let gain = half(gain.clamp(-most, most));
            if gain.abs() >= 1.0 {
                bands.push(EqBand {
                    shape,
                    ..bell(hz, gain, if shape == EqShape::Bell { 0.9 } else { 0.707 })
                });
            }
        }
        measured = true;
        why.push("Moves half way towards the broad tone of the reference.".to_owned());
        notes.push("The reference sets the broad tone only. Which effects made it can't be known from the audio.".into());
    } else {
        if a.has("muddy") {
            let too_much = (a.band("lowMid") - a.band("mid")) as f32;
            bands.push(bell(
                350.0,
                -half((too_much * 0.5 * scale).clamp(1.0, 5.0)),
                1.0,
            ));
            why.push("Clears the boxy range around 350 Hz.".into());
            measured = true;
        }
        if a.has("dull") {
            bands.push(bell(3200.0, half((3.0 * scale).min(4.5)), 0.8));
            why.push("Lifts the weak 2 to 5 kHz that carries words.".into());
            measured = true;
        }
        let taste: &[(EqShape, f32, f32)] = match goal {
            Goal::ClearSpeech => &[(EqShape::Bell, 300.0, -1.5), (EqShape::Bell, 3500.0, 1.5)],
            Goal::WarmVoice => &[
                (EqShape::LowShelf, 160.0, 2.0),
                (EqShape::HighShelf, 9000.0, -1.0),
            ],
            Goal::IntimateVocal => &[
                (EqShape::LowShelf, 150.0, 1.5),
                (EqShape::HighShelf, 10_000.0, 1.0),
            ],
            Goal::PolishedRap => &[
                (EqShape::Bell, 400.0, -2.0),
                (EqShape::HighShelf, 9500.0, 2.0),
            ],
            Goal::OpenSinging => &[
                (EqShape::Bell, 300.0, -1.5),
                (EqShape::HighShelf, 11_000.0, 2.5),
            ],
        };
        for (shape, hz, gain) in taste {
            // Not twice where the recording asked already.
            if bands
                .iter()
                .any(|band| (band.frequency_hz / hz).log2().abs() < 0.6)
            {
                continue;
            }
            // No more highs for a noisy or a sharp recording.
            let mut gain = half(gain * scale);
            if *hz > 9000.0 && gain > 0.0 && (a.has("noisy") || a.has("sibilant")) {
                gain = 0.0;
            }
            if gain != 0.0 {
                bands.push(match shape {
                    EqShape::Bell => bell(*hz, gain, 0.9),
                    shape => shelf(*shape, *hz, gain),
                });
            }
        }
        why.push(format!(
            "Shapes the tone for: {}.",
            goal.name().to_lowercase()
        ));
    }
    if !bands.is_empty() {
        out.add(
            if measured {
                Basis::Measured
            } else {
                Basis::Goal
            },
            why.join(" "),
            EffectConfig {
                kind: EffectKind::Equalizer,
                bands: Some(bands),
                ..Default::default()
            },
        );
    }

    // Dynamics, set against how loud this voice is.
    let (ratio, character, attack, release): ([f32; 3], _, f32, f32) = match goal {
        Goal::ClearSpeech => ([2.0, 2.5, 3.5], Character::Clean, 15.0, 160.0),
        Goal::WarmVoice => ([2.0, 3.0, 4.0], Character::Smooth, 12.0, 180.0),
        Goal::IntimateVocal => ([2.0, 3.0, 4.0], Character::Smooth, 12.0, 160.0),
        Goal::PolishedRap => ([3.0, 4.0, 6.0], Character::Punchy, 5.0, 90.0),
        Goal::OpenSinging => ([2.0, 3.0, 4.0], Character::Smooth, 15.0, 200.0),
    };
    let threshold = (lufs + strength.of([3.0, 0.0, -2.0])).clamp(-50.0, -8.0);
    out.add(
        Basis::Measured,
        match a.dynamics.spread_db {
            Some(spread) => format!("Quiet and loud words are {spread:.0} dB apart; this starts at the voice's own level, {lufs:.0} LUFS."),
            None => format!("Starts at the voice's own level, {lufs:.0} LUFS."),
        },
        EffectConfig {
            kind: EffectKind::Compressor,
            threshold_db: threshold.round(),
            ratio: strength.of(ratio),
            knee_db: 8.0,
            attack_ms: attack,
            release_ms: release,
            character,
            ..Default::default()
        },
    );

    let colour = match goal {
        Goal::WarmVoice => Some((SaturationStyle::Tube, [4.0, 7.0, 11.0], "A little warmth.")),
        Goal::IntimateVocal => Some((SaturationStyle::Tape, [4.0, 7.0, 10.0], "Soft tape colour.")),
        Goal::PolishedRap => Some((
            SaturationStyle::Console,
            [5.0, 9.0, 13.0],
            "Makes the voice denser and fuller.",
        )),
        _ => None,
    };
    if let Some((style, drive, why)) = colour {
        out.add(
            Basis::Goal,
            why,
            EffectConfig {
                kind: EffectKind::Saturation,
                mix: 50.0,
                saturation: Some(SaturationConfig {
                    style,
                    drive_db: strength.of(drive),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
    }

    // S sounds last, since compression, highs and the limiter bring them out:
    // judged by what the chain so far, driven to its target, makes of them.
    let part = clip.busiest(10.0);
    let mut so_far = quick(&out.effects);
    let heard = render::render(&part, &so_far)?.clip;
    let loud = loudness(&heard).ok_or("the chain made silence")?;
    // How strong they are where the de-esser goes, which decides when it acts.
    let there = analyze(&heard).sibilance.level_db.unwrap_or(-20.0) + loud;
    so_far.effects.push(EffectConfig {
        gain_db: (target_lufs(goal) - loud).clamp(-12.0, most) as f32,
        ..render::limiter()
    });
    let so_far = analyze(&render::render(&part, &so_far)?.clip).sibilance;
    let dry = a.sibilance.level_db.unwrap_or(-20.0);
    let sharp = so_far.level_db.unwrap_or(-20.0).max(dry);
    if sharp > -9.0 {
        let hz = so_far
            .center_hz
            .or(a.sibilance.center_hz)
            .unwrap_or(6800.0)
            .clamp(5000.0, 9000.0) as f32;
        // As much as they stick out, within what still sounds natural.
        let range = -(sharp + 9.0 + 2.0).clamp(3.0, 10.0).round() as f32;
        out.add(
            Basis::Measured,
            format!(
                "S sounds are strongest near {hz:.0} Hz; turns them down only while they happen."
            ),
            EffectConfig {
                kind: EffectKind::Equalizer,
                bands: Some(vec![EqBand {
                    range_db: range,
                    threshold_db: (there - 10.0).clamp(-60.0, -15.0).round() as f32,
                    ..bell(hz, 0.0, 1.8)
                }]),
                ..Default::default()
            },
        );
    }

    let space = match goal {
        Goal::IntimateVocal => Some((ReverbStyle::Room, 0.6, 8.0, [6.0, 10.0, 15.0])),
        Goal::OpenSinging => Some((ReverbStyle::Plate, 1.8, 30.0, [10.0, 16.0, 24.0])),
        Goal::PolishedRap => Some((ReverbStyle::Room, 0.4, 4.0, [0.0, 5.0, 9.0])),
        _ => None,
    };
    if let Some((style, decay_s, pre_delay_ms, mix)) = space
        && strength.of(mix) > 0.0
    {
        out.add(
            Basis::Goal,
            "A little space around the voice.",
            EffectConfig {
                kind: EffectKind::Reverb,
                mix: strength.of(mix),
                reverb: Some(ReverbConfig {
                    style,
                    decay_s,
                    pre_delay_ms,
                    high_cut_hz: 7000.0,
                    low_cut_hz: 250.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
    }

    // The drive that lands on the target, by listening to the rest.
    let mut chain = quick(&out.effects);
    let loud = loudness(&render::render(&part, &chain)?.clip).ok_or("the chain made silence")?;
    let wanted = target_lufs(goal) - loud;
    let mut drive = wanted.clamp(-12.0, most);
    // Holding the peaks costs some loudness; once more makes up for it.
    chain.effects.push(EffectConfig {
        gain_db: drive as f32,
        ..render::limiter()
    });
    let limited = render::render(&part, &chain)?.clip;
    let first = loudness(&limited).ok_or("the chain made silence")?;
    // The limiter counts samples; the wave between them can be higher.
    let over = (db(true_peak(&limited)) + 0.5).clamp(0.0, 2.0);
    let ceiling = -1.0 - (over * 2.0).ceil() / 2.0;
    drive += (target_lufs(goal) - first).clamp(0.0, (most - drive).max(0.0));
    // What it comes to in the end is measured, not worked out.
    chain.effects.pop();
    chain.effects.push(EffectConfig {
        gain_db: tenth(drive) as f32,
        ceiling_db: ceiling as f32,
        ..render::limiter()
    });
    let lands = loudness(&render::render(&part, &chain)?.clip).ok_or("the chain made silence")?;
    let short = target_lufs(goal) - lands;
    if short > 1.5 {
        notes.push(format!(
            "The result stays about {short:.0} dB quieter than usual for this, so the background and breaths don't come up with it."
        ));
    }
    out.add(
        Basis::Safety,
        format!(
            "Brings it to about {:.0} LUFS and holds peaks at {ceiling:.1} dBFS.",
            lands
        ),
        EffectConfig {
            gain_db: tenth(drive) as f32,
            ceiling_db: ceiling as f32,
            ..render::limiter()
        },
    );
    let chain = ChainConfig {
        bypassed: false,
        effects: out.effects,
    };
    chain.validate()?;
    Ok(Advice {
        chain,
        steps: out.steps,
        notes,
    })
}

/// A chain to measure with. The quick suppressor sounds as loud as the better
/// one and needs no real time.
fn quick(effects: &[EffectConfig]) -> ChainConfig {
    let effects = effects
        .iter()
        .cloned()
        .map(|effect| EffectConfig {
            high_quality: false,
            ..effect
        })
        .collect();
    ChainConfig {
        bypassed: false,
        effects,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth;

    fn voices() -> Vec<(&'static str, synth::Voice)> {
        let base = synth::Voice::default();
        vec![
            ("usual", base),
            (
                "quiet",
                synth::Voice {
                    peak_db: -30.0,
                    noise_db: -85.0,
                    ..base
                },
            ),
            (
                "noisy",
                synth::Voice {
                    noise_db: -48.0,
                    ..base
                },
            ),
            ("sharp", synth::Voice { s_db: 2.0, ..base }),
            (
                "high",
                synth::Voice {
                    pitch_hz: 240.0,
                    ..base
                },
            ),
        ]
    }

    #[test]
    fn every_goal_and_strength_makes_a_safe_chain() {
        for (name, voice) in voices() {
            let clip = synth::voice(48_000, 5.0, &voice);
            let a = analyze(&clip);
            for goal in Goal::ALL {
                // Two that are far apart will do for the unusual voices.
                if name != "usual" && ![Goal::ClearSpeech, Goal::PolishedRap].contains(&goal) {
                    continue;
                }
                for strength in Strength::ALL {
                    // All of them for one voice, the middle one for the rest.
                    if name != "usual" && strength != Strength::Balanced {
                        continue;
                    }
                    let what = format!("{name} {goal:?} {strength:?}");
                    let advice = advise(&clip, &a, None, goal, strength, false).unwrap();
                    assert_eq!(advice.steps.len(), advice.chain.effects.len(), "{what}");
                    assert_eq!(
                        advice.chain.effects.last().unwrap().kind,
                        EffectKind::Limiter
                    );
                    assert_eq!(
                        advice.chain.effect_latency_samples(48_000),
                        0,
                        "{what} adds delay"
                    );
                    let out = render::render(&clip, &advice.chain).unwrap().clip;
                    let peak = db(true_peak(&out));
                    assert!(peak <= 0.0, "{what}: {peak} dBTP");
                    let lufs = loudness(&out).unwrap();
                    let off = lufs - target_lufs(goal);
                    assert!(off < 1.5, "{what}: {lufs} LUFS");
                    let dry = a.sibilance.level_db.unwrap_or(-20.0);
                    let wet = analyze(&out).sibilance.level_db.unwrap_or(-20.0);
                    assert!(
                        wet <= dry.max(-7.0),
                        "{what}: S sounds went from {dry} to {wet} dB"
                    );
                    let told = advice
                        .notes
                        .iter()
                        .any(|n| n.contains("quieter than usual"));
                    assert!(off > -2.0 || told, "{what}: {lufs} LUFS and no word of it");
                    let said = &advice.steps.last().unwrap().why;
                    let said: f64 = said
                        .split("about ")
                        .nth(1)
                        .unwrap()
                        .split(' ')
                        .next()
                        .unwrap()
                        .parse()
                        .unwrap();
                    assert!((said - lufs).abs() < 1.5, "{what}: says {said}, is {lufs}");
                }
            }
        }
    }

    #[test]
    fn it_answers_what_was_measured() {
        let has = |voice: &synth::Voice, kind| {
            let clip = synth::voice(48_000, 8.0, voice);
            let a = analyze(&clip);
            let advice = advise(
                &clip,
                &a,
                None,
                Goal::ClearSpeech,
                Strength::Balanced,
                false,
            )
            .unwrap();
            advice
                .chain
                .effects
                .iter()
                .filter(|e| e.kind == kind)
                .count()
        };
        let base = synth::Voice::default();
        assert_eq!(has(&base, EffectKind::NoiseSuppression), 0);
        assert_eq!(
            has(
                &synth::Voice {
                    noise_db: -48.0,
                    ..base
                },
                EffectKind::NoiseSuppression
            ),
            1
        );
        // The second EQ is the de-esser.
        assert_eq!(
            has(&synth::Voice { s_db: 2.0, ..base }, EffectKind::Equalizer),
            2
        );
    }

    #[test]
    fn the_de_esser_turns_the_s_sounds_down() {
        let clip = synth::voice(
            48_000,
            10.0,
            &synth::Voice {
                s_db: 2.0,
                ..Default::default()
            },
        );
        let a = analyze(&clip);
        let mut chain = advise(
            &clip,
            &a,
            None,
            Goal::ClearSpeech,
            Strength::Balanced,
            false,
        )
        .unwrap()
        .chain;
        let level = |chain: &ChainConfig| {
            analyze(&render::render(&clip, chain).unwrap().clip)
                .sibilance
                .level_db
                .unwrap()
        };
        let with = level(&chain);
        chain
            .effects
            .iter_mut()
            .rfind(|e| e.kind == EffectKind::Equalizer)
            .unwrap()
            .enabled = false;
        let without = level(&chain);
        assert!(with < without - 2.0, "{with} dB with it, {without} without");
    }

    #[test]
    fn delay_is_only_added_when_allowed() {
        let clip = synth::voice(
            48_000,
            6.0,
            &synth::Voice {
                noise_db: -48.0,
                ..Default::default()
            },
        );
        let a = analyze(&clip);
        let of = |allow| {
            advise(
                &clip,
                &a,
                None,
                Goal::ClearSpeech,
                Strength::Balanced,
                allow,
            )
            .unwrap()
        };
        assert_eq!(of(false).chain.effect_latency_samples(48_000), 0);
        assert!(of(false).notes.iter().any(|note| note.contains("55 ms")));
        assert!(of(true).chain.effect_latency_samples(48_000) > 2000);
    }

    #[test]
    fn a_reference_moves_the_tone_towards_it() {
        let clip = synth::voice(48_000, 8.0, &synth::Voice::default());
        let a = analyze(&clip);
        // The same voice with much more air.
        let bright = ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                kind: EffectKind::Equalizer,
                bands: Some(vec![shelf(EqShape::HighShelf, 7000.0, 9.0)]),
                ..Default::default()
            }],
        };
        let reference = analyze(&render::render(&clip, &bright).unwrap().clip);
        let advice = advise(
            &clip,
            &a,
            Some(&reference),
            Goal::ClearSpeech,
            Strength::Balanced,
            false,
        )
        .unwrap();
        let air = advice
            .chain
            .effects
            .iter()
            .flat_map(|e| e.bands.iter().flatten())
            .find(|band| band.shape == EqShape::HighShelf)
            .expect("it lifts the highs");
        assert!((1.0..=4.0).contains(&air.gain_db), "{}", air.gain_db);
        assert!(
            advice
                .notes
                .iter()
                .any(|note| note.contains("can't be known"))
        );
    }

    #[test]
    fn silence_and_scraps_are_turned_away() {
        let quiet = Clip {
            rate: 48_000,
            stereo: vec![0.0; 96_000 * 4],
        };
        assert!(
            advise(
                &quiet,
                &analyze(&quiet),
                None,
                Goal::ClearSpeech,
                Strength::Subtle,
                false
            )
            .is_err()
        );
    }
}
