//! The built-in effects and what can be set on each, by the names the engine
//! itself uses. A test holds every range here against the engine's own check,
//! so the two can't drift apart.

use micchain_core::chain::{EffectConfig, EffectKind};
use serde::Serialize;
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum Values {
    #[serde(rename_all = "camelCase")]
    Range {
        min: f32,
        max: f32,
    },
    /// Only these numbers.
    Steps {
        steps: &'static [f32],
    },
    Choice {
        choices: &'static [&'static str],
    },
    Switch,
    /// A set of the twelve notes: bit 0 is C, bit 11 is B.
    Notes,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    /// The stable name. A dot leads into a group: `reverb.decayS`.
    pub id: &'static str,
    pub unit: &'static str,
    pub values: Values,
    pub about: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Effect {
    pub id: &'static str,
    #[serde(skip)]
    pub kind: EffectKind,
    pub name: &'static str,
    pub about: &'static str,
    pub settings: &'static [Setting],
    /// Also takes a list of bands; see [`BAND`].
    pub has_bands: bool,
}

const fn range(
    id: &'static str,
    unit: &'static str,
    min: f32,
    max: f32,
    about: &'static str,
) -> Setting {
    Setting {
        id,
        unit,
        values: Values::Range { min, max },
        about,
    }
}

const fn choice(
    id: &'static str,
    choices: &'static [&'static str],
    about: &'static str,
) -> Setting {
    Setting {
        id,
        unit: "",
        values: Values::Choice { choices },
        about,
    }
}

const fn switch(id: &'static str, about: &'static str) -> Setting {
    Setting {
        id,
        unit: "",
        values: Values::Switch,
        about,
    }
}

const SLOPES: Values = Values::Steps {
    steps: &[6.0, 12.0, 18.0, 24.0, 36.0, 48.0, 72.0, 96.0],
};
const MIX: Setting = range("mix", "%", 0.0, 100.0, "How much of the effect is heard");
const PARALLEL: Setting = switch(
    "parallel",
    "Hear the voice from before the reverb, delay or doubler next to it, not what that made of it",
);

pub const EFFECTS: &[Effect] = &[
    Effect {
        id: "gain",
        kind: EffectKind::Gain,
        name: "Gain",
        about: "Turns the voice up or down",
        settings: &[range("gainDb", "dB", -60.0, 24.0, "How far"), MIX],
        has_bands: false,
    },
    Effect {
        id: "highPass",
        kind: EffectKind::HighPass,
        name: "High-pass",
        about: "Takes away rumble below the voice",
        settings: &[
            range(
                "frequencyHz",
                "Hz",
                20.0,
                20_000.0,
                "Where it starts to cut",
            ),
            Setting {
                id: "slopeDb",
                unit: "dB/oct",
                values: SLOPES,
                about: "How steeply",
            },
            range("q", "", 0.1, 20.0, "Resonance at the cut; 0.707 is flat"),
            MIX,
        ],
        has_bands: false,
    },
    Effect {
        id: "equalizer",
        kind: EffectKind::Equalizer,
        name: "EQ",
        about: "Up to 16 bands. A band with rangeDb set is dynamic: a de-esser is a bell near 6-8 kHz with a negative rangeDb",
        settings: &[
            range("outputDb", "dB", -30.0, 30.0, "Level of the whole EQ"),
            MIX,
        ],
        has_bands: true,
    },
    Effect {
        id: "gate",
        kind: EffectKind::Gate,
        name: "Gate",
        about: "Turns the pauses down",
        settings: &[
            range("thresholdDb", "dBFS", -100.0, 0.0, "Opens above this"),
            range(
                "rangeDb",
                "dB",
                -100.0,
                0.0,
                "How far down while closed; -100 is silence",
            ),
            range("attackMs", "ms", 0.1, 200.0, "How fast it opens"),
            range("holdMs", "ms", 0.0, 2000.0, "How long it stays open"),
            range("releaseMs", "ms", 5.0, 2000.0, "How fast it closes"),
            switch(
                "voiceAware",
                "Opens for a voice only, not for a cough or a keyboard",
            ),
            MIX,
        ],
        has_bands: false,
    },
    Effect {
        id: "compressor",
        kind: EffectKind::Compressor,
        name: "Compressor",
        about: "Evens out quiet and loud words",
        settings: &[
            range("thresholdDb", "dBFS", -100.0, 0.0, "Works above this"),
            range("ratio", ":1", 1.0, 20.0, "How hard"),
            range("kneeDb", "dB", 0.0, 24.0, "How gradually it begins"),
            range("attackMs", "ms", 0.1, 200.0, "How fast it acts"),
            range("releaseMs", "ms", 5.0, 2000.0, "How fast it lets go"),
            range("gainDb", "dB", -60.0, 24.0, "Makeup gain"),
            choice(
                "character",
                &["clean", "smooth", "punchy", "glue"],
                "How it behaves",
            ),
            MIX,
        ],
        has_bands: false,
    },
    Effect {
        id: "limiter",
        kind: EffectKind::Limiter,
        name: "Limiter",
        about: "Nothing gets louder than its ceiling. Belongs last",
        settings: &[
            range(
                "gainDb",
                "dB",
                -60.0,
                24.0,
                "Drive into it, which sets the loudness",
            ),
            range("ceilingDb", "dBFS", -24.0, 0.0, "The ceiling"),
            range("releaseMs", "ms", 5.0, 2000.0, "How fast it lets go"),
            MIX,
        ],
        has_bands: false,
    },
    Effect {
        id: "noiseSuppression",
        kind: EffectKind::NoiseSuppression,
        name: "Noise suppression",
        about: "Removes background noise. No added delay unless inline (about 20 ms) or highQuality (about 55 ms) is on",
        settings: &[
            range("rangeDb", "dB", -100.0, 0.0, "The most it takes away"),
            switch("inline", "Cleaner between words, for about 20 ms of delay"),
            switch(
                "highQuality",
                "Cleaner under the words too, for about 55 ms of delay and more CPU",
            ),
            MIX,
        ],
        has_bands: false,
    },
    Effect {
        id: "pitch",
        kind: EffectKind::Pitch,
        name: "Pitch",
        about: "Moves the whole voice up or down. Adds delay",
        settings: &[
            range("semitones", "st", -24.0, 24.0, "12 is an octave"),
            MIX,
        ],
        has_bands: false,
    },
    Effect {
        id: "reverb",
        kind: EffectKind::Reverb,
        name: "Reverb",
        about: "A room around the voice",
        settings: &[
            MIX,
            choice(
                "reverb.style",
                &["plate", "hall", "room"],
                "The kind of space",
            ),
            range("reverb.decayS", "s", 0.2, 12.0, "How long it rings"),
            range("reverb.preDelayMs", "ms", 0.0, 200.0, "The gap before it"),
            range("reverb.size", "%", 0.0, 100.0, "How large"),
            range(
                "reverb.highCutHz",
                "Hz",
                1000.0,
                20_000.0,
                "Darker below this",
            ),
            range("reverb.lowCutHz", "Hz", 20.0, 1000.0, "Thinner above this"),
            range(
                "reverb.duckDb",
                "dB",
                0.0,
                24.0,
                "Steps back while there is a voice",
            ),
            PARALLEL,
        ],
        has_bands: false,
    },
    Effect {
        id: "delay",
        kind: EffectKind::Delay,
        name: "Delay",
        about: "Echoes",
        settings: &[
            MIX,
            choice(
                "delay.note",
                &[
                    "free",
                    "half",
                    "quarter",
                    "dottedEighth",
                    "eighth",
                    "eighthTriplet",
                    "sixteenth",
                ],
                "In time with bpm; free uses timeMs",
            ),
            range(
                "delay.timeMs",
                "ms",
                10.0,
                2000.0,
                "Between echoes, when free",
            ),
            range("delay.bpm", "bpm", 40.0, 240.0, "The tempo"),
            range(
                "delay.feedback",
                "%",
                0.0,
                95.0,
                "How much of each echo comes back",
            ),
            switch("delay.pingPong", "From side to side"),
            range("delay.lowCutHz", "Hz", 20.0, 1000.0, "Thinner above this"),
            range(
                "delay.highCutHz",
                "Hz",
                1000.0,
                20_000.0,
                "Darker below this",
            ),
            range("delay.drive", "%", 0.0, 100.0, "Grit on the echoes"),
            range(
                "delay.duckDb",
                "dB",
                0.0,
                24.0,
                "Steps back while there is a voice",
            ),
            switch("delay.throw", "Only echoes words you throw into it"),
            PARALLEL,
        ],
        has_bands: false,
    },
    Effect {
        id: "doubler",
        kind: EffectKind::Doubler,
        name: "Doubler",
        about: "Two more takes of the voice, slightly off, to either side",
        settings: &[
            MIX,
            range("doubler.cents", "ct", 0.0, 25.0, "How far off pitch"),
            range("doubler.spacingMs", "ms", 9.0, 40.0, "How late"),
            range("doubler.width", "%", 0.0, 100.0, "How wide"),
            range(
                "doubler.lowCutHz",
                "Hz",
                20.0,
                1000.0,
                "Leaves the lows in the middle",
            ),
            PARALLEL,
        ],
        has_bands: false,
    },
    Effect {
        id: "saturation",
        kind: EffectKind::Saturation,
        name: "Saturation",
        about: "Warmth and grit",
        settings: &[
            MIX,
            choice(
                "saturation.style",
                &["tube", "console", "tape", "exciter"],
                "The kind",
            ),
            range("saturation.driveDb", "dB", 0.0, 36.0, "How hard"),
            range(
                "saturation.focusHz",
                "Hz",
                1000.0,
                10_000.0,
                "Exciter only: works above this",
            ),
            range("gainDb", "dB", -60.0, 24.0, "Level after it"),
        ],
        has_bands: false,
    },
    Effect {
        id: "tune",
        kind: EffectKind::Tune,
        name: "Tune",
        about: "Pulls singing to the notes of a key. Needs the key; it can't be measured from speech",
        settings: &[
            range("mix", "%", 0.0, 100.0, "How much it corrects"),
            range(
                "tune.speedMs",
                "ms",
                0.0,
                200.0,
                "How fast it pulls; 0 is the hard effect",
            ),
            range(
                "tune.tonic",
                "",
                0.0,
                11.0,
                "The key: semitones above C, whole numbers",
            ),
            choice(
                "tune.scale",
                &[
                    "major",
                    "minor",
                    "majorPentatonic",
                    "minorPentatonic",
                    "blues",
                    "chromatic",
                ],
                "The scale the notes were chosen from",
            ),
            Setting {
                id: "tune.notes",
                unit: "",
                values: Values::Notes,
                about: "The notes it pulls to. These decide; tonic and scale only name them",
            },
            Setting {
                id: "tune.through",
                unit: "",
                values: Values::Notes,
                about: "Notes that pass as sung",
            },
            switch(
                "tune.twoVersions",
                "You hear a quick one, others a surer one 20 ms later",
            ),
        ],
        has_bands: false,
    },
];

/// The settings of one EQ band.
pub const BAND: &[Setting] = &[
    choice(
        "shape",
        &[
            "bell",
            "lowShelf",
            "highShelf",
            "lowCut",
            "highCut",
            "notch",
            "bandPass",
            "tiltShelf",
        ],
        "What it does around its frequency",
    ),
    switch("enabled", "Off keeps its place"),
    range("frequencyHz", "Hz", 20.0, 20_000.0, "Its middle or edge"),
    range("gainDb", "dB", -30.0, 30.0, "Up or down"),
    range("q", "", 0.1, 40.0, "Higher is narrower"),
    Setting {
        id: "slopeDb",
        unit: "dB/oct",
        values: SLOPES,
        about: "Cuts only",
    },
    range(
        "rangeDb",
        "dB",
        -30.0,
        30.0,
        "Dynamic: how far the gain moves above thresholdDb; 0 is static",
    ),
    range(
        "thresholdDb",
        "dBFS",
        -80.0,
        0.0,
        "Dynamic: the level of the band itself",
    ),
    choice(
        "placement",
        &["stereo", "left", "right", "mid", "side"],
        "Which part of the sound",
    ),
];

pub fn effect(id: &str) -> Option<&'static Effect> {
    EFFECTS.iter().find(|effect| effect.id == id)
}

pub fn effect_of(kind: EffectKind) -> Option<&'static Effect> {
    EFFECTS.iter().find(|effect| effect.kind == kind)
}

/// An effect of this kind with every group of its settings filled in.
fn starting(effect: &Effect) -> Value {
    let mut config = json!(EffectConfig {
        kind: effect.kind,
        ..Default::default()
    });
    let group = match effect.kind {
        EffectKind::Reverb => json!(micchain_core::space::ReverbConfig::default()),
        EffectKind::Delay => json!(micchain_core::space::DelayConfig::default()),
        EffectKind::Doubler => json!(micchain_core::space::DoublerConfig::default()),
        EffectKind::Saturation => json!(micchain_core::saturation::SaturationConfig::default()),
        EffectKind::Tune => json!(micchain_core::tune::TuneConfig::default()),
        EffectKind::Equalizer => {
            config["bands"] = json!([]);
            return config;
        }
        _ => return config,
    };
    config[effect.id] = group;
    config
}

fn check(setting: &Setting, value: &Value) -> Result<Value, String> {
    let id = setting.id;
    let number = || {
        value
            .as_f64()
            .filter(|x| x.is_finite())
            .ok_or_else(|| format!("{id} must be a number"))
    };
    match setting.values {
        Values::Range { min, max } => {
            let x = number()?;
            if !(f64::from(min)..=f64::from(max)).contains(&x) {
                return Err(
                    format!("{id} must be between {min} and {max} {}", setting.unit)
                        .trim_end()
                        .to_owned(),
                );
            }
            if id == "tune.tonic" {
                if x.fract() != 0.0 {
                    return Err(format!("{id} must be a whole number"));
                }
                return Ok(json!(x as u8));
            }
            Ok(json!(x))
        }
        Values::Steps { steps } => {
            let x = number()?;
            if steps.iter().any(|step| f64::from(*step) == x) {
                Ok(json!(x))
            } else {
                Err(format!("{id} must be one of {steps:?}"))
            }
        }
        Values::Choice { choices } => match value.as_str() {
            Some(text) if choices.contains(&text) => Ok(json!(text)),
            _ => Err(format!("{id} must be one of {}", choices.join(", "))),
        },
        Values::Switch if value.is_boolean() => Ok(value.clone()),
        Values::Switch => Err(format!("{id} must be true or false")),
        Values::Notes => value
            .as_u64()
            .filter(|bits| *bits < 1 << 12)
            .map(|bits| json!(bits))
            .ok_or_else(|| format!("{id} must be a whole number from 0 to 4095, one bit a note")),
    }
}

fn find<'a>(settings: &'a [Setting], id: &str, what: &str) -> Result<&'a Setting, String> {
    settings.iter().find(|s| s.id == id).ok_or_else(|| {
        let known: Vec<_> = settings.iter().map(|s| s.id).collect();
        format!("{what} has no setting {id:?}; it has {}", known.join(", "))
    })
}

fn put(config: &mut Value, id: &str, value: Value) {
    match id.split_once('.') {
        Some((group, id)) => config[group][id] = value,
        None => config[id] = value,
    }
}

/// Changes named settings of an effect and leaves the rest. Nothing is
/// clamped: a value out of range is an error that says what would do.
pub fn change(
    config: &EffectConfig,
    settings: &Map<String, Value>,
    bands: Option<&[Map<String, Value>]>,
) -> Result<EffectConfig, String> {
    let effect = effect_of(config.kind).ok_or("a plugin's settings are its parameters")?;
    let mut out = starting(effect);
    // What it was set to, over the defaults.
    if let (Value::Object(out), Value::Object(now)) = (&mut out, json!(config)) {
        out.extend(now);
    }
    for (id, value) in settings {
        let setting = find(effect.settings, id, effect.id)?;
        put(&mut out, id, check(setting, value)?);
    }
    if let Some(bands) = bands {
        if !effect.has_bands {
            return Err(format!("{} has no bands", effect.id));
        }
        let bands = bands
            .iter()
            .enumerate()
            .map(|(index, band)| {
                let mut out = Map::new();
                for (id, value) in band {
                    let what = format!("band {index}");
                    let value =
                        check(find(BAND, id, &what)?, value).map_err(|e| format!("{what}: {e}"))?;
                    out.insert(id.clone(), value);
                }
                Ok(Value::Object(out))
            })
            .collect::<Result<Vec<_>, String>>()?;
        out["bands"] = json!(bands);
    }
    let config: EffectConfig = serde_json::from_value(out).map_err(|e| e.to_string())?;
    micchain_core::chain::ChainConfig {
        bypassed: false,
        effects: vec![config.clone()],
    }
    .validate()?;
    Ok(config)
}

/// A new effect with these settings and the engine's defaults for the rest.
pub fn build(
    id: &str,
    settings: &Map<String, Value>,
    bands: Option<&[Map<String, Value>]>,
) -> Result<EffectConfig, String> {
    let effect = effect(id).ok_or_else(|| {
        let known: Vec<_> = EFFECTS.iter().map(|e| e.id).collect();
        format!("there is no effect {id:?}; there are {}", known.join(", "))
    })?;
    let config = serde_json::from_value(starting(effect)).map_err(|e| e.to_string())?;
    change(&config, settings, bands)
}

/// Numbers as a person would write them, not as an `f32` turns out in JSON.
fn tidy(value: &Value) -> Value {
    match value {
        Value::Number(n) if n.is_f64() => {
            let x = (n.as_f64().unwrap_or(0.0) * 1000.0).round() / 1000.0;
            if x.fract() == 0.0 {
                json!(x as i64)
            } else {
                json!(x)
            }
        }
        Value::Array(list) => list.iter().map(tidy).collect(),
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), tidy(v))).collect(),
        other => other.clone(),
    }
}

/// The settings that matter to this effect, by the names [`change`] takes.
pub fn read(config: &EffectConfig) -> Map<String, Value> {
    let Some(effect) = effect_of(config.kind) else {
        return Map::new();
    };
    let mut all = starting(effect);
    if let (Value::Object(all), Value::Object(now)) = (&mut all, json!(config)) {
        all.extend(now);
    }
    let mut out = Map::new();
    for setting in effect.settings {
        let value = match setting.id.split_once('.') {
            Some((group, id)) => &all[group][id],
            None => &all[setting.id],
        };
        // Switched off and at their usual value, the engine leaves these out.
        let value = match (value, setting.values) {
            (Value::Null, Values::Switch) => json!(false),
            (Value::Null, Values::Choice { choices }) => json!(choices[0]),
            (Value::Null, _) => json!(0),
            (value, _) => tidy(value),
        };
        out.insert(setting.id.to_owned(), value);
    }
    if effect.has_bands {
        // One bell in the effect itself is how older presets have it.
        let bands = match &config.bands {
            Some(bands) => json!(bands),
            None => json!([{
                "shape": "bell", "enabled": true, "frequencyHz": config.frequency_hz,
                "gainDb": config.gain_db, "q": config.q,
            }]),
        };
        out.insert("bands".into(), tidy(&bands));
    }
    out
}

/// Every effect with its settings, ranges, units and defaults.
pub fn describe() -> Value {
    let effects: Vec<Value> = EFFECTS
        .iter()
        .map(|effect| {
            let defaults = serde_json::from_value(starting(effect))
                .map(|config| read(&config))
                .unwrap_or_default();
            let mut out = json!(effect);
            if let Some(settings) = out["settings"].as_array_mut() {
                for setting in settings {
                    let id = setting["id"].as_str().unwrap_or_default().to_owned();
                    setting["default"] = defaults.get(&id).cloned().unwrap_or_default();
                }
            }
            out
        })
        .collect();
    json!({ "effects": effects, "band": BAND, "mostEffects": micchain_core::chain::MAX_EFFECTS,
        "mostBands": micchain_core::chain::MAX_EQ_BANDS })
}

#[cfg(test)]
mod tests {
    use super::*;
    use micchain_core::chain::{ChainConfig, EqBand};

    fn one(id: &str, value: Value) -> Map<String, Value> {
        Map::from_iter([(id.to_owned(), value)])
    }

    /// What the engine says to a value this catalogue has not looked at.
    fn engine_takes(effect: &Effect, id: &str, value: Value) -> bool {
        let mut config = starting(effect);
        put(&mut config, id, value);
        serde_json::from_value::<EffectConfig>(config).is_ok_and(|config| {
            ChainConfig {
                bypassed: false,
                effects: vec![config],
            }
            .validate()
            .is_ok()
        })
    }

    #[test]
    fn every_range_is_the_engines_own() {
        for effect in EFFECTS {
            for setting in effect.settings {
                let id = setting.id;
                let takes = |value| engine_takes(effect, id, value);
                match setting.values {
                    Values::Range { min, max } if id == "tune.tonic" => {
                        assert!(takes(json!(min as i64)) && takes(json!(max as i64)));
                        assert!(!takes(json!(12)));
                    }
                    Values::Range { min, max } => {
                        assert!(takes(json!(min)) && takes(json!(max)), "{} {id}", effect.id);
                        let past = |x: f32| x.abs() * 0.01 + 0.01;
                        assert!(!takes(json!(min - past(min))), "{} {id} below", effect.id);
                        assert!(!takes(json!(max + past(max))), "{} {id} above", effect.id);
                    }
                    Values::Steps { steps } => {
                        assert!(steps.iter().all(|s| takes(json!(s))));
                        assert!(!takes(json!(13.0)));
                    }
                    Values::Choice { choices } => {
                        assert!(
                            choices.iter().all(|c| takes(json!(c))),
                            "{} {id}",
                            effect.id
                        );
                        assert!(!takes(json!("nonsense")));
                    }
                    Values::Switch => assert!(takes(json!(true)), "{} {id}", effect.id),
                    Values::Notes => assert!(takes(json!(4095)) && !takes(json!(4096))),
                }
            }
        }
    }

    #[test]
    fn every_range_of_a_band_is_the_engines_own() {
        let takes = |id: &str, value: Value| {
            let mut band = json!(EqBand::default());
            band[id] = value;
            let mut config = starting(effect("equalizer").unwrap());
            config["bands"] = json!([band]);
            serde_json::from_value::<EffectConfig>(config).is_ok_and(|config| {
                ChainConfig {
                    bypassed: false,
                    effects: vec![config],
                }
                .validate()
                .is_ok()
            })
        };
        for setting in BAND {
            match setting.values {
                Values::Range { min, max } => {
                    assert!(takes(setting.id, json!(min)) && takes(setting.id, json!(max)));
                    assert!(!takes(setting.id, json!(min - 1.0)), "{}", setting.id);
                    assert!(!takes(setting.id, json!(max + 1.0)), "{}", setting.id);
                }
                Values::Choice { choices } => {
                    assert!(choices.iter().all(|c| takes(setting.id, json!(c))));
                }
                _ => {}
            }
        }
    }

    /// Fails to compile when the engine gets another kind of effect.
    #[test]
    fn every_kind_of_effect_is_here() {
        use EffectKind::*;
        let named = |kind: EffectKind| match kind {
            Plugin => true,
            Gain | HighPass | Equalizer | Gate | Compressor | Limiter | NoiseSuppression
            | Pitch | Reverb | Delay | Doubler | Saturation | Tune => {
                effect_of(kind).is_some_and(|e| json!(kind) == json!(e.id))
            }
        };
        for effect in EFFECTS {
            assert!(named(effect.kind), "{}", effect.id);
        }
        assert_eq!(EFFECTS.len(), 13);
    }

    #[test]
    fn settings_read_back_as_they_were_set() {
        let chains: Vec<Value> =
            serde_json::from_str(include_str!("../../../assets/vocal-chains.json")).unwrap();
        for effect in chains.iter().flat_map(|c| c["effects"].as_array().unwrap()) {
            let config: EffectConfig = serde_json::from_value(effect.clone()).unwrap();
            let mut settings = read(&config);
            let bands: Option<Vec<Map<String, Value>>> = settings
                .remove("bands")
                .map(|bands| serde_json::from_value(bands).unwrap());
            let id = effect_of(config.kind).unwrap().id;
            let again = build(id, &settings, bands.as_deref()).unwrap();
            assert_eq!(read(&again), read(&config));
        }
    }

    #[test]
    fn what_does_not_fit_is_refused_with_a_reason() {
        let error = |id: &str, name: &str, value| build(id, &one(name, value), None).unwrap_err();
        assert!(error("compressor", "ratio", json!(40)).contains("between 1 and 20"));
        assert!(error("gain", "ratio", json!(4)).contains("no setting"));
        assert!(error("compressor", "ratio", json!("4")).contains("a number"));
        assert!(error("tune", "tune.tonic", json!(1.5)).contains("whole"));
        assert!(error("reverb", "reverb.style", json!("spring")).contains("plate"));
        assert!(error("autotune", "mix", json!(1)).contains("there is no effect"));
        assert!(
            build("gain", &Map::new(), Some(&[]))
                .unwrap_err()
                .contains("no bands")
        );
        let band = one("path", json!("C:/"));
        assert!(
            build("equalizer", &Map::new(), Some(&[band]))
                .unwrap_err()
                .contains("band 0")
        );
        let many = vec![Map::new(); 17];
        assert!(build("equalizer", &Map::new(), Some(&many)).is_err());
    }
}
